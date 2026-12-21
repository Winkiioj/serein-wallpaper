use crate::{
    Result,
    library::{self, Item, Kind},
    project::{self, ASSET_LIMIT, Project},
    video::Host,
};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::{
    cell::{Cell, RefCell},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    time::Instant,
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        System::Com::STGM_SHARE_DENY_NONE,
        UI::{
            Shell::{SHCreateMemStream, SHCreateStreamOnFileEx},
            WindowsAndMessaging::{PostMessageW, WM_APP},
        },
    },
    core::{BOOL, HSTRING, Interface, PWSTR, w},
};

pub const STATUS: u32 = WM_APP + 34;
type WinResult<T> = windows::core::Result<T>;
const POLICY: &str = "Content-Security-Policy: default-src 'self' data: blob:; connect-src 'self' data: blob:; script-src 'self' 'unsafe-inline' 'unsafe-eval' blob:; style-src 'self' 'unsafe-inline'; frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'self'; worker-src blob:; frame-ancestors 'none'\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n";
fn mime(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "htm" | "html" => "text/html; charset=utf-8",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "txt" | "glsl" | "frag" | "vert" => "text/plain",
        _ => "application/octet-stream",
    }
}
fn decode_path(uri: &str, origin: &str) -> Option<String> {
    let rel = uri.strip_prefix(origin)?.split(['?', '#']).next()?;
    let path = percent_decode_str(rel).decode_utf8().ok()?;
    project::key(&path).ok()
}
// Limit a media request to 2 MiB, including open-ended requests from Chromium.
// A video in a large package must not be copied into memory to seek.
const CHUNK: u64 = 2 << 20;
fn byte_range(range: &str, length: u64) -> Option<(u64, u64)> {
    let (start, end) = range.trim().strip_prefix("bytes=")?.split_once('-')?;
    let start = if start.is_empty() {
        length.saturating_sub(end.parse::<u64>().ok()?)
    } else {
        start.parse().ok()?
    };
    if start >= length {
        return None;
    }
    let end = if range.trim().starts_with("bytes=-") || end.is_empty() {
        length
    } else {
        end.parse::<u64>().ok()?.saturating_add(1).min(length)
    };
    if end <= start {
        return None;
    }
    Some((start, (end - start).min(CHUNK)))
}
fn response(
    env: &ICoreWebView2Environment,
    project: &Project,
    origin: &str,
    uri: &str,
    range: &str,
) -> WinResult<ICoreWebView2WebResourceResponse> {
    unsafe {
        let Some(name) = decode_path(uri, origin) else {
            return env.CreateWebResourceResponse(
                None,
                403,
                w!("Forbidden"),
                w!("Cache-Control: no-store"),
            );
        };
        let audio = std::path::Path::new(&name)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "wav"
                        | "mp3"
                        | "m4a"
                        | "flac"
                        | "aac"
                        | "opus"
                        | "ogg"
                        | "wma"
                        | "aif"
                        | "aiff"
                )
            });
        if audio {
            return env.CreateWebResourceResponse(
                None,
                204,
                w!("Silent playback"),
                w!("Cache-Control: no-store"),
            );
        }
        let Ok(resource) = project.resource(&name) else {
            return env.CreateWebResourceResponse(
                None,
                404,
                w!("Not Found"),
                w!("Cache-Control: no-store"),
            );
        };
        let length = resource.length;
        let (start, count, code, reason, extra) = if range.is_empty() {
            (0, length, 200, w!("OK"), String::new())
        } else if let Some((offset, count)) = byte_range(range, length) {
            (
                offset,
                count,
                206,
                w!("Partial Content"),
                format!(
                    "Content-Range: bytes {offset}-{}/{length}\r\n",
                    offset + count - 1
                ),
            )
        } else {
            return env.CreateWebResourceResponse(
                None,
                416,
                w!("Range Not Satisfiable"),
                &HSTRING::from(format!("Content-Range: bytes */{length}\r\n")),
            );
        };
        let headers = HSTRING::from(format!(
            "Content-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {count}\r\n{extra}{POLICY}",
            mime(&name)
        ));
        let stream = if code == 200
            && length > 512 * 1024
            && let Some(path) = resource.path()
        {
            SHCreateStreamOnFileEx(
                &HSTRING::from(path.as_os_str()),
                STGM_SHARE_DENY_NONE.0,
                0,
                false,
                None,
            )
            .ok()
        } else {
            resource
                .read(start, count, ASSET_LIMIT)
                .ok()
                .and_then(|data| SHCreateMemStream(Some(&data)))
        };
        if stream.is_none() && count > 0 {
            return env.CreateWebResourceResponse(
                None,
                413,
                w!("Resource unavailable"),
                w!("Cache-Control: no-store"),
            );
        }
        env.CreateWebResourceResponse(stream.as_ref(), code, reason, &headers)
    }
}
#[derive(Clone, Copy)]
struct Signal {
    sink: HWND,
    generation: usize,
}
impl Signal {
    fn send(self, ok: bool) {
        unsafe {
            let _ = PostMessageW(
                Some(self.sink),
                STATUS,
                WPARAM(self.generation),
                LPARAM(ok as isize),
            );
        }
    }
}
struct State {
    controller: RefCell<Option<ICoreWebView2Controller>>,
    signal: Signal,
    rect: RECT,
    host: HWND,
    ready: Cell<bool>,
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some(controller) = self.controller.get_mut().take() {
            unsafe {
                let _ = controller.Close();
            }
        }
    }
}
pub struct Web {
    inner: Rc<State>,
    pub host: Host,
    pub generation: usize,
    start: Instant,
    paused: bool,
    hidden: bool,
}

