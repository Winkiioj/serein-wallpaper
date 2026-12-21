#![windows_subsystem = "windows"]
mod display;
mod library;
mod mark;
mod project;
mod scene;
mod service;
mod ui;
mod video;
mod web;
mod win;
mod workshop;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--video-cache") {
        if let Err(e) = video::proxy::run() {
            eprintln!("video cache: {e}");
            std::process::exit(1)
        }
        return;
    }
    let result = match std::env::args().nth(1).as_deref() {
        Some("--panel") => ui::run(),
        Some("--background") => service::run(true),
        Some("--quit") => service::send(service::EXIT, None).map(|_| ()),
        _ => service::run(false),
    };
    if let Err(e) = result {
        use windows::{
            Win32::UI::WindowsAndMessaging::*,
            core::{HSTRING, w},
        };
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(e.to_string()),
                w!("霁光 · Serein"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}
