use crate::{
    Result,
    display::{self, Display},
    library::{self, Item, Kind},
    scene::Scene,
    video::{self, Video},
    web::{self, Web},
    win,
};
use serde::{Deserialize, Serialize};
#[cfg(test)]
#[path = "diagnostics.rs"]
mod diagnostics;
use std::{cell::RefCell, env, process::Command, time::Instant};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            LibraryLoader::GetModuleHandleW, Power::*, RemoteDesktop::*, Threading::CreateMutexW,
        },
        UI::{Accessibility::*, HiDpi::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, w},
};

const CLASS: PCWSTR = w!("Serein.Wallpaper.Agent.1");
pub const TITLE: &str = "霁光 · Serein";
const TRAY: u32 = WM_APP + 20;
const CONTROL: u32 = WM_APP + 21;
const OPEN: usize = 1;
pub const APPLY: usize = 2;
pub const TOGGLE: usize = 3;
pub const STOP: usize = 4;
pub const AUTO: usize = 5;
pub const EXIT: usize = 6;
const PROFILE: usize = 7;
pub const PROFILE_ACTION: usize = 0x120;
pub const PROFILES: [(u8, &str); 3] = [
    (0, "节能 · 20 FPS"),
    (1, "均衡 · 30 FPS"),
    (2, "流畅 · 45 FPS"),
];
pub const FIT: usize = 8;
pub const PRIMARY_ONLY: usize = 9;
const HEALTH: usize = 1;
const DISPLAY_SETTLE: usize = 3;
const OCCLUSION_SETTLE: usize = 4;
pub const RESOLUTION_ACTION: usize = 0x100;
pub const RESOLUTIONS: [u32; 7] = [0, 960, 1280, 1920, 2560, 3840, 5120];

pub fn resolution_size(size: [u32; 2], limit: u32) -> [u32; 2] {
    let long = size[0].max(size[1]);
    if limit == 0 || limit >= long {
        return size;
    }
    size.map(|n| {
        ((f64::from(n) * f64::from(limit) / f64::from(long) / 2.).round() as u32 * 2).max(2)
    })
}
const FRAME: usize = 2;
const WEB_RELEASE_SECONDS: u64 = 60;
const DISPLAY_STATE: windows::core::GUID =
    windows::core::GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
const SESSION: &str = "session.json";
const REQUEST: &str = "selection.json";

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub current: Option<Item>,
    pub manual: bool,
    pub auto: bool,
    pub suspended: bool,
    pub error: String,
    pub note: String,
    pub quality: u8,
    pub fit: bool,
    pub resolution: u32,
    pub source_size: [u32; 2],
    pub primary_only: bool,
    pub display_count: usize,
    pub covered_displays: usize,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            current: None,
            manual: false,
            auto: true,
            suspended: false,
            error: String::new(),
            note: String::new(),
            quality: 0,
            fit: false,
            resolution: 0,
            source_size: [0; 2],
            primary_only: false,
            display_count: 0,
            covered_displays: 0,
        }
    }
}
impl Session {
    pub fn load() -> Self {
        library::read(SESSION).unwrap_or_default()
    }
    pub fn dynamic(&self) -> bool {
        self.current.as_ref().is_some_and(|i| i.kind != Kind::Image)
    }
    pub fn profile(&self) -> (&'static str, u32) {
        match self.quality {
            1 => ("均衡", 30),
            2 => ("流畅", 45),
            _ => ("节能", 20),
        }
    }
    pub fn resolution_available(&self, limit: u32) -> bool {
        limit == 0
            || self.current.as_ref().is_some_and(|item| {
                item.kind != Kind::Image
                    && limit < self.source_size[0].max(self.source_size[1])
                    && (item.kind != Kind::Video || limit <= 3840)
            })
    }
    fn output_limit(&self) -> u32 {
        if self.resolution_available(self.resolution) {
            self.resolution
        } else {
            0
        }
    }
}

