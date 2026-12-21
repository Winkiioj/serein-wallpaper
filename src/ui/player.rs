//! Native media surfaces for the preview window. Desktop playback stays in the agent.
use crate::{
    Result,
    library::{Item, Kind},
    scene::Scene,
    video::{self, Host, Video},
    web::{self, Web},
};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicUsize, Ordering},
};
use windows::{
    Win32::{Foundation::*, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*},
    core::w,
};

const CLASS: windows::core::PCWSTR = w!("Serein.Preview.Control");
static NEXT: AtomicUsize = AtomicUsize::new(1);
thread_local! {
    static LIVE:RefCell<Option<Playback>>=const{RefCell::new(None)};
}
enum Renderer {
    Video(Video),
    Scene(Scene),
    Web(Web),
}
struct Playback {
    sink: HWND,
    parent: HWND,
    token: usize,
    renderer: Renderer,
    waker: cpui::Waker,
    failed: bool,
    interval: u32,
}
impl Playback {
    fn update_timer(&mut self, hidden: bool) {
        let interval = match &self.renderer {
            Renderer::Scene(_) if hidden => 250,
            Renderer::Scene(scene) => scene.frame_interval(41).map_or(0, |ms| ms.min(250)),
            _ => 250,
        };
        if self.interval != interval {
            self.interval = interval;
            unsafe {
                if interval == 0 {
                    let _ = KillTimer(Some(self.sink), 1);
                } else {
                    SetTimer(Some(self.sink), 1, interval, None);
                }
            }
        }
    }

    fn event(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Result<()> {
        let hidden =
            unsafe { IsIconic(self.parent).as_bool() || !IsWindowVisible(self.parent).as_bool() };
        match (&mut self.renderer, msg) {
            (Renderer::Video(video), video::MEDIA) if wp.0 == self.token => match lp.0 {
                video::READY => {
                    video.start()?;
                    video.pause(hidden)?;
                }
                video::PLAYING => {
                    video.show()?;
                    self.waker.wake();
                }
                video::REPEAT => video.repeat()?,
                video::FAILED => return Err("视频解码失败".into()),
                _ => {}
            },
            (Renderer::Web(web), web::STATUS) if wp.0 == self.token => {
                if lp.0 == 0 {
                    return Err("网页加载失败".into());
                }
                web.host.show()?;
                self.waker.wake();
            }
            (Renderer::Scene(scene), WM_TIMER) => {
                scene.pause(hidden);
                scene.tick()?;
            }
            (Renderer::Scene(scene), WM_TIMECHANGE) => scene.invalidate_clock(),
            (Renderer::Video(video), WM_TIMER) => video.pause(hidden)?,
            (Renderer::Web(web), WM_TIMER) => {
                if web.timeout() {
                    return Err("网页加载超时".into());
                }
                web.pause(hidden, hidden)?;
            }
            _ => {}
        }
        self.update_timer(hidden);
        Ok(())
    }

    fn stop_presentation(&mut self) {
        let host = match &mut self.renderer {
            Renderer::Scene(scene) => {
                scene.pause(true);
                &scene.host
            }
            Renderer::Video(video) => {
                let _ = video.pause(true);
                &video.host
            }
            Renderer::Web(web) => {
                let _ = web.pause(true, true);
                &web.host
            }
        };
        unsafe {
            let _ = ShowWindow(host.hwnd, SW_HIDE);
        }
    }
}
unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(msg, WM_TIMER | WM_TIMECHANGE | video::MEDIA | web::STATUS) {
        LIVE.with(|entry| {
            if let Ok(mut entry) = entry.try_borrow_mut()
                && let Some(player) = entry.as_mut().filter(|p| p.sink == hwnd && !p.failed)
                && player.event(msg, wp, lp).is_err()
            {
                player.failed = true;
                player.stop_presentation();
                unsafe {
                    let _ = KillTimer(Some(hwnd), 1);
                }
                player.waker.wake();
            }
        });
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
pub(super) struct Player {
    sink: HWND,
}
impl Player {
    pub fn open(parent: HWND, rect: RECT, item: &Item, waker: cpui::Waker) -> Result<Self> {
        let sink = unsafe {
            let module = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                hInstance: module.into(),
                lpfnWndProc: Some(on_message),
                lpszClassName: CLASS,
                ..Default::default()
            };
            let _ = RegisterClassW(&class);
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module.into()),
                None,
            )?
        };
        let guard = Self { sink };
        let host = Host::create_preview(parent, rect)?;
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        let renderer = match item.kind {
            Kind::Video => Renderer::Video(Video::open_in(sink, token, &item.path, host, true)?),
            Kind::Scene => {
                let scene = Scene::open_in(item, 16384, true, host)?;
                scene.show()?;
                Renderer::Scene(scene)
            }
            Kind::Web => Renderer::Web(Web::open_in(item, sink, token, 24, 0, host)?),
            Kind::Image => return Err("图片无需动态播放器".into()),
        };
        LIVE.with(|entry| {
            let mut playback = Playback {
                sink,
                parent,
                token,
                renderer,
                waker,
                failed: false,
                interval: 0,
            };
            playback.update_timer(false);
            *entry.borrow_mut() = Some(playback);
        });
        Ok(guard)
    }
    pub fn failed(&self) -> bool {
        LIVE.with(|entry| {
            entry
                .borrow()
                .as_ref()
                .is_some_and(|player| player.sink == self.sink && player.failed)
        })
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.sink), 1);
        }
        let playback = LIVE.with(|entry| {
            let mut slot = entry.borrow_mut();
            if slot.as_ref().is_some_and(|player| player.sink == self.sink) {
                slot.take()
            } else {
                None
            }
        });
        drop(playback);
        unsafe {
            let _ = DestroyWindow(self.sink);
        }
    }
}
