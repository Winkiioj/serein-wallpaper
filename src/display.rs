//! Physical display rectangles in virtual-screen coordinates.
use crate::Result;
use windows::Win32::{
    Devices::Display::*,
    Foundation::{ERROR_INSUFFICIENT_BUFFER, LPARAM, RECT},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
    UI::WindowsAndMessaging::MONITORINFOF_PRIMARY,
};
use windows::core::BOOL;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub area: RECT,
    pub primary: bool,
}

impl Display {
    pub fn size(self) -> [i32; 2] {
        [
            self.area.right - self.area.left,
            self.area.bottom - self.area.top,
        ]
    }
}

fn unique(mut displays: Vec<Display>, primary_only: bool) -> Vec<Display> {
    displays.retain(|display| display.size().iter().all(|&value| value > 0));
    displays.sort_by_key(|display| (!display.primary, display.area.top, display.area.left));
    let mut result: Vec<Display> = Vec::with_capacity(displays.len());
    for display in displays {
        if result.iter().all(|other| other.area != display.area) {
            result.push(display);
        }
    }
    if primary_only {
        result.truncate(1);
    }
    result
}

pub fn active(primary_only: bool) -> Result<Vec<Display>> {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let displays = unsafe { &mut *(data.0 as *mut Vec<Display>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            displays.push(Display {
                area: info.rcMonitor,
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        true.into()
    }
    let mut displays = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM((&raw mut displays) as isize),
        )
        .ok()?;
    }
    let displays = unique(displays, primary_only);
    if displays.is_empty() {
        return Err("Windows 尚未报告可用显示器。".into());
    }
    Ok(displays)
}

#[derive(Clone, Copy)]
pub struct CloneMismatch {
    pub desktop: [u32; 2],
    pub output: [u32; 2],
}

fn different_aspect([width, height]: [u32; 2], [other_width, other_height]: [u32; 2]) -> bool {
    width != 0
        && height != 0
        && other_width != 0
        && other_height != 0
        && u64::from(width) * u64::from(other_height) != u64::from(height) * u64::from(other_width)
}

/// Virtual desktops share a source in Clone. The output timing can have a
/// different aspect ratio even when every wallpaper window covers its source.
pub fn clone_mismatch() -> Option<CloneMismatch> {
    let flags = QDC_ONLY_ACTIVE_PATHS;
    for _ in 0..3 {
        let (mut path_count, mut mode_count) = (0, 0);
        unsafe { GetDisplayConfigBufferSizes(flags, &mut path_count, &mut mode_count) }
            .ok()
            .ok()?;
        if path_count < 2 || mode_count == 0 {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let status = unsafe {
            QueryDisplayConfig(
                flags,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        status.ok().ok()?;
        paths.truncate(path_count as usize);
        modes.truncate(mode_count as usize);
        for (index, path) in paths.iter().enumerate() {
            let source = path.sourceInfo;
            if !paths.iter().enumerate().any(|(other, p)| {
                other != index
                    && p.sourceInfo.id == source.id
                    && p.sourceInfo.adapterId == source.adapterId
            }) {
                continue;
            }
            let Some(mode) = modes
                .get(unsafe { source.Anonymous.modeInfoIdx } as usize)
                .filter(|mode| mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            else {
                continue;
            };
            let source = unsafe { mode.Anonymous.sourceMode };
            let target = path.targetInfo;
            let Some(mode) = modes
                .get(unsafe { target.Anonymous.modeInfoIdx } as usize)
                .filter(|mode| mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
            else {
                continue;
            };
            let size = unsafe { mode.Anonymous.targetMode.targetVideoSignalInfo.activeSize };
            let desktop = [source.width, source.height];
            let mut output = [size.cx, size.cy];
            if matches!(
                target.rotation,
                DISPLAYCONFIG_ROTATION_ROTATE90 | DISPLAYCONFIG_ROTATION_ROTATE270
            ) {
                output.swap(0, 1);
            }
            if different_aspect(desktop, output) {
                return Some(CloneMismatch { desktop, output });
            }
        }
        break;
    }
    None
}

#[cfg(test)]
pub fn primary() -> Result<Display> {
    Ok(active(true)?[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(left: i32, top: i32, width: i32, height: i32, primary: bool) -> Display {
        Display {
            area: RECT {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            primary,
        }
    }

    #[test]
    fn duplicate_and_extended_display_rectangles() {
        let primary = monitor(0, 0, 2560, 1440, true);
        let clone = monitor(0, 0, 2560, 1440, false);
        let portrait = monitor(-1080, -360, 1080, 1920, false);
        let upper = monitor(0, -1080, 1920, 1080, false);
        assert_eq!(unique(vec![clone, primary], false), vec![primary]);
        assert_eq!(
            unique(vec![clone, portrait, primary, upper], false),
            vec![primary, upper, portrait]
        );
        assert_eq!(unique(vec![portrait, primary], true), vec![primary]);
        assert_eq!(portrait.size(), [1080, 1920]);
    }

    #[test]
    fn clone_aspect_is_independent_of_resolution() {
        assert!(different_aspect([2560, 1600], [2560, 1440]));
        assert!(!different_aspect([1920, 1080], [2560, 1440]));
        assert!(!different_aspect([1920, 0], [2560, 1440]));
    }
}
