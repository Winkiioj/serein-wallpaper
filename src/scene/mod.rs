mod effects;
mod embedded;
mod font;
mod gpu;
mod labels;
mod movie;
fn local_time() -> windows::Win32::Foundation::SYSTEMTIME {
    unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }
}
mod particles;
mod texture;
pub(crate) fn preview(path: &std::path::Path, size: u32) -> Option<cpui::Bitmap> {
    let bound = if size == 1600 && path.extension().is_none_or(|ext| ext != "img") {
        128 << 20
    } else {
        6 << 20
    };
    if std::fs::metadata(path).ok()?.len() > bound {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let p = texture::wic(&bytes, size).ok()?;
    let (w, h) = (p.width, p.height);
    if size == 1600 {
        return cpui::Bitmap::from_rgba(w, h, p.bytes.into_owned());
    }
    let (sw, sh) = (w.min(h * 16 / 9).max(1), h.min(w * 9 / 16).max(1));
    let mut out = Vec::with_capacity((sw * sh * 4) as usize);
    for y in 0..sh {
        let i = (((h - sh) / 2 + y) * w + (w - sw) / 2) as usize * 4;
        out.extend_from_slice(&p.bytes[i..i + sw as usize * 4]);
    }
    cpui::Bitmap::from_rgba(sw, sh, out)
}

use crate::{
    Result,
    library::{Item, Kind},
    project::{ASSET_LIMIT, Project},
    video::Host,
};
use gpu::{Gpu, Params, Resources, View};
use serde_json::Value;
use std::{collections::HashMap, rc::Rc, time::Instant};
use windows::Win32::{
    Foundation::POINT,
    Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM},
    UI::WindowsAndMessaging::GetCursorPos,
};

fn value(v: &Value) -> &Value {
    v.get("value").unwrap_or(v)
}
fn num(v: &Value, default: f32) -> f32 {
    let v = value(v);
    v.as_f64()
        .map(|n| n as f32)
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|f| f.is_finite())
        .unwrap_or(default)
}
fn vecn<const N: usize>(v: &Value, mut out: [f32; N]) -> [f32; N] {
    let v = value(v);
    if let Some(s) = v.as_str() {
        for (a, b) in out.iter_mut().zip(s.split_whitespace()) {
            if let Ok(n) = b.parse::<f32>()
                && n.is_finite()
            {
                *a = n;
            }
        }
    } else if let Some(a) = v.as_array() {
        for (dst, x) in out.iter_mut().zip(a) {
            *dst = num(x, *dst);
        }
    } else if v.is_number() {
        out.fill(num(v, 0.));
    }
    out
}
fn visible(obj: &Value, project: &Project) -> bool {
    let visible = &obj["visible"];
    let user = &visible["user"];
    if let (Some(name), Some(condition)) = (user["name"].as_str(), user["condition"].as_str())
        && let Some(prop) = project.properties.get(name)
    {
        let actual = value(prop);
        if actual.is_string() || actual.is_number() {
            return actual.as_str().map_or_else(
                || condition.parse::<f64>().ok() == actual.as_f64(),
                |v| v == condition,
            );
        }
    }
    let prop = visible["user"]
        .as_str()
        .and_then(|n| project.properties.get(n));
    value(prop.unwrap_or(visible)).as_bool().unwrap_or(true)
}

