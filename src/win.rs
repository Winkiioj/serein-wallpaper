use crate::Result;
use std::{
    env,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, Registry::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, w},
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const APP: PCWSTR = w!("SereinWallpaper");
const NVIDIA_WIDGET: PCWSTR = w!("CEF-OSC-WIDGET");

pub fn reg_string(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 4096];
    let mut len = std::mem::size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
        .ok()
        .ok()?;
    }
    Some(String::from_utf16_lossy(
        &buf[..(len as usize / 2).saturating_sub(1)],
    ))
}

fn autorun_value() -> Result<String> {
    Ok(format!(
        "\"{}\" --background",
        env::current_exe()?.display()
    ))
}
pub fn autorun() -> bool {
    reg_string(RUN, APP).is_some_and(|v| Some(v) == autorun_value().ok())
}
pub fn set_autorun(on: bool) -> Result<()> {
    unsafe {
        if on {
            let value = HSTRING::from(autorun_value()?);
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                APP,
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                ((value.len() + 1) * 2) as u32,
            )
            .ok()?;
        } else if autorun() {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, APP).ok()?;
        }
    }
    Ok(())
}

pub struct Apartment;
impl Apartment {
    pub fn new() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub fn set_image(path: &Path) -> Result<()> {
    unsafe {
        let shell: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        shell.SetWallpaper(PCWSTR::null(), &HSTRING::from(path.as_os_str()))?;
    }
    Ok(())
}

pub fn current_image() -> Option<PathBuf> {
    reg_string(w!("Control Panel\\Desktop"), w!("WallPaper")).map(PathBuf::from)
}

pub fn recycle_folder(path: &Path) -> Result<()> {
    let _com = Apartment::new()?;
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        let shell_path = HSTRING::from(path.to_string_lossy().replace('/', "\\"));
        let item: IShellItem = SHCreateItemFromParsingName(&shell_path, None)
            .map_err(|error| format!("无法打开下载目录 · {error}"))?;
        operation.SetOperationFlags(
            FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOFX_EARLYFAILURE,
        )?;
        operation.DeleteItem(&item, None)?;
        operation.PerformOperations()?;
        if operation.GetAnyOperationsAborted()?.as_bool() || path.exists() {
            return Err("未能将下载移到回收站。".into());
        }
    }
    Ok(())
}

pub fn thumbnail(path: &Path, size: i32) -> Option<cpui::Bitmap> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(
            &HSTRING::from(path.to_string_lossy().replace('/', "\\")),
            None,
        )
        .ok()?;
        let bitmap = factory
            .GetImage(
                SIZE { cx: size, cy: size },
                SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut bm).cast()),
        );
        let (width, height) = (bm.bmWidth, bm.bmHeight);
        let result = if (1..=4096).contains(&width) && (1..=4096).contains(&height) {
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = GetDC(None);
            let mut bytes = vec![0u8; (width * height * 4) as usize];
            let lines = GetDIBits(
                dc,
                bitmap,
                0,
                height as u32,
                Some(bytes.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, dc);
            if lines == height {
                Some(crop(&bytes, width as usize, height as usize, size as usize))
            } else {
                None
            }
        } else {
            None
        };
        let _ = DeleteObject(bitmap.into());
        result.flatten()
    }
}

// Normalize native BGRA thumbnails to a bounded, centered 16:9 RGBA preview.
fn crop(data: &[u8], w: usize, h: usize, limit: usize) -> Option<cpui::Bitmap> {
    let sw = w.min(h * 16 / 9).max(1);
    let sh = h.min(w * 9 / 16).max(1);
    let dw = sw.min(limit);
    let dh = (dw * 9 / 16).max(1);
    let mut out = Vec::with_capacity(dw * dh * 4);
    for y in 0..dh {
        for x in 0..dw {
            let i = (((h - sh) / 2 + y * sh / dh) * w + (w - sw) / 2 + x * sw / dw) * 4;
            out.extend_from_slice(&[data[i + 2], data[i + 1], data[i], 255]);
        }
    }
    cpui::Bitmap::from_rgba(dw as u32, dh as u32, out)
}