impl Web {
    #[cfg(test)]
    pub fn open(item: &Item, sink: HWND, generation: usize, fps: u32, limit: u32) -> Result<Self> {
        Self::open_on(
            item,
            sink,
            generation,
            fps,
            limit,
            crate::display::primary()?,
        )
    }
    pub fn open_on(
        item: &Item,
        sink: HWND,
        generation: usize,
        fps: u32,
        limit: u32,
        display: crate::display::Display,
    ) -> Result<Self> {
        Self::open_in(
            item,
            sink,
            generation,
            fps,
            limit,
            Host::create_on(display)?,
        )
    }
    pub fn open_in(
        item: &Item,
        sink: HWND,
        generation: usize,
        fps: u32,
        limit: u32,
        host: Host,
    ) -> Result<Self> {
        let project = Project::open(&item.path, Kind::Web)?;
        let rect = RECT {
            right: host.width,
            bottom: host.height,
            ..Default::default()
        };
        let signal = Signal { sink, generation };
        let inner = Rc::new(State {
            controller: RefCell::new(None),
            signal,
            rect,
            host: host.hwnd,
            ready: Cell::new(false),
        });
        let weak = Rc::downgrade(&inner);
        let mut hash = DefaultHasher::new();
        item.path.canonicalize()?.hash(&mut hash);
        let origin = format!("https://p{:016x}.serein.invalid/", hash.finish());
        let profile = library::home().join("data").join("webview");
        std::fs::create_dir_all(&profile)?;
        let options = CoreWebView2EnvironmentOptions::default();
        unsafe {
            options.set_additional_browser_arguments("--disable-background-networking --disable-sync --disable-extensions --no-first-run --autoplay-policy=no-user-gesture-required --disk-cache-size=8388608".to_owned());
            let options: ICoreWebView2EnvironmentOptions = options.into();
            let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                move |status, env| {
                    let Some(state) = weak.upgrade() else {
                        return Ok(());
                    };
                    let Some(env) = env.filter(|_| status.is_ok()) else {
                        signal.send(false);
                        return Ok(());
                    };
                    let hwnd = state.host;
                    let env2 = env.clone();
                    let callback = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                        move |status, controller| {
                            let Some(state) = weak.upgrade() else {
                                if let Some(c) = controller {
                                    let _ = c.Close();
                                }
                                return Ok(());
                            };
                            let Some(c) = controller.filter(|_| status.is_ok()) else {
                                signal.send(false);
                                return Ok(());
                            };
                            *state.controller.borrow_mut() = Some(c.clone());
                            if configure(&state, &c, env2, project, origin, fps, limit).is_err() {
                                signal.send(false);
                            }
                            Ok(())
                        },
                    ));
                    if env.CreateCoreWebView2Controller(hwnd, &callback).is_err() {
                        signal.send(false);
                    }
                    Ok(())
                },
            ));
            CreateCoreWebView2EnvironmentWithOptions(
                None,
                &HSTRING::from(profile.as_os_str()),
                &options,
                &handler,
            )
            .map_err(|_| "无法启动 WebView2，请检查系统 WebView2 运行时。")?;
        }
        Ok(Self {
            inner,
            host,
            generation,
            start: Instant::now(),
            paused: false,
            hidden: false,
        })
    }
    pub fn timeout(&self) -> bool {
        !self.inner.ready.get() && self.start.elapsed().as_secs() > 25
    }
    pub fn ready(&self) -> bool {
        self.inner.ready.get()
    }
    pub fn pause(&mut self, paused: bool, hide: bool) -> Result<()> {
        if !self.ready() || (paused == self.paused && hide == self.hidden) {
            return Ok(());
        }
        let controller = self.inner.controller.borrow();
        let c = controller.as_ref().ok_or("Web 控制器未就绪")?;
        unsafe {
            let view = c.CoreWebView2()?;
            let suspend = view.cast::<ICoreWebView2_3>()?;
            if self.hidden && !hide {
                suspend.Resume()?;
                c.SetIsVisible(true)?;
            }
            if paused != self.paused {
                let script = if paused {
                    w!("window.__sereinPause?.(true)")
                } else {
                    w!("window.__sereinPause?.(false)")
                };
                view.ExecuteScript(script, None)?;
            }
            if hide && !self.hidden {
                c.SetIsVisible(false)?;
                let _ = suspend
                    .TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))));
            }
        }
        self.paused = paused;
        self.hidden = hide;
        Ok(())
    }
}