// Project coordinates run upwards. Each child's origin is in parent space.
fn world(obj: &Value, objects: &HashMap<i64, &Value>, project: &Project) -> Option<Value> {
    if !visible(obj, project) {
        return None;
    }
    let mut out = obj.clone();
    for property in ["color", "alpha", "brightness", "colorBlendAmount"] {
        if let Some(selected) = obj[property]["user"]
            .as_str()
            .and_then(|key| project.properties.get(key))
        {
            let selected = value(selected);
            if selected.is_number() || selected.is_string() || selected.is_array() {
                out[property] = selected.clone();
            }
        }
    }
    let mut link = obj;
    let mut pos = vecn(&obj["origin"], [0.; 2]);
    let mut scale = vecn(&obj["scale"], [1.; 2]);
    let mut angle = vecn(&obj["angles"], [0.; 3])[2];
    let mut count = 0;
    while let Some(parent) = link["parent"].as_i64().and_then(|n| objects.get(&n)) {
        if count >= 32 || !visible(parent, project) {
            return None;
        }
        let [x, y] = vecn(&parent["origin"], [0.; 2]);
        let [sx, sy] = vecn(&parent["scale"], [1.; 2]);
        let a = vecn(&parent["angles"], [0.; 3])[2];
        let (s, c) = a.sin_cos();
        let [u, v] = pos;
        pos = [x + c * u * sx - s * v * sy, y + s * u * sx + c * v * sy];
        scale = [sx * scale[0], sy * scale[1]];
        angle += a;
        count += 1;
        link = parent;
    }
    if count > 0 {
        out["origin"] = serde_json::json!(pos);
        out["scale"] = serde_json::json!(scale);
        out["angles"] = serde_json::json!([0., 0., angle]);
    }
    Some(out)
}

