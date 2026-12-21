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

/// Detect occlusion in physical desktop coordinates. Keep rendering when the
/// covering windows leave any of a display's usable desktop exposed.
pub fn covered_displays(displays: &[crate::display::Display]) -> Vec<bool> {
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };

    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return true.into();
            }
            let style = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
            if (style & (WS_EX_LAYERED | WS_EX_TRANSPARENT)).0 != 0 {
                return true.into();
            }
            let mut class = [0u16; 64];
            let len = GetClassNameW(hwnd, &mut class) as usize;
            if len == 0
                || [
                    w!("WorkerW"),
                    w!("Progman"),
                    w!("Shell_TrayWnd"),
                    w!("Shell_SecondaryTrayWnd"),
                ]
                .iter()
                .any(|name| class[..len] == *name.as_wide())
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
                let mut region = RECT::default();
                if GetWindowRgnBox(hwnd, &mut region) == GDI_REGION_TYPE(0) {
                    let windows = &mut *(data.0 as *mut Vec<RECT>);
                    windows.push(rect);
                }
            }
            true.into()
        }
    }

    let mut windows = Vec::<RECT>::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM((&raw mut windows) as isize));
    }
    displays
        .iter()
        .map(|display| {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let work = unsafe {
                let monitor = MonitorFromRect(&display.area, MONITOR_DEFAULTTONULL);
                if GetMonitorInfoW(monitor, &mut info).as_bool() {
                    info.rcWork
                } else {
                    display.area
                }
            };
            covered(work, &windows)
        })
        .collect()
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