#[derive(Clone, Copy, Default)]
pub struct DesktopOcclusion {
    pub covered: bool,
    pub nvidia_overlay: bool,
}

fn class_name(hwnd: HWND, buffer: &mut [u16]) -> &[u16] {
    let len = unsafe { GetClassNameW(hwnd, buffer) } as usize;
    &buffer[..len]
}

pub fn nvidia_overlay_class(hwnd: HWND) -> bool {
    unsafe { class_name(hwnd, &mut [0; 32]) == NVIDIA_WIDGET.as_wide() }
}

pub fn nvidia_overlay_running() -> bool {
    let mut after = None;
    // NVIDIA keeps a widget window around even when the overlay is closed.
    while let Ok(hwnd) = unsafe { FindWindowExW(None, after, NVIDIA_WIDGET, None) } {
        if nvidia_overlay_process(hwnd) {
            return true;
        }
        after = Some(hwnd);
    }
    false
}

fn nvidia_overlay_process(hwnd: HWND) -> bool {
    use windows::{
        Win32::System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        core::PWSTR,
    };

    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buffer = [0u16; 512];
        let mut len = buffer.len() as u32;
        let got = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        if got.is_err() {
            return false;
        }
        let path = String::from_utf16_lossy(&buffer[..len as usize]);
        let path = Path::new(&path);
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.eq_ignore_ascii_case("NVIDIA Overlay.exe")
                    || name.eq_ignore_ascii_case("NVIDIA Share.exe")
            })
            && path
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case("NVIDIA Corporation"))
    }
}

/// An active NVIDIA widget can leave a thin strip of the desktop uncovered and
/// still hold input across the screen. Track it independently of opaque windows.
pub fn desktop_occlusion(
    displays: &[crate::display::Display],
    check_coverage: bool,
) -> Vec<DesktopOcclusion> {
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };

    struct Windows {
        check_coverage: bool,
        foreground: HWND,
        opaque: Vec<RECT>,
        overlays: Vec<RECT>,
    }

    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return true.into();
            }
            let windows = &mut *(data.0 as *mut Windows);
            let style = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
            let mut buffer = [0u16; 64];
            let class = class_name(hwnd, &mut buffer);
            let overlay = class == NVIDIA_WIDGET.as_wide()
                && ((style & (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE)).0 == 0
                    || hwnd == windows.foreground)
                && nvidia_overlay_process(hwnd);
            if !overlay
                && (!windows.check_coverage
                    || (style & (WS_EX_LAYERED | WS_EX_TRANSPARENT)).0 != 0
                    || class.is_empty()
                    || [
                        w!("WorkerW"),
                        w!("Progman"),
                        w!("Shell_TrayWnd"),
                        w!("Shell_SecondaryTrayWnd"),
                    ]
                    .iter()
                    .any(|name| class == name.as_wide()))
            {
                return true.into();
            }

            let mut cloaked = 0u32;
            let mut rect = RECT::default();
            // Use DWM bounds to exclude invisible resize borders. Ignore windows
            // whose visibility or shape cannot be established conservatively.
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked == 0
                && DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&raw mut rect).cast(),
                    size_of::<RECT>() as u32,
                )
                .is_ok()
            {
                if overlay {
                    windows.overlays.push(rect);
                } else {
                    let mut region = RECT::default();
                    if GetWindowRgnBox(hwnd, &mut region) == GDI_REGION_TYPE(0) {
                        windows.opaque.push(rect);
                    }
                }
            }
            true.into()
        }
    }

    let mut windows = Windows {
        check_coverage,
        foreground: unsafe { GetForegroundWindow() },
        opaque: Vec::new(),
        overlays: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM((&raw mut windows) as isize));
    }
    displays
        .iter()
        .map(|display| DesktopOcclusion {
            covered: check_coverage && covered(work_area(display.area), &windows.opaque),
            nvidia_overlay: windows
                .overlays
                .iter()
                .any(|&rect| intersects(display.area, rect)),
        })
        .collect()
}