#[derive(Clone)]
struct Asset {
    view: View,
    sheet: Option<Rc<texture::Sheet>>,
    uv: [f32; 2],
    mono: bool,
    width: u32,
    height: u32,
}
struct Loader<'a> {
    gpu: &'a Gpu,
    project: &'a Project,
    cache: HashMap<String, Asset>,
    fonts: HashMap<String, Rc<font::Face>>,
    budget: usize,
    sprites: u32,
    coverage: f32,
    limit: u32,
}
impl Loader<'_> {
    fn resolve(&self, name: &str) -> Option<String> {
        if name.starts_with('_') || name.is_empty() {
            return None;
        }
        let n = name.strip_prefix("materials/").unwrap_or(name);
        [
            format!("materials/{n}.tex"),
            format!("materials/{n}"),
            name.to_owned(),
            format!("materials/{n}.png"),
            format!("materials/{n}.jpg"),
        ]
        .into_iter()
        .find(|p| self.project.exists(p))
    }
    fn asset(&mut self, name: &str) -> Result<Asset> {
        let path = match self.resolve(name) {
            Some(p) => p,
            None if name.starts_with("particle/") || name == "#solid" => format!("#builtin/{name}"),
            None => return Err(format!("缺少纹理 {name}").into()),
        };
        if let Some(asset) = self.cache.get(&path) {
            return Ok(asset.clone());
        }
        let data;
        let pixels = if path.starts_with("#builtin/") {
            particles::builtin(name).ok_or_else(|| format!("缺少纹理 {name}"))?
        } else {
            data = self.project.read(&path, ASSET_LIMIT)?;
            texture::decode(&data, self.limit)?
        };
        self.budget = self
            .budget
            .checked_sub(pixels.bytes.len())
            .ok_or("超出场景纹理预算")?;
        let asset = Asset {
            view: self.gpu.upload(&pixels)?,
            uv: pixels.uv,
            mono: matches!(pixels.format, DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_R8G8_UNORM),
            width: pixels.size[0],
            height: pixels.size[1],
            sheet: pixels.sheet,
        };
        self.cache.insert(path, asset.clone());
        Ok(asset)
    }

    fn layer(
        &mut self,
        obj: &Value,
        canvas: [f32; 2],
        parallax: f32,
        missed: &mut usize,
    ) -> Result<Layer> {
        let image = value(&obj["image"]).as_str().ok_or("非图像图层")?;
        let solid = image == "models/util/solidlayer.json";
        if solid
            && obj["effects"].as_array().is_some_and(|effects| {
                effects.iter().any(|e| {
                    visible(e, self.project)
                        && e["file"].as_str().is_some_and(|name| {
                            name.contains("/video/")
                                || name.to_ascii_lowercase().contains("audio_bars")
                        })
                })
            })
        {
            return Err("实心图层依赖尚未支持的内容生成特效".into());
        }
        let model = if !solid && image.to_ascii_lowercase().ends_with(".json") {
            self.project.json(image)?
        } else {
            Value::Null
        };
        let material = obj["material"]
            .as_str()
            .or_else(|| model["material"].as_str())
            .and_then(|p| self.project.json(p).ok())
            .unwrap_or_default();
        let pass = &material["passes"][0];
        let textures = obj["textures"]
            .as_array()
            .or_else(|| pass["textures"].as_array());
        let texture = textures
            .and_then(|a| a.first())
            .and_then(|s| s.as_str())
            .unwrap_or(if solid { "#solid" } else { image });
        let asset = self.asset(texture)?;
        let mut resources: Resources = Default::default();
        resources[0] = Some(asset.view);
        let [cw, ch] = canvas;
        let [mut x, mut y] = vecn(&obj["origin"], [cw / 2., ch / 2.]);
        let [sx, sy] = vecn(&obj["scale"], [1., 1.]);
        let [w, h] = vecn(
            &obj["size"],
            [
                num(&model["width"], asset.width as f32),
                num(&model["height"], asset.height as f32),
            ],
        );
        let angle = vecn(&obj["angles"], [0.; 3])[2];
        let angle = if angle.abs() > std::f32::consts::TAU {
            angle.to_radians()
        } else {
            angle
        };
        let alignment = obj["alignment"].as_str().unwrap_or("");
        let anchor = |positive: &str, negative: &str| {
            if alignment.contains(positive) {
                0.5
            } else if alignment.contains(negative) {
                -0.5
            } else {
                0.
            }
        };
        let dx = w * sx * anchor("left", "right");
        let dy = h * sy * anchor("bottom", "top");
        x += dx * angle.cos() - dy * angle.sin();
        y += dx * angle.sin() + dy * angle.cos();
        let [r, g, b] = vecn(&obj["color"], [1.; 3]);
        let mut params = Params {
            pose: [2. * x / cw - 1., 2. * y / ch - 1., w * sx / cw, h * sy / ch],
            orient: [angle.cos(), angle.sin(), cw / ch, 0.],
            tint: [
                r,
                g,
                b,
                num(&obj["alpha"], 1.) * num(&obj["colorBlendAmount"], 1.),
            ],
            basis: [asset.uv[0], 0., 0., asset.uv[1]],
            filter: [
                0.,
                0.,
                num(&obj["brightness"], 1.),
                if asset.mono { 1. } else { 0. },
            ],
            ..Default::default()
        };
        let mut animate = asset.sheet.as_ref().is_some_and(|s| s.animated());
        if asset.sheet.is_some() {
            params.uv[..2].copy_from_slice(&[0.5 / asset.width as f32, 0.5 / asset.height as f32]);
        }
        let mut speed = 1.;

        if pass["shader"] == "flag" {
            let data = &pass["constantshadervalues"];
            speed = num(&data["Speed"], 1.);
            params.motion[1] = num(&data["Strength"], 0.5) * 0.014;
            animate = true;
        }
        let (pointer, moving) = self.effects(
            obj,
            (w / h.max(1.)).abs(),
            &mut params,
            &mut resources,
            missed,
        );
        animate |= moving;
        let mut depth = vecn(&obj["parallaxDepth"], [0., 0.]).map(|n| n * parallax);
        for k in 0..2 {
            depth[k] += pointer[k];
        }
        let add = pass["blending"].as_str() == Some("additive");
        Ok(Layer {
            label: None,
            seconds_bar: obj["scale"]["script"]
                .as_str()
                .is_some_and(|s| s.contains(".getSeconds()") && s.contains("second / 60")),
            instances: 1,
            sheet: asset.sheet,
            params,
            resources,
            add,
            animate,
            depth,
            speed,
        })
    }
}

struct Layer {
    label: Option<labels::Label>,
    seconds_bar: bool,
    instances: u32,
    sheet: Option<Rc<texture::Sheet>>,
    params: Params,
    resources: Resources,
    add: bool,
    animate: bool,
    depth: [f32; 2],
    speed: f32,
}

