use super::{Agent, Session, WEB_RELEASE_SECONDS};
use crate::{Result, library, scene::Scene, web, win};
use std::{env, fs, time::Instant};
use windows::{
    Win32::UI::{HiDpi::*, WindowsAndMessaging::*},
    core::w,
};

// Used only by tools/measure.ps1. Never calls Host::show or writes the user session.
#[test]
#[ignore = "Run with build.ps1 -Task Measure"]
fn sample_renderers() -> Result<()> {
    let Ok(which) = env::var("SEREIN_SAMPLE") else {
        return Ok(());
    };
    let marker = env::temp_dir().join(format!("serein-{}.state", std::process::id()));
    let item = library::project(&library::assets().join(&which)).ok_or("Missing demo")?;
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _com = win::Apartment::new()?;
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
        let mut scene = None;
        let mut agent = Agent::new(
            sink,
            Session {
                auto: false,
                ..Default::default()
            },
        );
        if which == "tide" {
            let renderer = Scene::open(&item, 1440)?;
            assert!(renderer.ticking());
            scene = Some(renderer);
            assert_ne!(SetTimer(Some(sink), 1, 50, None), 0);
        } else {
            agent.activate(item)?;
        }
        assert_ne!(SetTimer(Some(sink), 3, 500, None), 0);
        let mut msg = MSG::default();
        let mut stage = 0;
        let mut start = Instant::now();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.hwnd == sink && msg.message == web::STATUS && msg.lParam.0 == 0 {
                return Err("WebView2 failed".into());
            }
            if msg.hwnd == sink
                && msg.message == WM_TIMER
                && msg.wParam.0 == 1
                && agent.state.dynamic()
            {
                agent.policy()?;
            } else if msg.hwnd == sink && msg.message == WM_TIMER {
                if msg.wParam.0 == 1 {
                    scene.as_mut().unwrap().tick()?;
                } else if agent.web.iter().any(|w| !w.ready()) {
                    if start.elapsed().as_secs() > 20 {
                        return Err("Timeout".into());
                    }
                } else if start.elapsed().as_secs() >= [3, 9, 2, 9, 5, 9, 1][stage] {
                    match stage {
                        0 => fs::write(&marker, "play")?,
                        1 => {
                            fs::write(&marker, "switch")?;
                            if let Some(s) = &mut scene {
                                KillTimer(Some(sink), 1)?;
                                s.pause(true);
                                assert!(!s.ticking());
                            }
                            agent.screen_off = true;
                            agent.policy()?;
                        }
                        2 => fs::write(&marker, "suspended")?,
                        3 if which == "orbit" => {
                            fs::write(&marker, "switch")?;
                            // Advance just the policy clock. The WebView and process teardown are real.
                            agent.web_memory_policy(
                                true,
                                Instant::now()
                                    + std::time::Duration::from_secs(WEB_RELEASE_SECONDS),
                            )?;
                            assert!(agent.web_released());
                        }
                        4 => fs::write(&marker, "released")?,
                        5 => {
                            agent.screen_off = false;
                            agent.policy()?;
                            assert!(!agent.web.is_empty() && !agent.state.suspended);
                        }
                        _ => break,
                    }
                    start = Instant::now();
                    stage += 1;
                }
            } else {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        assert_eq!(stage, if which == "orbit" { 6 } else { 3 });
        agent.stop();
        drop((scene, agent));
        DestroyWindow(sink)?;
        fs::remove_file(marker)?;
    }
    Ok(())
}
