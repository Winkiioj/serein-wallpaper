//! The network helper runs only in response to a panel action. Its standard
//! streams carry typed events, never credentials, log output or session URLs.
use crate::{
    Result,
    library::{self, Item},
};
use serde::Deserialize;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::windows::fs::MetadataExt,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Instant,
};

pub fn root() -> PathBuf {
    if cfg!(test) && std::env::var_os("SEREIN_TEST_OWNED").is_none() {
        return library::home().join(".local/tmp/workshop-integration");
    }
    library::home().join("data").join("workshop")
}
fn helper() -> PathBuf {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned))
        .unwrap_or_default();
    let bundled = dir.join("steam/Serein.Workshop.exe");
    if !cfg!(test) && bundled.is_file() {
        return bundled;
    }
    if library::home() == Path::new(env!("CARGO_MANIFEST_DIR")) {
        return library::home().join("target/workshop/Serein.Workshop.exe");
    }
    bundled
}
pub fn logged_in() -> bool {
    root().join("session.dpapi").is_file()
}
pub fn logout() -> Result<()> {
    for name in ["session.dpapi", "session.dpapi.new"] {
        let path = root().join(name);
        if path.exists() {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}
pub fn preview_path(id: u64, updated: u32) -> PathBuf {
    root().join(format!("previews/{id}-{updated}.img"))
}
pub fn item_id(item: &Item) -> Option<u64> {
    if item.source != crate::library::Source::Steam {
        return None;
    }
    for dir in item.path.ancestors().skip(1) {
        if dir.parent().is_some_and(|parent| {
            parent.ends_with("workshop/library") || parent.ends_with("workshop/content/431960")
        }) {
            return dir.file_name()?.to_str()?.parse().ok();
        }
    }
    item.path.parent()?.file_name()?.to_str()?.parse().ok()
}
pub fn installed(id: u64) -> Option<Item> {
    library::project(&root().join("library").join(id.to_string()))
}

fn is_regular(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & 0x400 == 0
}

pub fn download_folder(item: &Item) -> Option<PathBuf> {
    let id = item_id(item)?;
    let base = root().join("library");
    let folder = base.join(id.to_string());
    let resolved_base = base.canonicalize().ok()?;
    (item.path.starts_with(&folder)
        && resolved_base.starts_with(library::home().canonicalize().ok()?)
        && fs::symlink_metadata(&base)
            .ok()
            .is_some_and(|meta| meta.is_dir() && is_regular(&meta))
        && fs::symlink_metadata(&folder)
            .ok()
            .is_some_and(|meta| meta.is_dir() && is_regular(&meta))
        && folder.canonicalize().ok()?.parent()? == resolved_base)
        .then_some(folder)
}

pub fn cover_cache(clear: bool) -> Result<u64> {
    cover_cache_at(&root().join("previews"), clear)
}

fn cover_cache_at(dir: &Path, clear: bool) -> Result<u64> {
    match fs::symlink_metadata(dir) {
        Ok(meta)
            if meta.is_dir()
                && is_regular(&meta)
                && dir
                    .canonicalize()?
                    .starts_with(library::home().canonicalize()?) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        _ => return Err("无法访问工坊封面缓存目录。".into()),
    }
    let mut bytes = 0u64;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry
            .path()
            .extension()
            .is_some_and(|suffix| suffix == "img")
        {
            let metadata = fs::symlink_metadata(entry.path())?;
            if metadata.is_file() && is_regular(&metadata) {
                if clear {
                    fs::remove_file(entry.path())?;
                }
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    Ok(bytes)
}

fn promote(base: &Path, id: u64) -> Result<Item> {
    if id == 0 {
        return Err("工坊 ID 无效".into());
    }
    let pending = base.join("pending").join(id.to_string());
    let dest = base.join("library").join(id.to_string());
    let item = library::project(&pending).ok_or("下载内容不完整，或此类型暂不支持。")?;
    if item.kind.project() {
        crate::project::Project::open(&item.path, item.kind)?;
    }
    if dest.exists() {
        return Err("已有同名项目，为保护本地文件未覆盖。".into());
    }
    fs::create_dir_all(base.join("library"))?;
    if !dest
        .parent()
        .unwrap()
        .canonicalize()?
        .starts_with(base.canonicalize()?)
        || !pending.canonicalize()?.starts_with(base.canonicalize()?)
    {
        return Err("工坊目录超出数据文件夹范围。".into());
    }
    fs::rename(pending, &dest)?;
    library::project(&dest).ok_or_else(|| "项目导入失败。".into())
}
pub fn finish(id: u64) -> Result<Item> {
    promote(&root(), id)
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Entry {
    pub id: u64,
    pub title: String,
    pub media: String,
    pub bytes: u64,
    pub updated: u32,
    pub subs: u64,
    #[serde(default)]
    pub resolution: String,
}
impl Entry {
    pub fn media_kind(&self) -> Option<library::Kind> {
        match self.media.as_str() {
            "Scene" => Some(library::Kind::Scene),
            "Web" => Some(library::Kind::Web),
            "Video" => Some(library::Kind::Video),
            "Image" => Some(library::Kind::Image),
            _ => None,
        }
    }
    pub fn label(&self) -> &'static str {
        self.media_kind().map_or("工坊", library::Kind::label)
    }
    pub fn size(&self) -> String {
        if self.bytes == 0 {
            "大小未知".into()
        } else if self.bytes < 1 << 20 {
            format!("{} KB", self.bytes.div_ceil(1024))
        } else {
            format!("{:.1} MB", self.bytes as f64 / 1048576.)
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct BrowsePosition {
    pub page: u32,
    pub offset: u32,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Event {
    List {
        items: Vec<Entry>,
        total: u32,
        #[serde(default)]
        next: Option<BrowsePosition>,
    },
    Image {
        id: u64,
        #[serde(default)]
        updated: u32,
    },
    Subscriptions {
        ids: Vec<u64>,
    },
    Qr {
        side: usize,
        bits: String,
    },
    Progress {
        percent: u8,
    },
    Error {
        code: String,
    },
    Done,
}
pub fn message(code: &str) -> &'static str {
    match code {
        "license" => "当前 Steam 账号没有 Wallpaper Engine 下载权限。",
        "login" => "请先使用 Steam 手机应用扫码登录。",
        "expired" => "Steam 登录已失效，请重新扫码。",
        "network" => "无法连接 Steam，请检查网络后重试。",
        "subscription" => "Steam 尚未确认订阅状态，请刷新后重试。",
        "query" => "Steam 工坊查询失败，请重试或更换关键词。",
        "unsupported" => "该项目不可用，或项目类型不受支持。",
        "unsafe" => "项目包含不安全的文件路径，下载已中止。",
        "disk" => "无法写入工坊目录，请检查磁盘空间与权限。",
        "challenge" => "二维码不可用，请重新登录。",
        "unavailable" | "incomplete" => "Steam 未能提供完整项目，请检查权限后重试。",
        "timeout" => "Steam 响应超时，请重试。",
        _ => "工坊组件异常退出，请检查便携包是否完整。",
    }
}
pub fn search_term(s: &str) -> String {
    let s = s.trim();
    for prefix in [
        "https://steamcommunity.com/sharedfiles/filedetails/",
        "https://steamcommunity.com/workshop/filedetails/",
    ] {
        if let Some(q) = s.strip_prefix(prefix).and_then(|v| v.strip_prefix('?'))
            && let Some(id) = q.split('&').find_map(|x| x.strip_prefix("id="))
            && let Ok(n) = id.parse::<u64>()
        {
            return n.to_string();
        }
    }
    s.chars().take(120).collect()
}
pub fn qr(side: usize, bits: &str) -> Option<cpui::Bitmap> {
    if !(29..=185).contains(&side)
        || bits.len() != side * side
        || bits.bytes().any(|c| !matches!(c, b'0' | b'1'))
    {
        return None;
    }
    let scale = (480 / side).max(1);
    let size = scale * side;
    let mut pixels = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let b = if bits.as_bytes()[y / scale * side + x / scale] == b'1' {
                0
            } else {
                255
            };
            pixels.extend([b, b, b, 255]);
        }
    }
    cpui::Bitmap::from_rgba(size as u32, size as u32, pixels)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Browse,
    Cover,
    Login,
    Download(u64),
    Subscriptions,
    ChangeSubscription,
}
pub struct Job {
    child: Child,
    events: Receiver<Event>,
    pub task: Task,
    last: Instant,
}
impl Job {
    pub fn start(task: Task, request: serde_json::Value, waker: cpui::Waker) -> Result<Self> {
        let dir = root();
        let tmp = dir.join("temp");
        fs::create_dir_all(&tmp)?;
        let exe = helper();
        if !exe.is_file() {
            return Err("缺少 Steam 下载组件，请使用完整便携包。".into());
        }
        let mut child = Command::new(exe)
            .current_dir(&dir)
            .env("DOTNET_BUNDLE_EXTRACT_BASE_DIR", dir.join("runtime"))
            .env("TEMP", &tmp)
            .env("TMP", &tmp)
            .env("DOTNET_CLI_HOME", &dir)
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .env("DOTNET_EnableDiagnostics", "0")
            .env("DOTNET_GCConserveMemory", "7")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (tx, events) = mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        let mut job = Self {
            child,
            events,
            task,
            last: Instant::now(),
        };
        let mut stdin = job.child.stdin.take().unwrap();
        writeln!(stdin, "{request}")?;
        drop(stdin);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let Ok(event) = serde_json::from_str::<Event>(&line) else {
                    continue;
                };
                if tx.send(event).is_err() {
                    return;
                }
                waker.wake();
            }
            drop(tx);
            waker.wake();
        });
        Ok(job)
    }
    pub fn until_timeout(&self) -> std::time::Duration {
        let seconds = match self.task {
            Task::Browse | Task::Subscriptions | Task::ChangeSubscription => 75,
            Task::Cover => 30,
            Task::Login => 150,
            Task::Download(_) => 300,
        };
        std::time::Duration::from_secs(seconds).saturating_sub(self.last.elapsed())
    }
    pub fn poll(&mut self) -> Option<Event> {
        match self.events.try_recv() {
            Ok(ev) => {
                self.last = Instant::now();
                Some(ev)
            }
            Err(mpsc::TryRecvError::Disconnected) => Some(Event::Error {
                code: "exit".into(),
            }),
            Err(mpsc::TryRecvError::Empty) => {
                self.until_timeout().is_zero().then(|| Event::Error {
                    code: "timeout".into(),
                })
            }
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn link_and_qr() {
        assert_eq!(
            search_term(" https://steamcommunity.com/sharedfiles/filedetails/?id=9876543&x=4 "),
            "9876543"
        );
        assert_eq!(search_term(" 星环 "), "星环");
        assert!(qr(8, "").is_none());
        assert!(qr(41, &"0".repeat(41 * 41)).is_some());
        assert!(qr(41, &"1".repeat(41 * 41 - 1)).is_none());
    }
    #[test]
    fn clears_cached_covers_only() -> Result<()> {
        let dir = root().join(format!("cover-clean-test-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        let cover = dir.join("1-0.img");
        let partial = dir.join("2-0.img.100.part");
        let other = dir.join("other.json");
        fs::write(&cover, b"cover")?;
        fs::write(&partial, b"partial")?;
        fs::write(&other, b"different data")?;
        assert_eq!(cover_cache_at(&dir, false)?, 5);
        assert_eq!(cover_cache_at(&dir, true)?, 5);
        assert!(!cover.exists() && partial.exists() && other.exists());
        fs::remove_file(partial)?;
        fs::remove_file(other)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    fn staging_visibility_and_conflicts() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "stage-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let pending = dir.join("pending/24");
        fs::create_dir_all(&pending)?;
        fs::write(
            pending.join("project.json"),
            br#"{"type":"web","file":"index.html","title":"Demo"}"#,
        )?;
        assert!(promote(&dir, 24).is_err());
        fs::write(pending.join("index.html"), b"ok")?;
        let item = promote(&dir, 24)?;
        assert_eq!(item.kind, library::Kind::Web);
        assert!(item.path.ends_with("library/24/project.json"));
        fs::create_dir_all(&pending)?;
        fs::write(
            pending.join("project.json"),
            br#"{"type":"web","file":"index.html"}"#,
        )?;
        fs::write(pending.join("index.html"), b"bad")?;
        assert!(promote(&dir, 24).is_err());
        assert_eq!(fs::read(dir.join("library/24/index.html"))?, b"ok");
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