pub struct Scene {
    movie: Option<movie::Movie>,
    layers: Vec<Layer>,
    gpu: Gpu,
    pub host: Host,
    bg: [f32; 4],
    zoom: [f32; 2],
    design_zoom: f32,
    shake: f32,
    parallax: bool,
    last_cursor: [f32; 2],
    time: f32,
    previous: Instant,
    animated: bool,
    clock_cadence: labels::Cadence,
    next_clock: Option<Instant>,
    seconds: u16,
    cursor_moved: Instant,
    paused: bool,
    needs_present: bool,
    pub note: String,
    pub source_size: [u32; 2],
}
impl Scene {
    #[cfg(test)]
    pub fn open(item: &Item, max: u32) -> Result<Self> {
        Self::open_fit(item, max, false)
    }
    #[cfg(test)]
    pub fn open_fit(item: &Item, max: u32, fit: bool) -> Result<Self> {
        Self::open_on(item, max, fit, crate::display::primary()?)
    }
    pub fn open_on(
        item: &Item,
        max: u32,
        fit: bool,
        display: crate::display::Display,
    ) -> Result<Self> {
        Self::open_in(item, max, fit, Host::create_on(display)?)
    }
    pub fn open_in(item: &Item, max: u32, fit: bool, host: Host) -> Result<Self> {
        let project = Project::open(&item.path, Kind::Scene)?;
        let doc = project.json(&project.entry)?;
        let general = &doc["general"];
        let projection = &general["orthogonalprojection"];
        let cw = num(&projection["width"], 1920.).clamp(1., 32768.);
        let ch = num(&projection["height"], 1080.).clamp(1., 32768.);
        let [r, g, b] = vecn(&general["clearcolor"], [0.; 3]);
        let shake = if value(&general["camerashake"]).as_bool() == Some(true) {
            num(&general["camerashakeamplitude"], 0.5) * 0.01
        } else {
            0.
        };
        let depth = if value(&general["cameraparallax"]).as_bool() == Some(true) {
            num(&general["cameraparallaxamount"], 0.5) * 0.1
        } else {
            0.
        };
        let clip = embedded::background(item, &project, &doc)?;
        let max = max.min(cw.max(ch).ceil() as u32).max(1);
        let gpu = Gpu::new(host.hwnd, host.width, host.height, max, clip.is_some())?;
        let mut loader = Loader {
            gpu: &gpu,
            project: &project,
            cache: HashMap::new(),
            fonts: HashMap::new(),
            budget: 192 << 20,
            sprites: 8192,
            coverage: 5.0,
            limit: if fit {
                gpu.width.max(gpu.height)
            } else {
                ((gpu.height as f32 * cw / ch)
                    .max(gpu.width as f32 * ch / cw)
                    .ceil() as u32)
                    .max(gpu.width.max(gpu.height))
                    .min(max * 2)
            },
        };
        let movie = if let Some((file, key)) = clip {
            let (engine, asset) =
                movie::Movie::open(&gpu, &file, [cw as u32, ch as u32], loader.limit)?;
            loader.cache.insert(key, asset);
            Some(engine)
        } else {
            None
        };
        let mut layers = Vec::new();
        let mut missed = 0;
        let mut last_failure = None;
        let objects = doc["objects"].as_array().ok_or("场景缺少 objects 列表")?;
        if objects.len() > 2048 {
            return Err("项目图层数量过多".into());
        }
        let by_id = objects
            .iter()
            .filter_map(|o| Some((o["id"].as_i64()?, o)))
            .collect::<HashMap<_, _>>();
        for object in objects.iter().filter_map(|o| world(o, &by_id, &project)) {
            let object = &object;
            if let Some(name) = value(&object["image"]).as_str()
                && matches!(
                    name,
                    "models/util/fullscreenlayer.json"
                        | "models/util/projectlayer.json"
                        | "models/util/composelayer.json"
                )
                && object["effects"]
                    .as_array()
                    .is_none_or(|a| a.iter().all(|e| !visible(e, &project)))
            {
                continue;
            }
            // A fully transparent image or text still supplies its transform to children.
            if num(&object["alpha"], 1.) == 0. {
                continue;
            }
            let particle = object.get("particle").is_some();
            let text = object.get("text").is_some();
            if !particle && !text && object.get("image").is_none() {
                if object.get("model").is_some() {
                    missed += 1;
                }
                continue;
            }
            if layers.len() >= 256 {
                return Err("可见图层超出渲染预算".into());
            }
            let layer = if text {
                loader.label(object, [cw, ch], &mut missed)
            } else if particle {
                loader.particles(object, [cw, ch], depth, &mut missed)
            } else {
                loader.layer(object, [cw, ch], depth, &mut missed)
            };
            match layer {
                Ok(layer) => layers.push(layer),
                Err(err) => {
                    #[cfg(test)]
                    if std::env::var_os("SEREIN_SCENE_DIR").is_some() {
                        eprintln!("skipped {}: {err}", object["id"]);
                    }
                    last_failure = Some(err);
                    missed += 1;
                }
            }
        }
        let mut note = String::new();
        if layers.is_empty()
            && objects.is_empty()
            && let Some(still) = &item.still
        {
            let relative = still
                .strip_prefix(item.path.parent().ok_or("无项目目录")?)?
                .to_string_lossy();
            let obj = serde_json::json!({"image":relative,"size":[cw,ch]});
            layers.push(loader.layer(&obj, [cw, ch], 0., &mut missed)?);
            note = "空场景 · 显示项目底图".to_string();
        }
        if layers.is_empty() {
            return Err(
                last_failure.unwrap_or_else(|| "没有支持的可见图层。当前支持 2D 图像场景。".into())
            );
        }
        let parallax = layers.iter().any(|l| l.depth != [0., 0.]);
        let animated = layers.iter().any(|l| l.animate) || shake != 0.;
        let clock_cadence = layers
            .iter()
            .map(|layer| {
                if layer.seconds_bar {
                    labels::Cadence::Second
                } else {
                    layer
                        .label
                        .as_ref()
                        .map_or(labels::Cadence::Static, |label| label.cadence)
                }
            })
            .max()
            .unwrap_or(labels::Cadence::Static);
        if note.is_empty() {
            note = if movie.is_some() {
                format!("视频合成 · {}×{}", gpu.width, gpu.height)
            } else if animated || parallax || clock_cadence != labels::Cadence::Static {
                format!("GPU 场景 · {}×{}", gpu.width, gpu.height)
            } else {
                "静止场景 · 按需绘制".to_string()
            };
        }
        if missed > 0 {
            note.push_str(&format!(" · 已略过 {missed} 项"));
        }
        let aspect = (cw / ch) / (gpu.width as f32 / gpu.height as f32);
        let design_zoom = num(&general["zoom"], 1.).clamp(0.1, 10.) * (1. + shake.abs());
        let zoom = Self::viewport_zoom(aspect, design_zoom, fit);
        let now = Instant::now();
        let local = local_time();
        let scene = Self {
            movie,
            layers,
            gpu,
            host,
            bg: [r, g, b, 1.],
            zoom,
            design_zoom,
            shake,
            parallax,
            last_cursor: [0.; 2],
            time: 0.,
            previous: now,
            animated,
            clock_cadence,
            next_clock: clock_cadence.until_change(local).map(|wait| now + wait),
            seconds: local.wSecond,
            cursor_moved: now,
            paused: false,
            needs_present: false,
            note,
            source_size: [cw as u32, ch as u32],
        };
        Ok(scene)
    }
    pub fn show(&self) -> Result<()> {
        self.host.show()?;
        // A hidden swap chain may have returned DXGI_STATUS_OCCLUDED.
        // Static layers will not have a frame timer to retry the first present.
        self.render();
        self.gpu.present()
    }
    pub fn set_overlay_hidden(&self, hidden: bool) -> Result<()> {
        if self.host.set_overlay_hidden(hidden)? {
            // A manually paused scene still needs its last frame when uncovered.
            self.render();
            self.gpu.present()?;
        }
        Ok(())
    }
    fn viewport_zoom(aspect: f32, scale: f32, fit: bool) -> [f32; 2] {
        if fit {
            [aspect.min(1.) * scale, aspect.recip().min(1.) * scale]
        } else {
            [aspect.max(1.) * scale, aspect.recip().max(1.) * scale]
        }
    }
    pub fn set_fit(&mut self, fit: bool) -> Result<()> {
        let [width, height] = self.source_size;
        let aspect =
            (width as f32 / height as f32) / (self.gpu.width as f32 / self.gpu.height as f32);
        self.zoom = Self::viewport_zoom(aspect, self.design_zoom, fit);
        self.render();
        self.gpu.present()
    }
    pub fn ticking(&self) -> bool {
        !self.paused && self.needs_updates()
    }
    pub fn needs_updates(&self) -> bool {
        self.movie.is_some()
            || self.animated
            || self.parallax
            || self.next_clock.is_some()
            || self.needs_present
    }
    pub fn frame_interval(&self, frame_ms: u32) -> Option<u32> {
        if self.paused {
            return None;
        }
        if self.needs_present {
            return Some(10);
        }
        if self.animated || self.movie.is_some() {
            return Some(frame_ms);
        }
        let frame = if self.parallax {
            let idle = self.cursor_moved.elapsed().as_millis() >= 400;
            Some(if idle { frame_ms.max(80) } else { frame_ms })
        } else {
            None
        };
        let clock = self.next_clock.map(|due| {
            due.saturating_duration_since(Instant::now())
                .as_millis()
                .clamp(10, 60_000) as u32
        });
        frame.into_iter().chain(clock).min()
    }
    pub fn invalidate_clock(&mut self) {
        if self.next_clock.is_some() {
            self.next_clock = Some(Instant::now());
        }
    }
    pub fn pause(&mut self, paused: bool) {
        if self.paused != paused {
            self.paused = paused;
            if let Some(movie) = &self.movie {
                movie.pause(paused);
            }
            if paused {
                self.gpu.trim();
            } else {
                self.needs_present = true;
                self.invalidate_clock();
            }
            self.previous = Instant::now();
        }
    }
    pub fn tick(&mut self) -> Result<()> {
        if !self.ticking() {
            return Ok(());
        }
        let mut updated = std::mem::take(&mut self.needs_present);
        if let Some(movie) = &self.movie {
            updated |= movie.advance()?;
        }
        if self.next_clock.is_some_and(|due| Instant::now() >= due) {
            let checked = Instant::now();
            let now = local_time();
            self.next_clock = self
                .clock_cadence
                .until_change(now)
                .map(|wait| checked + wait);
            if now.wSecond != self.seconds {
                self.seconds = now.wSecond;
                updated |= self.layers.iter().any(|l| l.seconds_bar);
            }
            for l in &mut self.layers {
                if let Some(label) = &mut l.label
                    && let Some(tex) = label.refresh(&self.gpu, now)?
                {
                    l.resources[0] = Some(tex);
                    updated = true;
                }
            }
        }
        if !self.parallax && !self.animated && !updated {
            return Ok(());
        }
        if self.parallax {
            let mut p = POINT::default();
            unsafe {
                GetCursorPos(&mut p)?;
                windows::Win32::Graphics::Gdi::ScreenToClient(self.host.hwnd, &mut p).ok()?;
            }
            let xy = [
                (p.x as f32 / self.host.width as f32 - 0.5).clamp(-0.5, 0.5),
                (0.5 - p.y as f32 / self.host.height as f32).clamp(-0.5, 0.5),
            ];
            if xy == self.last_cursor && !self.animated && !updated {
                return Ok(());
            }
            if xy != self.last_cursor {
                self.cursor_moved = Instant::now();
            }
            self.last_cursor = xy;
        }
        let now = Instant::now();
        self.time += now.duration_since(self.previous).as_secs_f32().min(0.2);
        self.previous = now;
        self.render();
        self.gpu.present()
    }
    fn render(&self) {
        self.gpu.begin(&self.bg);
        let shake = [
            (self.time * 2.1).sin() * self.shake,
            (self.time * 1.7).cos() * self.shake,
        ];
        for layer in &self.layers {
            let mut p = layer.params;
            if layer.seconds_bar {
                let ratio = f32::from(self.seconds) / 60.;
                p.pose[0] -= p.pose[2] * (1. - ratio);
                p.pose[2] *= ratio;
            }
            if let Some(sheet) = &layer.sheet {
                let (origin, basis) = sheet.sample(self.time);
                p.basis = basis;
                p.uv[2..].copy_from_slice(&origin);
            }
            for (i, offset) in shake.into_iter().enumerate() {
                p.pose[i] =
                    (p.pose[i] + layer.depth[i] * self.last_cursor[i] + offset) * self.zoom[i];
                p.pose[i + 2] *= self.zoom[i];
            }
            p.orient[2] = self.gpu.width as f32 / self.gpu.height as f32;
            p.orient[3] = self.time * layer.speed;
            self.gpu
                .draw(&p, &layer.resources, layer.add, layer.instances);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        library::{self, Source},
        project::tests::package,
        win,
    };
    use std::fs;
    #[test]
    #[ignore = "Local rendering audit of owned workshop files"]
    fn audit_owned_scenes() -> Result<()> {
        let Ok(dir) = std::env::var("SEREIN_SCENE_DIR") else {
            return Ok(());
        };
        let _com = win::Apartment::new()?;
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let mut found = 0;
        for entry in fs::read_dir(dir)?.flatten() {
            let Some(item) = library::project(&entry.path()).filter(|i| i.kind == Kind::Scene)
            else {
                continue;
            };
            let id = entry.file_name().to_string_lossy().to_string();

            let focus = matches!(id.as_str(), "3841634015" | "3846150629");
            let mut scene = match Scene::open(&item, if focus { 2560 } else { 960 }) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("audit {id} ERROR {err}");
                    assert!(!focus);
                    continue;
                }
            };
            let snap = |s: &Scene| -> Result<Vec<u8>> {
                s.render();
                s.gpu.capture()
            };
            let next = |s: &Scene| -> Result<()> {
                if let Some(movie) = &s.movie {
                    for _ in 0..500 {
                        if movie.advance()? {
                            return Ok(());
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    return Err("片源超时".into());
                }
                Ok(())
            };
            next(&scene)?;
            let a = snap(&scene)?;
            let write = |n: u8, data: &[u8]| {
                fs::write(
                    std::env::temp_dir().join(format!(
                        "v5-{id}-{n}-{}-{}.bgra",
                        scene.gpu.width, scene.gpu.height
                    )),
                    data,
                )
            };
            write(1, &a)?;
            let mut changed = 0;
            for t in [0.85, 1.8, 2.9, 4.0] {
                scene.time = t;
                if scene.parallax {
                    scene.last_cursor = [0.3, -0.15];
                }
                next(&scene)?;
                let b = snap(&scene)?;
                write(2, &b)?;
                let n = a
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(b.as_chunks::<4>().0.iter())
                    .filter(|(x, y)| x.iter().zip(*y).any(|(u, v)| u.abs_diff(*v) > 3))
                    .count();
                changed = changed.max(n);
                if !focus {
                    break;
                }
            }
            eprintln!(
                "audit {id} {} layers={} change={changed}",
                scene.note,
                scene.layers.len()
            );
            if !focus {
                continue;
            }
            found += 1;
            assert!(changed > 10 && scene.ticking() && !scene.note.contains("略过"));
            assert_eq!(scene.layers.len(), if id == "3841634015" { 5 } else { 1 });
            if id == "3841634015" {
                assert_eq!(scene.layers[1].instances, 90);
                for layer in &scene.layers[1..] {
                    scene.gpu.begin(&[0., 0., 0., 1.]);
                    let mut p = layer.params;
                    for k in 0..2 {
                        p.pose[k] *= scene.zoom[k];
                        p.pose[k + 2] *= scene.zoom[k]
                    }
                    scene
                        .gpu
                        .draw(&p, &layer.resources, layer.add, layer.instances);
                    let bytes = scene.gpu.capture()?;
                    let count = bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|p| p[0] > 30)
                        .count();
                    eprintln!("visible overlay pixels {count}");
                    assert!(count > 20);
                }
            }
            let fit = Scene::open_fit(&item, 960, true)?;
            assert!(fit.zoom[0] <= 1. && fit.zoom[1] <= 1.);
            let small = Scene::open(&item, 960)?;
            let pixels = snap(&small)?;
            fs::write(
                std::env::temp_dir().join(format!(
                    "scene-{id}-{}-{}.bgra",
                    small.gpu.width, small.gpu.height
                )),
                pixels,
            )?;
        }
        assert_eq!(found, 2);
        Ok(())
    }
    #[test]
    #[ignore = "Needs a D3D11 device and a logged-in Explorer desktop"]
    fn packed_scene_frames() -> Result<()> {
        let _com = win::Apartment::new()?;
        let dir = std::env::temp_dir().join("serein-packed-scene");
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join("project.json"),
            br#"{"type":"scene","file":"scene.json"}"#,
        )?;
        let scene=br#"{"general":{"orthogonalprojection":{"width":1920,"height":1080}},"objects":[
          {"image":"models/picture.json","size":"1920 1080","effects":[{"file":"effects/waterripple/effect.json","passes":[{"constantshadervalues":{"strength":1.4}}]}]},
          {"image":"materials/patch.tex","size":"160 160","origin":"960 540 0","angles":"0 0 15"},
          {"particle":"particles/fire.json","origin":"340 240 0"}]}"#;
        fs::write(
            dir.join("scene.pkg"),
            package(&[
                ("scene.json", scene),
                (
                    "models/picture.json",
                    br#"{"material":"materials/picture.json"}"#,
                ),
                (
                    "materials/picture.json",
                    br#"{"passes":[{"textures":["base"]}]}"#,
                ),
                (
                    "materials/base.jpg",
                    include_bytes!("../../assets/dusk.jpg"),
                ),
                ("materials/patch.tex", &texture::fixture()),
                ("particles/fire.json",br#"{"material":"materials/fire.json","emitter":[{"name":"boxrandom","rate":12,"distancemax":"200 80 0"}],"initializer":[{"name":"velocityrandom","min":"0 12","max":"0 80"},{"name":"sizerandom","min":24,"max":48}],"operator":[{"name":"alphafade"}]}"#),
                ("materials/fire.json",br#"{"passes":[{"textures":["patch"]}]}"#),
            ]),
        )?;
        let item = library::project(&dir).ok_or("index")?;
        let mut s = Scene::open(&item, 960)?;
        assert!(s.host.alive() && s.ticking());
        assert_eq!(s.layers.len(), 3);
        assert_eq!(s.layers[2].instances, 24);
        let pixels = |s: &Scene| -> Result<Vec<u8>> {
            s.render();
            s.gpu.capture()
        };
        let a = pixels(&s)?;
        let center = ((s.gpu.height / 2 * s.gpu.width + s.gpu.width / 2) * 4) as usize;
        assert_eq!(&a[center..center + 3], &[0, 0, 255]);
        s.time = 1.25;
        let b = pixels(&s)?;
        let changed = a.iter().zip(&b).filter(|(x, y)| x != y).count();
        assert!(changed > a.len() / 20, "only {changed} changed bytes");
        s.pause(true);
        s.tick()?;
        assert_eq!(b, pixels(&s)?);
        s.pause(false);
        assert!(s.ticking());
        s.layers.drain(0..2);
        let particles = pixels(&s)?;
        assert!(particles.as_chunks::<4>().0.iter().any(|rgba| rgba[2] > 60));
        s.time += 0.5;
        assert!(particles != pixels(&s)?);
        drop(s);
        let demo = library::project(&library::assets().join("tide")).ok_or("missing tide")?;
        let mut tide = Scene::open(&demo, 960)?;
        assert!(tide.ticking() && tide.layers[0].resources[1].is_some());
        let a = pixels(&tide)?;
        tide.time = 2.;
        assert!(a != pixels(&tide)?);
        drop(tide);
        let mut tested = 0;
        for item in library::collect(&Default::default())
            .iter()
            .filter(|i| i.source == Source::Steam && i.kind == Kind::Scene && i.still.is_some())
            .take(3)
        {
            let Ok(s) = Scene::open(item, 960) else {
                continue;
            };
            let data = pixels(&s)?;
            assert!(!data.is_empty());
            eprintln!("Local scene {tested} · {}", s.note);
            tested += 1;
        }
        eprintln!("GPU frame differences {changed}, local projects {tested}");
        Ok(())
    }
}
