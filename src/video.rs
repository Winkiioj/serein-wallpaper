pub mod proxy;
use crate::Result;
use crate::display::Display;
use std::{cell::Cell, path::Path};
use windows::{
    Win32::{Foundation::*, Media::MediaFoundation::*, UI::WindowsAndMessaging::*},
    core::{BOOL, HSTRING, implement, w},
};

pub const MEDIA: u32 = WM_APP + 33;
pub const READY: isize = 1;
pub const REPEAT: isize = 2;
pub const FAILED: isize = 3;
pub const PLAYING: isize = 4;
pub const PAUSED: isize = 5;

#[implement(IMFPMediaPlayerCallback)]
struct Notification {
    sink: isize,
    generation: usize,
}
impl IMFPMediaPlayerCallback_Impl for Notification_Impl {
    fn OnMediaPlayerEvent(&self, header: *const MFP_EVENT_HEADER) {
        // Callbacks can arrive after a replacement. Only the owner window
        // decides whether this generation is still the active one.
        unsafe {
            let Some(event) = header.as_ref() else {
                return;
            };
            let signal = match event.eEventType {
                MFP_EVENT_TYPE_ERROR => FAILED,
                MFP_EVENT_TYPE_MEDIAITEM_SET | MFP_EVENT_TYPE_PLAY if event.hrEvent.is_err() => {
                    FAILED
                }
                MFP_EVENT_TYPE_MEDIAITEM_SET => READY,
                MFP_EVENT_TYPE_PLAYBACK_ENDED => REPEAT,
                MFP_EVENT_TYPE_PLAY => PLAYING,
                MFP_EVENT_TYPE_PAUSE => PAUSED,
                _ => return,
            };
            let _ = PostMessageW(
                Some(HWND(self.sink as _)),
                MEDIA,
                WPARAM(self.generation),
                LPARAM(signal),
            );
        }
    }
}

pub struct Host {
    pub hwnd: HWND,
    parent: HWND,
    pub display: Display,
    origin: POINT,
    after: HWND,
    shown: Cell<bool>,
    overlay_hidden: Cell<bool>,
    window_width: i32,
    pub width: i32,
    pub height: i32,
}

impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

// Explorer uses either a WorkerW sibling behind the icon host, or a
// composited Progman with both WorkerW and the icon view as children.
fn desktop() -> Result<(HWND, HWND)> {
    unsafe extern "system" fn inspect(hwnd: HWND, param: LPARAM) -> BOOL {
        unsafe {
            if FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), None).is_ok()
                && let Ok(worker) = FindWindowExW(None, Some(hwnd), w!("WorkerW"), None)
            {
                *(param.0 as *mut HWND) = worker;
                return false.into();
            }
            true.into()
        }
    }
    unsafe {
        let prog = FindWindowW(w!("Progman"), None)?;
        for attempt in 0..2 {
            if attempt > 0 {
                SendMessageTimeoutW(
                    prog,
                    0x052c,
                    WPARAM(0xd),
                    LPARAM(1),
                    SMTO_ABORTIFHUNG,
                    1200,
                    None,
                );
            }
            if GetWindowLongPtrW(prog, GWL_EXSTYLE) & WS_EX_NOREDIRECTIONBITMAP.0 as isize != 0
                && let Ok(view) = FindWindowExW(Some(prog), None, w!("SHELLDLL_DefView"), None)
                && FindWindowExW(Some(prog), None, w!("WorkerW"), None).is_ok()
            {
                return Ok((prog, view));
            }
            let mut worker = HWND::default();
            let _ = EnumWindows(Some(inspect), LPARAM((&raw mut worker) as isize));
            if !worker.is_invalid() {
                return Ok((worker, HWND_TOP));
            }
        }
        Err("无法连接资源管理器桌面，请稍后重试。".into())
    }
}

impl Host {
    pub fn show(&self) -> Result<()> {
        if !self.overlay_hidden.get() {
            self.position()?;
        }
        self.shown.set(true);
        Ok(())
    }

    fn position(&self) -> Result<()> {
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(self.after),
                self.origin.x,
                self.origin.y,
                self.window_width,
                self.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
        Ok(())
    }