fn find() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, None).ok() }
}
pub fn send(action: usize, selection: Option<&Item>) -> Result<Session> {
    if let Some(i) = selection {
        library::save(REQUEST, i)?;
    }
    let hwnd = find().ok_or("后台已退出，请重新启动霁光。")?;
    let mut code = 0;
    unsafe {
        if SendMessageTimeoutW(
            hwnd,
            CONTROL,
            WPARAM(action),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            5000,
            Some(&mut code),
        )
        .0 == 0
        {
            return Err("后台响应超时，请稍后重试。".into());
        }
    }
    if code != 1 {
        return Err("后台忙碌或数据目录不可写。".into());
    }
    Ok(Session::load())
}

fn panel() {
    unsafe {
        if let Ok(win) = FindWindowW(None, &HSTRING::from(TITLE)) {
            if IsIconic(win).as_bool() {
                let _ = ShowWindow(win, SW_RESTORE);
            }
            let _ = SetForegroundWindow(win);
        } else if let Ok(exe) = env::current_exe() {
            let _ = Command::new(exe).arg("--panel").spawn();
        }
    }
}

struct Agent {
    hwnd: HWND,
    state: Session,
    video: Vec<Video>,
    scene: Vec<Scene>,
    web: Vec<Web>,
    displays: Vec<Display>,
    web_idle: Option<Instant>,
    frame_period: u32,
    nvidia_overlay_open: bool,
    generation: usize,
    locked: bool,
    screen_off: bool,
    taskbar: u32,
    retries: u8,
}

