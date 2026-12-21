//! On-demand silent MP4 proxies for oversized sources. Runs in a short-lived
//! process so the player doesn't retain encoder DLLs and their working sets.
use crate::{Result, library};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};
use windows::{
    Media::{MediaProperties::*, Transcoding::*},
    Storage::StorageFile,
    Win32::System::WinRT::*,
    core::HSTRING,
};

fn location(path: &Path, limit: u32) -> Option<PathBuf> {
    if !(960..=3840).contains(&limit)
        || !path.is_absolute()
        || library::media(path) != Some(library::Kind::Video)
    {
        return None;
    }
    let meta = path.metadata().ok()?;
    let mut key = DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()?, limit).hash(&mut key);
    Some(
        library::home()
            .join("data")
            .join("video")
            .join(format!("v3-{:016x}.mp4", key.finish())),
    )
}
pub struct Cache {
    child: Option<Child>,
    pub path: PathBuf,
}
impl Cache {
    pub fn open(path: &Path, limit: u32, create: bool) -> Option<Self> {
        let dest = location(path, limit)?;
        if dest.is_file() {
            return Some(Self {
                child: None,
                path: dest,
            });
        }
        if !create || cfg!(test) {
            return None;
        }
        let child = Command::new(std::env::current_exe().ok()?)
            .arg("--video-cache")
            .arg(path)
            .arg(limit.to_string())
            .creation_flags(0x08000000 | 0x00004000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Some(Self {
            child: Some(child),
            path: dest,
        })
    }
    pub fn finished_without_output(&mut self) -> bool {
        !self.path.is_file()
            && self
                .child
                .as_mut()
                .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
    }
    pub fn ready(&self) -> bool {
        self.path.is_file()
    }
}
impl Drop for Cache {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            if let Ok(None) = c.try_wait() {
                let _ = c.kill();
                let _ = c.wait();
            }
            let _ = fs::remove_file(temporary(&self.path, c.id()));
        }
    }
}
fn temporary(dest: &Path, pid: u32) -> PathBuf {
    dest.with_extension(format!("{pid}.pending.mp4"))
}
fn purge(dir: &Path) {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(key) = name
            .to_str()
            .and_then(|x| x.strip_prefix("v3-"))
            .and_then(|x| x.strip_suffix(".mp4"))
        else {
            continue;
        };
        if key.len() != 16 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if let Ok(m) = e.metadata() {
            files.push((m.modified().ok(), e.path(), m.len()))
        }
    }
    files.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
    let mut total = 0;
    for (_, p, size) in files {
        total += size;
        if total > 512 << 20 {
            let _ = fs::remove_file(p);
        }
    }
}
fn storage(path: &Path) -> Result<StorageFile> {
    Ok(StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?)
}
fn encode(source: &Path, limit: u32) -> Result<()> {
    let dest = location(source, limit).ok_or("ineligible")?;
    if dest.exists() {
        return Ok(());
    }
    let src = storage(Path::new(&source.to_string_lossy().replace('/', "\\")))?;
    let info = MediaEncodingProfile::CreateFromFileAsync(&src)?
        .join()?
        .Video()?;
    let (w, h) = (info.Width()?, info.Height()?);
    let props = src.Properties()?.GetVideoPropertiesAsync()?.join()?;
    if w.min(h) < 32 || w.max(h) <= limit || props.Orientation()?.0 != 0 {
        return Ok(());
    }
    let rate = info.FrameRate()?;
    let (n, d) = (rate.Numerator()?, rate.Denominator()?);
    if d == 0 || n == 0 {
        return Ok(());
    }
    let [width, height] = crate::service::resolution_size([w, h], limit);
    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD1080p)?;
    profile.SetAudio(None)?;
    let video = profile.Video()?;
    video.SetWidth(width)?;
    video.SetHeight(height)?;
    let fps = video.FrameRate()?;
    fps.SetNumerator(n)?;
    fps.SetDenominator(d)?;
    let bits = (f64::from(width) * f64::from(height) * f64::from(n) / f64::from(d) * 0.20) as u32;
    video.SetBitrate(bits.clamp(3_000_000, 50_000_000))?;
    let transcoder = MediaTranscoder::new()?;
    transcoder.SetHardwareAccelerationEnabled(true)?;
    transcoder.SetAlwaysReencode(true)?;
    let dir = dest.parent().unwrap();
    fs::create_dir_all(dir)?;
    let tmp = temporary(&dest, std::process::id());
    fs::File::create_new(&tmp)?;
    let run = || -> Result<()> {
        let output = storage(&tmp)?;
        let plan = transcoder
            .PrepareFileTranscodeAsync(&src, &output, &profile)?
            .join()?;
        if !plan.CanTranscode()? {
            return Err("no encoder".into());
        }
        plan.TranscodeAsync()?.join()?;
        drop(plan);
        drop(output);
        let file = storage(&tmp)?;
        let actual = file.Properties()?.GetVideoPropertiesAsync()?.join()?;
        if actual.Width()? != width
            || actual.Height()? != height
            || actual
                .Duration()?
                .Duration
                .abs_diff(props.Duration()?.Duration)
                > 1_500_000
            || location(source, limit).as_ref() != Some(&dest)
        {
            return Err("incomplete cache".into());
        }
        drop(actual);
        drop(file);
        if !dest.exists() {
            fs::rename(&tmp, &dest)?;
        }
        purge(dir);
        Ok(())
    };
    let result = run();
    let _ = fs::remove_file(tmp);
    result
}
pub fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(2);
    let path = PathBuf::from(args.next().ok_or("path")?);
    let limit = args.next().ok_or("limit")?.to_string_lossy().parse()?;
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let result = encode(&path, limit);
    unsafe {
        RoUninitialize();
    }
    result
}