    // Remember a renderer's show request even when it finishes loading behind the overlay.
    pub fn set_overlay_hidden(&self, hidden: bool) -> Result<bool> {
        if hidden == self.overlay_hidden.get() {
            return Ok(false);
        }
        if self.shown.get() {
            if hidden {
                unsafe {
                    SetWindowPos(
                        self.hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_HIDEWINDOW,
                    )?;
                }
            } else {
                self.position()?;
            }
        }
        self.overlay_hidden.set(hidden);
        Ok(!hidden && self.shown.get())
    }
    pub fn alive(&self) -> bool {
        unsafe {
            IsWindow(Some(self.hwnd)).as_bool() && GetParent(self.hwnd).ok() == Some(self.parent)
        }
    }
    pub fn create_preview(parent: HWND, rect: RECT) -> Result<Self> {
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let origin = POINT {
            x: rect.left,
            y: rect.top,
        };
        let mut points = [origin];
        unsafe {
            windows::Win32::Graphics::Gdi::MapWindowPoints(Some(parent), None, &mut points);
            let [screen] = points;
            let display = Display {
                area: RECT {
                    left: screen.x,
                    top: screen.y,
                    right: screen.x + width,
                    bottom: screen.y + height,
                },
                primary: false,
            };
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("Static"),
                w!("Serein.PreviewSurface"),
                WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                origin.x,
                origin.y,
                width,
                height,
                Some(parent),
                None,
                None,
                None,
            )?;
            Ok(Self {
                hwnd,
                parent,
                after: HWND_TOP,
                shown: Cell::new(false),
                overlay_hidden: Cell::new(false),
                window_width: width,
                display,
                origin,
                width,
                height,
            })
        }
    }
    pub fn create_on(display: Display) -> Result<Self> {
        Self::create_desktop(display, crate::win::nvidia_overlay_running())
    }

    fn create_desktop(display: Display, nvidia_overlay: bool) -> Result<Self> {
        use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, SetWindowRgn};

        let (parent, after) = desktop()?;
        let [width, height] = display.size();
        // An exact monitor-sized HWND triggers NVIDIA's fullscreen detection.
        // Clip the extra column so the wallpaper still fills only its own display.
        let window_width = width + i32::from(nvidia_overlay);
        unsafe {
            let mut points = [POINT {
                x: display.area.left,
                y: display.area.top,
            }];
            windows::Win32::Graphics::Gdi::MapWindowPoints(None, Some(parent), &mut points);
            let [origin] = points;
            let mut style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT;
            if after != HWND_TOP {
                style |= WS_EX_LAYERED;
            }
            let hwnd = CreateWindowExW(
                style,
                w!("Static"),
                w!("Serein.Layer"),
                WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                origin.x,
                origin.y,
                window_width,
                height,
                Some(parent),
                None,
                None,
                None,
            )?;
            let host = Self {
                hwnd,
                parent,
                after,
                shown: Cell::new(false),
                overlay_hidden: Cell::new(false),
                window_width,
                display,
                origin,
                width,
                height,
            };
            if after != HWND_TOP {
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
            }
            if nvidia_overlay {
                let region = CreateRectRgn(0, 0, width, height);
                if region.is_invalid() {
                    return Err("无法创建壁纸裁剪区域。".into());
                }
                if SetWindowRgn(hwnd, Some(region), true) == 0 {
                    let _ = DeleteObject(region.into());
                    return Err("无法设置壁纸窗口的显示边界。".into());
                }
            }
            Ok(host)
        }
    }

    pub fn matches_nvidia_overlay(&self, running: bool) -> bool {
        (self.window_width > self.width) == running
    }
}

pub struct Video {
    player: IMFPMediaPlayer,
    pub(crate) host: Host,
    pub generation: usize,
    pub ready: bool,
    pub paused: bool,
    contain: bool,
    cache: Option<proxy::Cache>,
    pub optimized: bool,
    visible: bool,
}

fn cover(w: f32, h: f32, screen: f32) -> MFVideoNormalizedRect {
    let ratio = w / h / screen;
    let dx = (1. - 1. / ratio).max(0.) / 2.;
    let dy = (1. - ratio).max(0.) / 2.;
    MFVideoNormalizedRect {
        left: dx,
        top: dy,
        right: 1. - dx,
        bottom: 1. - dy,
    }
}