impl Agent {
    fn new(hwnd: HWND, state: Session) -> Self {
        Self {
            hwnd,
            state,
            video: Vec::new(),
            scene: Vec::new(),
            web: Vec::new(),
            displays: Vec::new(),
            web_idle: None,
            frame_period: 0,
            nvidia_overlay_open: false,
            generation: 0,
            locked: false,
            screen_off: false,
            taskbar: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            retries: 0,
        }
    }
    fn tray(&self, kind: NOTIFY_ICON_MESSAGE) {
        unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let icon = LoadIconW(module, PCWSTR(1 as _))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default();
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: TRAY,
                hIcon: icon,
                ..Default::default()
            };
            for (to, c) in data.szTip.iter_mut().zip(TITLE.encode_utf16()) {
                *to = c;
            }
            let _ = Shell_NotifyIconW(kind, &data);
        }
    }

    fn menu(&self) -> Result<()> {
        unsafe {
            let menu = CreatePopupMenu()?;
            AppendMenuW(menu, MF_STRING, OPEN, w!("打开霁光"))?;
            if self.state.dynamic() {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    TOGGLE,
                    if self.state.manual {
                        w!("继续播放")
                    } else {
                        w!("暂停播放")
                    },
                )?;
                AppendMenuW(menu, MF_STRING, STOP, w!("停止动态壁纸"))?;
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            AppendMenuW(menu, MF_STRING, EXIT, w!("退出霁光"))?;
            let mut p = POINT::default();
            GetCursorPos(&mut p)?;
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                None,
                self.hwnd,
                None,
            )
            .0;
            DestroyMenu(menu)?;
            if cmd > 0 {
                PostMessageW(Some(self.hwnd), CONTROL, WPARAM(cmd as usize), LPARAM(0))?;
            }
        }
        Ok(())
    }

    fn stop(&mut self) {
        self.video.clear();
        self.scene.clear();
        self.web.clear();
        self.displays.clear();
        self.state.display_count = 0;
        self.state.covered_displays = 0;
        self.web_idle = None;
        self.frame_period = 0;
        self.nvidia_overlay_open = false;
        self.state.note.clear();
        self.state.current = None;
        self.state.suspended = false;
        self.state.manual = false;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HEALTH);
            let _ = KillTimer(Some(self.hwnd), FRAME);
            let _ = KillTimer(Some(self.hwnd), OCCLUSION_SETTLE);
        }
    }

    fn activate(&mut self, item: Item) -> Result<()> {
        if !item.path.is_file() || !item.path.is_absolute() {
            return Err("找不到文件，请刷新壁纸库。".into());
        }
        if !item.kind.project() && library::media(&item.path) != Some(item.kind) {
            return Err("不支持的文件类型。".into());
        }
        let mut video = Vec::new();
        let mut scene = Vec::new();
        let mut web = Vec::new();
        let mut generation = self.generation;
        let (_, fps) = self.state.profile();
        let limit = self.state.resolution;
        let mut note = String::new();
        let displays = if item.kind == Kind::Image {
            Vec::new()
        } else {
            display::active(self.state.primary_only)?
        };
        let source_size = match item.kind {
            Kind::Image => {
                win::set_image(&item.path)?;
                win::media_size(&item.path, false).unwrap_or_default()
            }
            Kind::Video => {
                let size = win::media_size(&item.path, true).unwrap_or_default();
                let limit = if limit <= 3840 && limit < size[0].max(size[1]) {
                    limit
                } else {
                    0
                };
                for (index, &display) in displays.iter().enumerate() {
                    generation = generation.wrapping_add(1);
                    let next = Video::prepare(
                        self.hwnd,
                        generation,
                        &item.path,
                        limit,
                        display,
                        index == 0,
                    )?;
                    if index == 0 {
                        if next.optimized {
                            note = format!("视频 · {limit} px 档");
                        } else if next.building_proxy() {
                            note = "正在生成所选档位 · 暂播原片".into();
                        }
                    }
                    video.push(next);
                }
                size
            }
            Kind::Scene => {
                let max = if limit == 0 { 16384 } else { limit };
                for &display in &displays {
                    scene.push(Scene::open_on(&item, max, self.state.fit, display)?);
                }
                for next in &scene {
                    next.show()?;
                }
                note = scene[0].note.clone();
                scene[0].source_size
            }
            Kind::Web => {
                for &display in &displays {
                    generation = generation.wrapping_add(1);
                    web.push(Web::open_on(
                        &item, self.hwnd, generation, fps, limit, display,
                    )?);
                }
                note = "正在载入网页…".into();
                displays[0].size().map(|n| n as u32)
            }
        };
        self.stop();
        self.generation = generation;
        self.state.current = Some(item);
        self.state.source_size = source_size;
        self.state.note = note;
        self.state.display_count = displays.len();
        self.displays = displays;
        self.video = video;
        self.scene = scene;
        self.web = web;
        if self.state.dynamic() {
            unsafe {
                SetTimer(Some(self.hwnd), HEALTH, 1500, None);
            }
            self.policy()?;
        }
        self.retries = 0;
        Ok(())
    }
    fn policy(&mut self) -> Result<()> {
        if !self.state.dynamic() {
            return Ok(());
        }
        let occlusion = if self.screen_off || self.locked {
            vec![
                win::DesktopOcclusion {
                    covered: true,
                    nvidia_overlay: false
                };
                self.displays.len()
            ]
        } else {
            let check_coverage = self.state.auto
                && (self.scene.is_empty() || self.scene.iter().any(Scene::needs_updates));
            win::desktop_occlusion(&self.displays, check_coverage)
        };
        self.nvidia_overlay_open = occlusion.iter().any(|screen| screen.nvidia_overlay);
        self.state.covered_displays = occlusion
            .iter()
            .filter(|screen| screen.covered || screen.nvidia_overlay)
            .count();
        self.state.suspended =
            !occlusion.is_empty() && self.state.covered_displays == occlusion.len();
        let all_covered = !occlusion.is_empty() && occlusion.iter().all(|screen| screen.covered);
        self.web_memory_policy(all_covered, Instant::now())?;
        let manual = self.state.manual;
        for (video, screen) in self.video.iter_mut().zip(&occlusion) {
            video.set_overlay_hidden(screen.nvidia_overlay)?;
            video.pause(manual || screen.covered || screen.nvidia_overlay)?;
        }
        for (web, screen) in self.web.iter_mut().zip(&occlusion) {
            web.host.set_overlay_hidden(screen.nvidia_overlay)?;
            let hidden = screen.covered || screen.nvidia_overlay;
            web.pause(manual || hidden, hidden)?;
        }
        for (scene, screen) in self.scene.iter_mut().zip(&occlusion) {
            scene.set_overlay_hidden(screen.nvidia_overlay)?;
            scene.pause(manual || screen.covered || screen.nvidia_overlay);
        }
        self.scene_timer();
        Ok(())
    }

    fn scene_timer(&mut self) {
        let target = 1000 / self.state.profile().1;
        let cadence = self
            .scene
            .iter()
            .filter_map(|scene| scene.frame_interval(target))
            .min()
            .unwrap_or(0);
        if cadence != self.frame_period {
            self.frame_period = cadence;
            unsafe {
                if cadence == 0 {
                    let _ = KillTimer(Some(self.hwnd), FRAME);
                } else {
                    SetTimer(Some(self.hwnd), FRAME, cadence, None);
                }
            }
        }
    }

    // A suspended renderer still keeps its browser process tree. Give transient
    // pauses a grace period, then release the controller in the economy profile.
    fn web_memory_policy(&mut self, automatic: bool, now: Instant) -> Result<()> {
        let Some(item) = self.state.current.as_ref().filter(|i| i.kind == Kind::Web) else {
            return Ok(());
        };
        if automatic && self.state.quality == 0 {
            let since = *self.web_idle.get_or_insert(now);
            if now.saturating_duration_since(since).as_secs() >= WEB_RELEASE_SECONDS
                && !self.web.is_empty()
            {
                self.web.clear();
                self.state.note = "已释放网页 · 恢复时重新载入".into();
            }
        } else {
            self.web_idle = None;
            if self.web.is_empty() {
                let mut web = Vec::with_capacity(self.displays.len());
                for &display in &self.displays {
                    self.generation = self.generation.wrapping_add(1);
                    web.push(Web::open_on(
                        item,
                        self.hwnd,
                        self.generation,
                        self.state.profile().1,
                        self.state.output_limit(),
                        display,
                    )?);
                }
                self.web = web;
                self.state.note = "正在载入网页…".into();
            }
        }
        Ok(())
    }

    fn web_released(&self) -> bool {
        self.web_idle.is_some() && self.web.is_empty()
    }

    fn control(&mut self, action: usize) -> Result<()> {
        match action {
            OPEN => panel(),
            APPLY => self.activate(library::read(REQUEST)?)?,
            TOGGLE if self.state.dynamic() => {
                let on = !self.state.manual;

                self.state.manual = on;
                self.policy()?;
            }
            STOP => self.stop(),
            PRIMARY_ONLY => {
                self.state.primary_only = !self.state.primary_only;
                if self.state.dynamic()
                    && let Err(err) = self.restore()
                {
                    self.state.primary_only = !self.state.primary_only;
                    return Err(err);
                }
            }
            FIT => {
                let fit = !self.state.fit;
                let result = self
                    .scene
                    .iter_mut()
                    .try_for_each(|scene| scene.set_fit(fit));
                if let Err(error) = result {
                    for scene in &mut self.scene {
                        let _ = scene.set_fit(self.state.fit);
                    }
                    return Err(error);
                }
                self.state.fit = fit;
            }
            action
                if (RESOLUTION_ACTION..RESOLUTION_ACTION + RESOLUTIONS.len()).contains(&action) =>
            {
                let limit = RESOLUTIONS[action - RESOLUTION_ACTION];
                if self.state.resolution_available(limit) && self.state.resolution != limit {
                    let old = self.state.resolution;
                    self.state.resolution = limit;
                    if let Err(e) = self.restore() {
                        self.state.resolution = old;
                        return Err(e);
                    }
                }
            }
            PROFILE => self.set_quality((self.state.quality % 3 + 1) % 3)?,
            action if (PROFILE_ACTION..PROFILE_ACTION + PROFILES.len()).contains(&action) => {
                self.set_quality((action - PROFILE_ACTION) as u8)?;
            }
            AUTO => {
                self.state.auto = !self.state.auto;
                self.policy()?;
            }
            EXIT => unsafe {
                if let Ok(panel) = FindWindowW(None, &HSTRING::from(TITLE)) {
                    let _ = PostMessageW(Some(panel), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                PostQuitMessage(0);
            },
            _ => {}
        }
        Ok(())
    }

    fn set_quality(&mut self, quality: u8) -> Result<()> {
        let old = self.state.quality;
        if old == quality {
            return Ok(());
        }
        self.state.quality = quality;
        let result = if self
            .state
            .current
            .as_ref()
            .is_some_and(|item| item.kind == Kind::Web)
        {
            self.restore()
        } else {
            self.policy()
        };
        if result.is_err() {
            self.state.quality = old;
        }
        result
    }

    fn restore(&mut self) -> Result<()> {
        let Some(item) = self.state.current.clone() else {
            return Ok(());
        };
        if item.kind != Kind::Image {
            let manual = self.state.manual;
            self.activate(item)?;
            self.state.manual = manual;
            self.policy()?;
        } else if win::current_image().as_deref() != Some(&item.path) {
            self.stop();
        }
        Ok(())
    }

    fn recover(&mut self) -> Result<()> {
        if let Err(err) = self.restore() {
            if self.retries < 5 {
                self.retries += 1;
                unsafe {
                    SetTimer(Some(self.hwnd), HEALTH, 2000, None);
                }
            } else {
                self.stop();
                return Err(err);
            }
        }
        Ok(())
    }

    fn event(&mut self, msg: u32, wp: usize, lp: isize) -> Result<bool> {
        match msg {
            CONTROL => {
                self.state.error.clear();
                self.control(wp)?;
            }
            TRAY => {
                match lp as u32 {
                    WM_LBUTTONUP => panel(),
                    WM_RBUTTONUP => self.menu()?,
                    _ => {}
                }
                return Ok(false);
            }
            web::STATUS => {
                let Some(w) = self.web.iter().find(|w| w.generation == wp) else {
                    return Ok(false);
                };
                if lp == 0 {
                    return Err("网页加载失败，请检查项目入口和 WebView2 运行时。".into());
                }
                w.host.show()?;
                if self.web.iter().all(Web::ready) {
                    self.state.note = format!("WebView2 · {} FPS", self.state.profile().1);
                }
                self.policy()?;
            }
            WM_TIMER if wp == FRAME => {
                for scene in &mut self.scene {
                    if let Err(err) = scene.tick() {
                        self.stop();
                        return Err(err);
                    }
                }
                self.scene_timer();
                return Ok(false);
            }
            WM_TIMECHANGE => {
                for scene in &mut self.scene {
                    scene.invalidate_clock();
                }
                self.scene_timer();
                return Ok(false);
            }
            video::MEDIA => {
                let Some(index) = self.video.iter().position(|v| v.generation == wp) else {
                    return Ok(false);
                };
                let v = &mut self.video[index];
                match lp {
                    video::READY => {
                        v.start()?;
                        self.policy()?;
                    }
                    video::PLAYING => {
                        v.show()?;
                        return Ok(false);
                    }
                    video::REPEAT => {
                        if v.swap_pending()
                            && !v.paused
                            && let Some(item) = self.state.current.clone()
                        {
                            self.activate(item)?;
                            return Ok(true);
                        }
                        v.repeat()?;
                        return Ok(false);
                    }
                    video::FAILED => {
                        if v.optimized
                            && let Some(item) = &self.state.current
                        {
                            let generation = self.generation.wrapping_add(1);
                            let source = item.path.clone();
                            if let Ok(next) =
                                Video::open_on(self.hwnd, generation, &source, v.host.display)
                            {
                                self.generation = generation;
                                self.video[index] = next;
                                self.state.note = "播放原始视频".to_string();
                                return Ok(true);
                            }
                        }
                        self.stop();
                        return Err("解码失败，请检查系统解码器或改用 H.264 MP4。".into());
                    }
                    _ => return Ok(false),
                }
            }
            WM_POWERBROADCAST if wp as u32 == PBT_POWERSETTINGCHANGE && lp != 0 => {
                // The power manager passes a POWERBROADCAST_SETTING with a four-byte state.
                let change = unsafe { &*(lp as *const POWERBROADCAST_SETTING) };
                if change.PowerSetting != DISPLAY_STATE || change.DataLength != 4 {
                    return Ok(false);
                }
                self.screen_off = change.Data[0] == 0;
                self.policy()?;
            }
            WM_WTSSESSION_CHANGE => {
                match wp as u32 {
                    WTS_SESSION_LOCK => self.locked = true,
                    WTS_SESSION_UNLOCK => self.locked = false,
                    _ => return Ok(false),
                }
                self.policy()?;
            }
            WM_TIMER if wp == OCCLUSION_SETTLE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), OCCLUSION_SETTLE);
                }
                let count = self.state.covered_displays;
                let released = self.web_released();
                self.policy()?;
                return Ok(count != self.state.covered_displays || released != self.web_released());
            }
            WM_TIMER if wp == HEALTH => {
                let failed_proxy = self.video.first_mut().is_some_and(Video::proxy_failed);
                if failed_proxy {
                    self.state.note = "系统未能生成所选档位 · 正在播放原片".into();
                }
                if self.web.iter().any(Web::timeout) {
                    self.stop();
                    return Err("网页加载超时。".into());
                }
                let released = self.web_released();
                let nvidia_running = win::nvidia_overlay_running();
                let live = match self.state.current.as_ref().map(|item| item.kind) {
                    Some(Kind::Video) => {
                        !self.video.is_empty()
                            && self.video.iter().all(|video| {
                                video.alive() && video.host.matches_nvidia_overlay(nvidia_running)
                            })
                    }
                    Some(Kind::Scene) => {
                        !self.scene.is_empty()
                            && self.scene.iter().all(|scene| {
                                scene.host.alive()
                                    && scene.host.matches_nvidia_overlay(nvidia_running)
                            })
                    }
                    Some(Kind::Web) => {
                        !self.web.is_empty()
                            && self.web.iter().all(|web| {
                                web.host.alive() && web.host.matches_nvidia_overlay(nvidia_running)
                            })
                    }
                    _ => false,
                };
                if released || live {
                    let previous = self.state.covered_displays;
                    self.policy()?;
                    return Ok(failed_proxy
                        || previous != self.state.covered_displays
                        || released != self.web_released());
                } else {
                    self.recover()?;
                }
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                if self.state.dynamic() {
                    unsafe {
                        SetTimer(Some(self.hwnd), DISPLAY_SETTLE, 400, None);
                    }
                }
                return Ok(false);
            }
            WM_TIMER if wp == DISPLAY_SETTLE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), DISPLAY_SETTLE);
                }
                if self.state.dynamic()
                    && display::active(self.state.primary_only)? != self.displays
                {
                    if self.web_released() {
                        self.displays = display::active(self.state.primary_only)?;
                        self.state.source_size = self.displays[0].size().map(|n| n as u32);
                        self.state.display_count = self.displays.len();
                    } else {
                        self.recover()?;
                    }
                }
            }
            id if id == self.taskbar => {
                self.tray(NIM_ADD);
                if self.state.dynamic() && !self.web_released() {
                    self.recover()?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

thread_local! {static INSTANCE:RefCell<Option<Agent>>=const{RefCell::new(None)};}

unsafe extern "system" fn window_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if matches!(event, EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE)
        && (object != 0
            || child != 0
            || hwnd.is_invalid()
            || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd)
    {
        return;
    }
    INSTANCE.with(|slot| {
        if let Ok(agent) = slot.try_borrow()
            && let Some(agent) = agent.as_ref()
            && agent.state.dynamic()
            && (agent.state.auto || agent.nvidia_overlay_open || win::nvidia_overlay_class(hwnd))
        {
            unsafe {
                SetTimer(Some(agent.hwnd), OCCLUSION_SETTLE, 100, None);
            }
        }
    });
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CLOSE || msg == WM_ENDSESSION && w.0 != 0 {
        unsafe {
            PostQuitMessage(0);
        }
        return LRESULT(0);
    }
    let handled = INSTANCE.with(|cell| {
        let mut borrow = cell.try_borrow_mut().ok()?;
        let a = borrow.as_mut()?;
        if !matches!(
            msg,
            CONTROL
                | TRAY
                | web::STATUS
                | video::MEDIA
                | WM_TIMER
                | WM_POWERBROADCAST
                | WM_WTSSESSION_CHANGE
                | WM_DISPLAYCHANGE
                | WM_SETTINGCHANGE
                | WM_TIMECHANGE
        ) && msg != a.taskbar
        {
            return None;
        }
        let write = match a.event(msg, w.0, l.0) {
            Ok(write) => write,
            Err(e) => {
                if msg == video::MEDIA || msg == web::STATUS {
                    a.stop();
                }
                a.state.error = e.to_string();
                true
            }
        };
        Some(LRESULT(
            (!write || library::save(SESSION, &a.state).is_ok()) as isize,
        ))
    });
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, w, l) })
}