// No file: URLs, host objects or native message channel. A distinct origin per
// project prevents unrelated wallpapers from sharing DOM storage.
fn configure(
    state: &Rc<State>,
    controller: &ICoreWebView2Controller,
    env: ICoreWebView2Environment,
    project: Project,
    origin: String,
    fps: u32,
    limit: u32,
) -> WinResult<()> {
    let signal = state.signal;
    let href = format!(
        "{origin}{}",
        project
            .entry
            .split('/')
            .map(|s| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string())
            .collect::<Vec<_>>()
            .join("/")
    );
    let config = serde_json::json!({"fps":fps,"limit":limit,"properties":project.properties});
    let script = include_str!("bridge.js").replace("__SEREIN_CONFIG__", &config.to_string());
    unsafe {
        controller.SetBounds(state.rect)?;
        controller.SetIsVisible(true)?;
        if let Ok(c) = controller.cast::<ICoreWebView2Controller4>() {
            c.SetAllowExternalDrop(false)?;
        }
        let view = controller.CoreWebView2()?;
        view.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
        let settings = view.Settings()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        if let Ok(s) = settings.cast::<ICoreWebView2Settings4>() {
            s.SetIsGeneralAutofillEnabled(false)?;
            s.SetIsPasswordAutosaveEnabled(false)?;
        }
        view.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
        if let Ok(v) = view.cast::<ICoreWebView2_19>() {
            let _ = v.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
        }
        let mut token = 0;
        let nav_origin = origin.clone();
        view.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(a) = args {
                    let mut uri = PWSTR::null();
                    a.Uri(&mut uri)?;
                    if decode_path(&take_pwstr(uri), &nav_origin).is_none() {
                        a.SetCancel(true)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    a.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    a.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    a.SetCancel(true)?;
                    a.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        if let Ok(v) = view.cast::<ICoreWebView2_18>() {
            v.add_LaunchingExternalUriScheme(
                &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, a| {
                    if let Some(a) = a {
                        a.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        if let Ok(v) = view.cast::<ICoreWebView2_22>() {
            v.AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        } else {
            view.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        }
        view.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut uri = PWSTR::null();
                    let request = args.Request()?;
                    request.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);
                    if !uri.starts_with("data:") && !uri.starts_with("blob:") {
                        let mut raw = PWSTR::null();
                        let range = if request.Headers()?.GetHeader(w!("Range"), &mut raw).is_ok()
                            && !raw.is_null()
                        {
                            take_pwstr(raw)
                        } else {
                            String::new()
                        };
                        args.SetResponse(&response(&env, &project, &origin, &uri, &range)?)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        let weak = Rc::downgrade(state);
        view.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                if let Some(state) = weak.upgrade()
                    && let Some(args) = args
                {
                    let mut ok = BOOL::default();
                    args.IsSuccess(&mut ok)?;
                    if !state.ready.get() {
                        let mut status = 200;
                        if let Ok(a) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
                            a.HttpStatusCode(&mut status)?;
                        }
                        let success = ok.as_bool() && (200..300).contains(&status);
                        state.ready.set(success);
                        signal.send(success);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                signal.send(false);
                Ok(())
            })),
            &mut token,
        )?;
        let v = view.clone();
        view.AddScriptToExecuteOnDocumentCreated(
            &HSTRING::from(script),
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                move |status, _| {
                    if status.is_err() || v.Navigate(&HSTRING::from(href)).is_err() {
                        signal.send(false);
                    }
                    Ok(())
                },
            )),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_ranges() {
        assert_eq!(byte_range("bytes=0-", 1 << 30), Some((0, CHUNK)));
        assert_eq!(byte_range("bytes=4-8", 10), Some((4, 5)));
        assert_eq!(byte_range("bytes=-2", 10), Some((8, 2)));
        assert_eq!(byte_range("bytes=9-999", 10), Some((9, 1)));
        for s in [
            "bytes=-0",
            "bytes=10-",
            "bytes=3-2",
            "bytes=0-2,7-8",
            "bytes=-",
            "bogus",
        ] {
            assert_eq!(byte_range(s, 10), None);
        }
    }
    #[test]
    fn url_scope() {
        let root = "https://demo.serein.invalid/";
        for bad in [
            "file:///x",
            "https://demo.serein.invalid.evil/a",
            "https://demo.serein.invalid/%2e%2e%2fsecret",
            "https://demo.serein.invalid/C%3A/a",
        ] {
            assert!(decode_path(bad, root).is_none());
        }
        assert_eq!(
            decode_path("https://demo.serein.invalid/a%20b.js?v=2", root).as_deref(),
            Some("a b.js")
        );
    }
}

#[cfg(test)]
mod playback {
    use super::*;
    use crate::{project::tests::package, win};
    use std::{cell::Cell, fs, time::Duration};
    use windows::Win32::UI::WindowsAndMessaging::*;
    fn pump(until: impl Fn() -> bool, timeout: u64) -> Result<()> {
        let then = Instant::now();
        unsafe {
            let mut msg = MSG::default();
            while !until() {
                if then.elapsed().as_millis() > timeout as u128 {
                    return Err("WebView2 test timed out".into());
                }
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == STATUS && msg.lParam.0 == 0 {
                        return Err("WebView2 setup failed".into());
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(6));
            }
        }
        Ok(())
    }
    fn evaluate(web: &Web, script: &str) -> Result<String> {
        let c = web.inner.controller.borrow();
        let out = Rc::new(Cell::new(None));
        let result = out.clone();
        unsafe {
            c.as_ref().unwrap().CoreWebView2()?.ExecuteScript(
                &HSTRING::from(script),
                &ExecuteScriptCompletedHandler::create(Box::new(move |status, s| {
                    status?;
                    result.set(Some(s));
                    Ok(())
                })),
            )?;
        }
        let mut answer = None;
        let mut msg = MSG::default();
        let time = Instant::now();
        while time.elapsed().as_secs() < 4 {
            if let Some(value) = out.take() {
                answer = Some(value);
                break;
            }
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(answer.ok_or("script timeout")?)
    }
    #[test]
    #[ignore = "Requires a reviewed local Live2D project"]
    fn owned_web_frames() -> Result<()> {
        if std::env::var("SEREIN_WEB_AUDIT").as_deref() != Ok("3858898389") {
            return Ok(());
        }
        let _com = win::Apartment::new()?;
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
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
            let item = library::project(&library::home().join("data/workshop/library/3858898389"))
                .ok_or("No local project")?;
            let mut web = Web::open(&item, sink, 1, 20, 1440)?;
            pump(|| web.ready(), 16000)?;
            let t = Instant::now();
            pump(|| t.elapsed().as_millis() > 2500, 4000)?;
            let state = evaluate(
                &web,
                "[innerWidth,innerHeight,devicePixelRatio,document.getElementById('glCanvas').width,document.getElementById('fxCanvas').height]",
            )?;
            eprintln!("WebGL canvas {state}");
            let stats = serde_json::from_str::<serde_json::Value>(&state)?;
            assert!((320..=1441).contains(&stats[3].as_u64().unwrap()));
            let probe = r#"(()=>{const canvas=document.getElementById('glCanvas'),fx=document.getElementById('fxCanvas');
                const gl=canvas.getContext('webgl2'); if(!gl || gl.isContextLost() || !gl.getParameter(gl.CURRENT_PROGRAM))return null;
                const c=document.createElement('canvas');c.width=160;c.height=90;
                const g=c.getContext('2d');g.drawImage(fx,0,0,160,90);
                return g.getImageData(0,0,160,90).data.reduce((x,y)=>x+y,0)})()"#;
            let first = evaluate(&web, probe)?;
            let t = Instant::now();
            pump(|| t.elapsed().as_millis() > 820, 2000)?;
            let next = evaluate(&web, probe)?;
            eprintln!("Animated overlay checksums {first} -> {next}");
            assert!(first != "null" && first != "0" && first != next);
            web.pause(true, false)?;
            let t = Instant::now();
            pump(|| t.elapsed().as_millis() > 250, 1200)?;
            assert_eq!(next, evaluate(&web, probe)?);
            web.pause(false, false)?;
            drop(web);
            DestroyWindow(sink)?;
        }
        Ok(())
    }
    #[test]
    #[ignore = "Requires system WebView2 and Explorer"]
    fn local_page_callbacks() -> Result<()> {
        let _com = win::Apartment::new()?;
        let dir = std::env::temp_dir().join("serein-packed-web");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("project.json"),br#"{"type":"web","file":"web/index.html","general":{"properties":{"demo":{"value":42}}}}"#)?;
        fs::write(dir.join("scene.pkg"),package(&[("web/index.html",br#"<!DOCTYPE html><script src="./page.js?v=1"></script>"#),("web/page.js",br#"
        window.framesPlayed=0;
        fetch("./range.dat",{headers:{Range:"bytes=2-5"}}).then(async r=>window.rangeResult=[r.status,await r.text()]);
        fetch("./loose.dat").then(async r=>window.looseResult=(await r.arrayBuffer()).byteLength);
        fetch("./theme.wav").then(async r=>window.audioResult=[r.status,(await r.arrayBuffer()).byteLength]);
        window.wallpaperPropertyListener={applyGeneralProperties(p){window.fps=p.fps},applyUserProperties(p){window.demo=p.demo.value},setPaused(v){window.frozen=v}};
        function animate(){window.framesPlayed++;requestAnimationFrame(animate)}
        requestAnimationFrame(animate);
        "#),("web/range.dat",b"0123456789")]))?;
        fs::create_dir_all(dir.join("web"))?;
        fs::write(dir.join("web/loose.dat"), vec![11u8; 600_000])?;
        fs::write(dir.join("web/theme.wav"), b"audio must not reach the page")?;
        let item = library::project(&dir).ok_or("index")?;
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
            let mut web = Web::open(&item, sink, 1, 20, 0)?;
            pump(|| web.ready(), 16000)?;
            let t = Instant::now();
            pump(|| t.elapsed().as_millis() > 1300, 2000)?;
            let snapshot = evaluate(
                &web,
                "[window.demo, window.fps, window.frozen, window.framesPlayed]",
            )?;
            eprintln!("Web page {snapshot}");
            assert!(snapshot.starts_with("[42,20,false,"), "{snapshot}");
            assert_eq!(evaluate(&web, "window.rangeResult")?, r#"[206,"2345"]"#);
            assert_eq!(evaluate(&web, "window.looseResult")?, "600000");
            assert_eq!(evaluate(&web, "window.audioResult")?, "[204,0]");
            let mut muted = windows::core::BOOL::default();
            web.inner
                .controller
                .borrow()
                .as_ref()
                .unwrap()
                .CoreWebView2()?
                .cast::<ICoreWebView2_8>()?
                .IsMuted(&mut muted)?;
            assert!(muted.as_bool());
            let n: usize = serde_json::from_str::<serde_json::Value>(&snapshot)?[3]
                .as_u64()
                .unwrap() as usize;
            assert!((2..=33).contains(&n), "unexpected frame count {n}");
            web.pause(true, false)?;
            assert_eq!(evaluate(&web, "window.frozen")?, "true");
            let frozen = evaluate(&web, "window.framesPlayed")?;
            let t = Instant::now();
            pump(|| t.elapsed().as_millis() > 200, 1000)?;
            assert_eq!(frozen, evaluate(&web, "window.framesPlayed")?);
            web.pause(true, true)?;
            let t = Instant::now();
            pump(|| t.elapsed().as_millis() > 400, 1000)?;
            let mut suspended = BOOL::default();
            web.inner
                .controller
                .borrow()
                .as_ref()
                .unwrap()
                .CoreWebView2()?
                .cast::<ICoreWebView2_3>()?
                .IsSuspended(&mut suspended)?;
            assert!(suspended.as_bool());
            web.pause(false, false)?;
            assert_eq!(evaluate(&web, "window.frozen")?, "false");
            drop(web);
            DestroyWindow(sink)?;
        }
        Ok(())
    }
}