impl Video {
    pub fn prepare(
        sink: HWND,
        generation: usize,
        path: &Path,
        limit: u32,
        display: Display,
        create_proxy: bool,
    ) -> Result<Self> {
        let cache = proxy::Cache::open(path, limit, create_proxy);
        if let Some(c) = cache.as_ref().filter(|c| c.ready()) {
            if let Ok(mut video) = Self::open_on(sink, generation, &c.path, display) {
                video.optimized = true;
                return Ok(video);
            }
            return Self::open_on(sink, generation, path, display);
        }
        let mut video = Self::open_on(sink, generation, path, display)?;
        video.cache = cache;
        Ok(video)
    }
    pub fn building_proxy(&self) -> bool {
        self.cache.is_some()
    }
    pub fn proxy_failed(&mut self) -> bool {
        if self
            .cache
            .as_mut()
            .is_some_and(proxy::Cache::finished_without_output)
        {
            self.cache = None;
            true
        } else {
            false
        }
    }
    pub fn swap_pending(&self) -> bool {
        self.cache.as_ref().is_some_and(proxy::Cache::ready)
    }
    #[cfg(test)]
    pub fn open(sink: HWND, generation: usize, path: &Path) -> Result<Self> {
        Self::open_on(sink, generation, path, crate::display::primary()?)
    }
    pub fn open_on(sink: HWND, generation: usize, path: &Path, display: Display) -> Result<Self> {
        Self::open_in(sink, generation, path, Host::create_on(display)?, false)
    }
    pub fn open_in(
        sink: HWND,
        generation: usize,
        path: &Path,
        host: Host,
        contain: bool,
    ) -> Result<Self> {
        let mut player = None;
        let callback: IMFPMediaPlayerCallback = Notification {
            sink: sink.0 as isize,
            generation,
        }
        .into();
        unsafe {
            MFPCreateMediaPlayer(
                None,
                false,
                MFP_OPTION_FREE_THREADED_CALLBACK,
                &callback,
                Some(host.hwnd),
                Some(&mut player),
            )?;
            let this = Self {
                player: player.ok_or("无法启动系统播放器。")?,
                host,
                generation,
                ready: false,
                paused: false,
                contain,
                cache: None,
                optimized: false,
                visible: false,
            };
            let mut item = None;
            this.player
                .CreateMediaItemFromURL(&HSTRING::from(path.as_os_str()), true, 0, Some(&mut item))
                .map_err(|_| "系统无法打开这个视频，请尝试 H.264 MP4。")?;
            let item = item.ok_or("视频不存在。")?;
            let mut has_video = BOOL::default();
            item.HasVideo(Some(&mut has_video), None)?;
            if !has_video.as_bool() {
                return Err("文件没有视频轨道。".into());
            }
            use windows::Win32::System::Com::StructuredStorage::{
                PropVariantClear, PropVariantToGUID,
            };
            for stream in 0..item.GetNumberOfStreams().unwrap_or(0) {
                if let Ok(mut kind) = item.GetStreamAttribute(stream, &MF_MT_MAJOR_TYPE) {
                    let is_audio =
                        PropVariantToGUID(&kind).is_ok_and(|guid| guid == MFMediaType_Audio);
                    let _ = PropVariantClear(&mut kind);
                    if is_audio {
                        let _ = item.SetStreamSelection(stream, false);
                    }
                }
            }
            this.player.SetMute(true)?;
            this.player.SetMediaItem(&item)?;
            Ok(this)
        }
    }
    pub fn start(&mut self) -> Result<()> {
        unsafe {
            let h = &self.host;
            let mut s = SIZE::default();
            if !self.contain
                && self.player.GetNativeVideoSize(None, Some(&mut s)).is_ok()
                && s.cx > 0
                && s.cy > 0
            {
                let crop = cover(s.cx as f32, s.cy as f32, h.width as f32 / h.height as f32);
                let _ = self.player.SetVideoSourceRect(&crop);
                let _ = self.player.SetAspectRatioMode(0);
            }
            self.player.Play()?;
            self.ready = true;
            self.paused = false;
        }
        Ok(())
    }
    pub fn show(&mut self) -> Result<()> {
        if self.visible {
            return Ok(());
        }
        self.host.show()?;
        self.visible = true;
        unsafe {
            let _ = self.player.UpdateVideo();
        }
        Ok(())
    }
    pub fn repeat(&self) -> Result<()> {
        if !self.paused {
            unsafe {
                self.player.Play()?;
            }
        }
        Ok(())
    }
    pub fn set_overlay_hidden(&self, hidden: bool) -> Result<()> {
        if self.host.set_overlay_hidden(hidden)? && self.ready {
            unsafe {
                let _ = self.player.UpdateVideo();
            }
        }
        Ok(())
    }
    pub fn pause(&mut self, on: bool) -> Result<()> {
        if self.ready && on != self.paused {
            unsafe {
                if on {
                    self.player.Pause()?;
                } else {
                    self.player.Play()?;
                }
            }
            self.paused = on;
        }
        Ok(())
    }
    pub fn alive(&self) -> bool {
        self.host.alive()
    }
}
impl Drop for Video {
    fn drop(&mut self) {
        unsafe {
            let _ = self.player.Shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_retains_a_pending_or_visible_surface() -> Result<()> {
        unsafe {
            let parent = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("Static"),
                w!(""),
                WS_POPUP,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )?;
            let host = Host::create_preview(
                parent,
                RECT {
                    left: 0,
                    top: 0,
                    right: 100,
                    bottom: 100,
                },
            )?;
            let shown = || GetWindowLongW(host.hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0;
            assert!(!host.set_overlay_hidden(true)?);
            host.show()?;
            assert!(!shown());
            assert!(host.set_overlay_hidden(false)? && shown());
            assert!(!host.set_overlay_hidden(false)? && shown());
            assert!(!host.set_overlay_hidden(true)? && !shown() && host.alive());
            assert!(host.set_overlay_hidden(false)? && shown());
            drop(host);
            DestroyWindow(parent)?;
        }
        Ok(())
    }

    #[test]
    fn cover_is_centered() {
        let tall = cover(1080., 1920., 16. / 9.);
        assert!(tall.top > 0.3 && tall.left == 0. && tall.top + tall.bottom == 1.);
        let wide = cover(3440., 1440., 16. / 9.);
        assert!(wide.left > 0.1 && wide.top == 0. && wide.left + wide.right == 1.);
    }

    #[test]
    #[ignore = "requires a live Explorer desktop and Media Foundation"]
    fn hidden_playback() -> Result<()> {
        use std::time::{Duration, Instant};
        let _com = crate::win::Apartment::new()?;
        unsafe {
            let sink = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("Static"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )?;
            let mut video =
                Video::open(sink, 1, &std::env::current_dir()?.join("assets/dusk.mp4"))?;
            assert!(video.alive());
            let deadline = Instant::now() + Duration::from_secs(23);
            let mut repeats = 0;
            let mut paused = false;
            while Instant::now() < deadline {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == MEDIA && msg.hwnd == sink {
                        match msg.lParam.0 {
                            READY => video.start()?,
                            FAILED => return Err("playback failed".into()),
                            PLAYING if !paused => video.pause(true)?,
                            PAUSED => {
                                paused = true;
                                video.pause(false)?;
                            }
                            REPEAT => {
                                repeats += 1;
                                video.repeat()?;
                            }
                            PLAYING if repeats > 0 => {
                                std::thread::sleep(Duration::from_millis(500));
                                assert_eq!(video.player.GetState()?, MFP_MEDIAPLAYER_STATE_PLAYING);
                                drop(video);
                                DestroyWindow(sink)?;
                                return Ok(());
                            }
                            _ => {}
                        }
                    } else {
                        DispatchMessageW(&msg);
                    }
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            Err(format!("timeout, paused={paused} repeats={repeats}").into())
        }
    }
}

#[test]
#[ignore = "requires the Windows interactive Explorer desktop"]
fn hosts_align_in_screen_coordinates() -> Result<()> {
    use windows::Win32::{
        Graphics::Gdi::{GDI_REGION_TYPE, GetWindowRgnBox, SIMPLEREGION},
        UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
    };

    // Match the wallpaper agent's physical coordinates on scaled displays.
    let dpi = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    assert!(!dpi.is_invalid());
    let _com = crate::win::Apartment::new()?;
    let mut left = crate::display::primary()?;
    let mut right = left;
    let middle = left.area.left + left.size()[0] / 2;
    left.area.right = middle;
    right.area.left = middle;
    for nvidia_overlay in [false, true] {
        for display in [left, right] {
            let host = Host::create_desktop(display, nvidia_overlay)?;
            let [width, height] = display.size();
            assert_eq!([host.width, host.height], [width, height]);

            let mut expected = display.area;
            expected.right += i32::from(nvidia_overlay);
            let mut actual = RECT::default();
            let mut clip = RECT::default();
            let region = unsafe {
                GetWindowRect(host.hwnd, &mut actual)?;
                GetWindowRgnBox(host.hwnd, &mut clip)
            };
            assert_eq!(actual, expected);
            if nvidia_overlay {
                assert_eq!(region, SIMPLEREGION);
                assert_eq!(
                    clip,
                    RECT {
                        right: width,
                        bottom: height,
                        ..Default::default()
                    }
                );
            } else {
                assert_eq!(region, GDI_REGION_TYPE(0));
            }
            assert!(host.alive());
        }
    }
    Ok(())
}