pub fn run(background: bool) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _com = win::Apartment::new()?;
        let guard = CreateMutexW(None, false, w!("Local\\Serein.Wallpaper.Agent.1"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !background && let Some(hwnd) = find() {
                let _ = PostMessageW(Some(hwnd), CONTROL, WPARAM(OPEN), LPARAM(0));
            }
            let _ = CloseHandle(guard);
            return Ok(());
        }
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            lpszClassName: CLASS,
            hInstance: module.into(),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread().into());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        let mut agent = Agent::new(hwnd, Session::load());
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        let power = RegisterPowerSettingNotification(
            HANDLE(hwnd.0),
            &DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
        .ok();
        agent.tray(NIM_ADD);
        agent.state.suspended = false;
        agent.state.error.clear();
        if let Err(e) = agent.recover() {
            agent.state.error = e.to_string();
        }
        library::save(SESSION, &agent.state)?;
        INSTANCE.with(|cell| cell.replace(Some(agent)));
        let hooks = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
        ]
        .map(|(first, last)| {
            SetWinEventHook(
                first,
                last,
                None,
                Some(window_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        });
        if !background {
            panel();
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for hook in hooks.into_iter().filter(|hook| !hook.is_invalid()) {
            let _ = UnhookWinEvent(hook);
        }
        if let Some(mut a) = INSTANCE.with(|cell| cell.take()) {
            a.tray(NIM_DELETE);
            a.stop();
        }
        if let Some(h) = power {
            let _ = UnregisterPowerSettingNotification(h);
        }
        let _ = WTSUnRegisterSessionNotification(hwnd);
        let _ = DestroyWindow(hwnd);
        let _ = CloseHandle(guard);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn resolution_uses_source_aspect_and_never_upscales() {
    assert_eq!(resolution_size([3840, 2160], 1920), [1920, 1080]);
    assert_eq!(resolution_size([1080, 1920], 1280), [720, 1280]);
    assert_eq!(resolution_size([2560, 1080], 1920), [1920, 810]);
    assert_eq!(resolution_size([1920, 1080], 2560), [1920, 1080]);
    let old: Session = serde_json::from_str(r#"{"quality":2,"fit":true}"#).unwrap();
    assert_eq!(old.resolution, 0);
    assert_eq!(old.profile().1, 45);
}