fn work_area(area: RECT) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let monitor = MonitorFromRect(&area, MONITOR_DEFAULTTONULL);
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            area
        }
    }
}

fn intersects(a: RECT, b: RECT) -> bool {
    a.left.max(b.left) < a.right.min(b.right) && a.top.max(b.top) < a.bottom.min(b.bottom)
}

fn covered(area: RECT, windows: &[RECT]) -> bool {
    let mut exposed = vec![area];
    let mut remaining = Vec::new();
    for window in windows {
        for part in exposed.drain(..) {
            let cut = RECT {
                left: part.left.max(window.left),
                top: part.top.max(window.top),
                right: part.right.min(window.right),
                bottom: part.bottom.min(window.bottom),
            };
            if cut.left >= cut.right || cut.top >= cut.bottom {
                remaining.push(part);
                continue;
            }
            remaining.extend(
                [
                    RECT {
                        bottom: cut.top,
                        ..part
                    },
                    RECT {
                        top: cut.bottom,
                        ..part
                    },
                    RECT {
                        top: cut.top,
                        bottom: cut.bottom,
                        right: cut.left,
                        ..part
                    },
                    RECT {
                        top: cut.top,
                        bottom: cut.bottom,
                        left: cut.right,
                        ..part
                    },
                ]
                .into_iter()
                .filter(|r| r.left < r.right && r.top < r.bottom),
            );
        }
        if remaining.is_empty() {
            return true;
        }
        // Keep the health poll bounded with highly fragmented arrangements.
        if remaining.len() > 64 {
            return false;
        }
        std::mem::swap(&mut exposed, &mut remaining);
    }
    false
}

#[cfg(test)]
#[test]
fn occlusion_is_independent_per_display() {
    let rect = |left, top, right, bottom| RECT {
        left,
        top,
        right,
        bottom,
    };
    let left = rect(-1600, 0, 0, 900);
    let right = rect(0, 0, 1600, 900);
    let first = rect(-1600, 0, -800, 900);
    let second = rect(-800, 0, 0, 900);
    assert!(covered(left, &[first, second]));
    assert!(!covered(right, &[first, second]));
    assert!(!covered(left, &[first, rect(-799, 0, 0, 900)]));
    assert!(!covered(left, &[rect(-1600, 0, 0, 899)]));
    assert!(covered(left, &[rect(-1800, -100, 100, 1000)]));
    let overlay = rect(0, 0, 1599, 900);
    assert!(!covered(right, &[overlay]));
    assert!(intersects(right, overlay) && !intersects(left, overlay));
}

/// Read media dimensions without decoding pixels or starting playback.
pub fn media_size(path: &std::path::Path, video: bool) -> Option<[u32; 2]> {
    use windows::Win32::{
        Storage::EnhancedStorage::*, System::Com::StructuredStorage::PropVariantToUInt32,
        UI::Shell::PropertiesSystem::*,
    };
    let name = windows::core::HSTRING::from(path.as_os_str());
    let (w, h) = if video {
        (PKEY_Video_FrameWidth, PKEY_Video_FrameHeight)
    } else {
        (PKEY_Image_HorizontalSize, PKEY_Image_VerticalSize)
    };
    unsafe {
        let props: IPropertyStore =
            SHGetPropertyStoreFromParsingName(&name, None, GPS_DEFAULT).ok()?;
        let size = [props.GetValue(&w).ok()?, props.GetValue(&h).ok()?];
        let to_u32 = |p: &_| PropVariantToUInt32(p).ok().filter(|&n| n > 0);
        Some([to_u32(&size[0])?, to_u32(&size[1])?])
    }
}
