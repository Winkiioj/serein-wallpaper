//! A small whitelist of declarative clock properties. No project script is run.
use super::{Layer, Loader, Params, gpu::Gpu, num, texture::Pixels, value, vecn};
use crate::Result;
use serde_json::Value;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM, Gdi::*},
    },
    core::w,
};

pub(super) struct Label {
    source: Value,
    text: String,
    size: [u32; 2],
    point: f32,
    comic: bool,
    face: Option<std::rc::Rc<super::font::Face>>,
    vertical: bool,
    blur: f32,
    pub(super) cadence: Cadence,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Cadence {
    Static,
    Date,
    Minute,
    Second,
}
impl Cadence {
    pub(super) fn until_change(self, now: SYSTEMTIME) -> Option<std::time::Duration> {
        let seconds = match self {
            Self::Static => return None,
            Self::Second => 1,
            Self::Minute => 60 - u64::from(now.wSecond),
            Self::Date => {
                86_400
                    - u64::from(now.wHour) * 3600
                    - u64::from(now.wMinute) * 60
                    - u64::from(now.wSecond)
            }
        };
        // Recheck long local-time deadlines periodically for clock and zone changes.
        Some(std::time::Duration::from_millis(
            (seconds * 1000 - u64::from(now.wMilliseconds) + 5).min(60_000),
        ))
    }
}

fn display(source: &Value, time: SYSTEMTIME) -> Option<(String, Cadence)> {
    let props = &source["scriptproperties"];
    let weekday = ["日", "一", "二", "三", "四", "五", "六"][time.wDayOfWeek.min(6) as usize];
    if source["calendar"] == true {
        return Some((
            format!(
                "{:04} | {:02} | {:02} | 星期{weekday}",
                time.wYear, time.wMonth, time.wDay
            ),
            Cadence::Date,
        ));
    }
    if props["format"] == "hh:mm:ss" {
        return Some((
            format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond),
            Cadence::Second,
        ));
    }
    if props.get("showWeek").is_some() {
        return Some((format!("星期{weekday}"), Cadence::Date));
    }
    if props.get("showDate").is_some() {
        let d = props["delimiter"].as_str().unwrap_or(".");
        let year = if props["showYear"] == false {
            String::new()
        } else {
            format!("{}{d}", time.wYear)
        };
        return Some((
            format!("{year}{:02}{d}{:02}", time.wMonth, time.wDay),
            Cadence::Date,
        ));
    }
    if props.get("showCD").is_some() && props.get("showSeconds").is_some() {
        return Some((format!("{:02}", time.wSecond), Cadence::Second));
    }
    if let Some(seconds) = props["showSeconds"]
        .as_bool()
        .or_else(|| props.get("showTime").map(|_| false))
    {
        let h = if value(&props["use24hFormat"]) == false || value(&props["use12hFormat"]) == true {
            (time.wHour + 11) % 12 + 1
        } else {
            time.wHour
        };
        let d = props["delimiter"].as_str().unwrap_or(":");
        let mut text = format!("{h:02}{d}{:02}", time.wMinute);
        if source["clock_dashes"] == true {
            text = format!("-{text}-")
        }
        if seconds {
            text.push_str(&format!("{d}{:02}", time.wSecond))
        }
        return Some((
            text,
            if seconds {
                Cadence::Second
            } else {
                Cadence::Minute
            },
        ));
    }
    if let Some(day) = props["showDay"].as_bool() {
        if day {
            let name = [
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
            ]
            .get(time.wDayOfWeek as usize)?;
            let n = if num(&props["dayFormat"], 1.) == 1. {
                &name[..3]
            } else {
                name
            };
            return Some((
                n.to_ascii_uppercase()
                    .chars()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
                Cadence::Date,
            ));
        }
        let month = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ]
        .get(time.wMonth.checked_sub(1)? as usize)?;
        let m = match num(&props["monthFormat"], 2.) as u32 {
            1 => time.wMonth.to_string(),
            3 => month.to_string(),
            _ => month[..3].to_ascii_uppercase(),
        };
        let d = if props["useDelimiter"] == true {
            props["addDelimiter"].as_str().unwrap_or("/")
        } else {
            " "
        };
        return Some((
            format!("{}{d}{m}{d}{}", time.wDay, time.wYear),
            Cadence::Date,
        ));
    }
    if source.get("script").is_some() {
        return None;
    }
    value(source)
        .as_str()
        .map(|text| (text.to_owned(), Cadence::Static))
}
impl Label {
    fn pixels(&self) -> Result<Pixels<'static>> {
        let [width, height] = self.size;
        let mut text: Vec<u16> = self.text.encode_utf16().take(512).collect();
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width as i32;
        info.bmiHeader.biHeight = -(height as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DeleteObject(bitmap.into());
                return Err("文字绘制失败".into());
            }
            let old = SelectObject(dc, bitmap.into());
            let face = if let Some(f) = &self.face {
                windows::core::PCWSTR(f.name.as_ptr())
            } else if self.comic {
                w!("Comic Sans MS")
            } else {
                w!("Segoe UI")
            };
            let mut h = (self.point * 3.0).min(height as f32 * 0.88).max(6.) as i32;
            if self.vertical {
                h = h
                    .min((height as usize / text.len().max(1)) as i32)
                    .min(width as i32);
            }
            SetTextColor(dc, COLORREF(0xffffff));
            SetBkMode(dc, TRANSPARENT);
            for attempt in 0..2 {
                let f = CreateFontW(
                    -h,
                    0,
                    0,
                    0,
                    500,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    face,
                );
                if f.is_invalid() {
                    break;
                }
                let prev = SelectObject(dc, f.into());
                let mut extent = SIZE::default();
                let _ = GetTextExtentPoint32W(dc, &text, &mut extent);
                let fits = self.vertical || extent.cx < width as i32 - 4 || attempt > 0;
                if fits {
                    let mut rect = RECT {
                        right: width as i32,
                        bottom: height as i32,
                        ..Default::default()
                    };
                    let style = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
                    if self.vertical {
                        let len = text.len().max(1) as i32;
                        for (n, letter) in text.iter_mut().enumerate() {
                            rect.top = n as i32 * height as i32 / len;
                            rect.bottom = (n as i32 + 1) * height as i32 / len;
                            DrawTextW(dc, std::slice::from_mut(letter), &mut rect, style);
                        }
                    } else {
                        DrawTextW(dc, &mut text, &mut rect, style);
                    }
                }
                SelectObject(dc, prev);
                let _ = DeleteObject(f.into());
                if fits {
                    break;
                }
                h = (h * (width as i32 - 4) / extent.cx.max(1)).max(5);
            }
            let _ = GdiFlush();
            pixels.copy_from_slice(std::slice::from_raw_parts(
                bits.cast(),
                (width * height * 4) as usize,
            ));
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(bitmap.into());
        }
        // Soften the glyph mask once per clock change, never on the render loop.
        let mut a: Vec<u8> = pixels.as_chunks::<4>().0.iter().map(|p| p[1]).collect();
        if self.blur > 0. {
            let mut tmp = a.clone();
            for step in [1, width as usize] {
                for i in step..a.len() - step {
                    let v = a[i] as f32;
                    tmp[i] = (v + self.blur.min(1.)
                        * 0.25
                        * (a[i - step] as f32 + a[i + step] as f32 - 2. * v))
                        as u8;
                }
                std::mem::swap(&mut a, &mut tmp);
            }
        }
        for (p, v) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(a) {
            p.copy_from_slice(&[255, 255, 255, v]);
        }
        Ok(Pixels {
            width,
            height,
            pitch: width * 4,
            size: self.size,
            format: DXGI_FORMAT_R8G8B8A8_UNORM,
            bytes: pixels.into(),
            sheet: None,
            uv: [1.; 2],
        })
    }
    pub(super) fn refresh(&mut self, gpu: &Gpu, now: SYSTEMTIME) -> Result<Option<super::View>> {
        let Some((next, _)) = display(&self.source, now) else {
            return Ok(None);
        };
        if self.text == next {
            return Ok(None);
        }
        self.text = next;
        Ok(Some(gpu.upload(&self.pixels()?)?))
    }
}
impl Loader<'_> {
    pub(super) fn label(
        &mut self,
        obj: &Value,
        [cw, ch]: [f32; 2],
        missed: &mut usize,
    ) -> Result<Layer> {
        let mut source = obj["text"].clone();
        if source["script"]
            .as_str()
            .is_some_and(|s| s.contains(r#""-" + hours"#))
        {
            source["clock_dashes"] = Value::Bool(true);
        }
        if !source["scriptproperties"].is_object()
            && source["script"]
                .as_str()
                .is_some_and(|s| s.contains("getFullYear()") && s.contains("getDay()"))
        {
            source["calendar"] = Value::Bool(true);
        }
        if let Some(props) = source
            .get_mut("scriptproperties")
            .and_then(Value::as_object_mut)
        {
            for prop in props.values_mut() {
                if let Some(user) = prop["user"].as_str()
                    && let Some(selected) = self.project.properties.get(user)
                {
                    *prop = value(selected).clone();
                }
            }
        }
        let (text, cadence) = display(&source, super::local_time()).ok_or("未知文字脚本")?;
        let dynamic = source.get("scriptproperties").is_some() || source["calendar"] == true;
        let compact = source["scriptproperties"]["showDay"] == true
            || source["scriptproperties"].get("showSeconds").is_some();
        if let Some(s) = source.as_object_mut() {
            s.remove("script");
        }
        let [x, y] = vecn(&obj["origin"], [cw / 2., ch / 2.]);
        let [sx, sy] = vecn(&obj["scale"], [1., 1.]);
        let [w, h] = vecn(&obj["size"], [480., 140.]).map(|n| n.clamp(12., 8192.));
        let vertical = source["scriptproperties"]["alignVertical"] == true && h > w * 1.5;
        let angle = vecn(&obj["angles"], [0.; 3])[2];
        let [r, g, b] = vecn(&obj["color"], [1.; 3]);
        // Timed labels use the editor text box in half-size local units.
        let path = obj["font"].as_str().unwrap_or("");
        if !self.fonts.contains_key(path)
            && self.fonts.len() < 16
            && path.starts_with("fonts/")
            && let Some(face) = super::font::Face::load(self.project, path)
        {
            self.fonts.insert(path.to_string(), std::rc::Rc::new(face));
        }
        let face = self.fonts.get(path).cloned();
        let [w, h] =
            if vertical || face.is_some() || source["scriptproperties"].get("showCD").is_some() {
                [w, h]
            } else if dynamic {
                [(w * 1.9).min(2048.), (h * 1.9).min(2048.)]
            } else {
                [w, h]
            };
        let density = (self.limit as f32 / cw.max(ch) * sx.abs().max(sy.abs()) * 1.5)
            .clamp(0.15, 2.)
            .min(2048. / w.max(h));
        let size = [w, h].map(|n| (n * density).ceil().clamp(8., 2048.) as u32);
        self.budget = self
            .budget
            .checked_sub((size[0] * size[1] * 4) as usize)
            .ok_or("文字超出预算")?;
        let mut blur = 0.;
        if let Some(fx) = obj["effects"].as_array() {
            for e in fx.iter().filter(|e| super::visible(e, self.project)) {
                if e["file"].as_str().unwrap_or("").contains("blurprecise") {
                    blur = vecn(&e["passes"][0]["constantshadervalues"]["scale"], [1.])[0];
                } else {
                    *missed += 1
                }
            }
        }
        let label = Label {
            source,
            text,
            size,
            vertical,
            face,
            comic: obj["font"] == "systemfont_comicsans",
            point: num(&obj["pointsize"], 32.)
                * density
                * if compact {
                    1.4
                } else if dynamic {
                    1.8
                } else {
                    1.
                },
            blur,
            cadence,
        };
        let view = self.gpu.upload(&label.pixels()?)?;
        let mut resources = super::Resources::default();
        resources[0] = Some(view);
        Ok(Layer {
            label: (cadence != Cadence::Static).then_some(label),
            seconds_bar: false,
            instances: 1,
            sheet: None,
            params: Params {
                pose: [2. * x / cw - 1., 2. * y / ch - 1., w * sx / cw, h * sy / ch],
                orient: [angle.cos(), angle.sin(), cw / ch, 0.],
                tint: [r, g, b, num(&obj["alpha"], 1.)],
                basis: [1., 0., 0., 1.],
                filter: [0., 0., num(&obj["brightness"], 1.), 0.],
                ..Default::default()
            },
            resources,
            add: false,
            animate: false,
            depth: [0.; 2],
            speed: 1.,
        })
    }
}

#[test]
fn clock_values() {
    let t = SYSTEMTIME {
        wYear: 2026,
        wMonth: 12,
        wDay: 20,
        wHour: 0,
        wMinute: 7,
        wSecond: 1,
        ..Default::default()
    };
    let read = |p| {
        display(
            &serde_json::json!({"script":"ignored","scriptproperties":p}),
            t,
        )
        .unwrap()
        .0
    };
    assert_eq!(read(serde_json::json!({"showSeconds":true})), "00:07:01");
    assert_eq!(
        read(serde_json::json!({"showDay":false,"monthFormat":"2"})),
        "20 DEC 2026"
    );
    assert_eq!(read(serde_json::json!({"showDay":true})), "S U N");
    let (_, cadence) = display(
        &serde_json::json!({"scriptproperties":{"showSeconds":false}}),
        t,
    )
    .unwrap();
    assert!(cadence == Cadence::Minute);
    assert_eq!(cadence.until_change(t).unwrap().as_millis(), 59_005);
    assert!(Cadence::Static.until_change(t).is_none());
    assert!(
        display(
            &serde_json::json!({"script":"unrecognized","value":"dummy"}),
            t
        )
        .is_none()
    );
}
