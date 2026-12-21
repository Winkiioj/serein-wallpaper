//! Analytic particle motion with one instanced GPU draw per sprite emitter.
use super::{Layer, Loader, num, value, vecn};
use crate::Result;
use serde_json::Value;

// Stand-in only when the project's built-in rose petal atlas is absent.
// A folded, notched silhouette with a pale rim and a tapered pink base.
pub(super) fn petal() -> super::texture::Pixels<'static> {
    let mut bytes = Vec::with_capacity(64 * 64 * 4);
    for j in 0..64 {
        for i in 0..64 {
            let v = (j as f32 + 0.5) / 32. - 1.;
            let u = (i as f32 + 0.5) / 32. - 1. + 0.18 * v;
            let x = u / (0.69 - 0.25 * v);
            let y = (v + 0.18 * (-110. * u * u).exp()) / 0.91;
            let a = ((1. - x * x - y * y) * 14.).clamp(0., 1.);
            let fold =
                (v * 0.35 + 0.45 - 0.22 * x.abs() + 0.12 * (-100. * u * u).exp()).clamp(0., 1.);
            bytes.extend([
                255,
                (253. - 75. * fold) as u8,
                (254. - 39. * fold) as u8,
                (255. * a) as u8,
            ]);
        }
    }
    super::texture::Pixels {
        width: 64,
        height: 64,
        size: [64, 64],
        pitch: 256,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
        bytes: bytes.into(),
        uv: [1.; 2],
        sheet: None,
    }
}
// Analytic substitutes for common unbundled stock sprites. Keep to a single
// small atlas cell per shape, shared by all emitters using the same name.
pub(super) fn builtin(path: &str) -> Option<super::texture::Pixels<'static>> {
    if path == "particle/nature/rosepetals" {
        return Some(petal());
    }
    let mode = match path {
        "particle/nature/leaves1" => 1,
        "particle/fire/fire1" | "particle/fire/fire2" => 2,
        "particle/debris/debris1" => 3,
        "particle/lightning/lightning2" => 4,
        "particle/beam/beam_2_fade" | "particle/drop" => 5,
        "particle/light/light_shafts_0" | "particle/light/light_shafts_6" => 6,
        "particle/fog/fog1" => 7,
        "particle/light/flare_2"
        | "particle/halo"
        | "particle/halo_4"
        | "particle/halo_6"
        | "particle/chromaticdot" => 8,
        "#solid" => 0,
        _ => return None,
    };
    let side: u32 = if mode == 0 { 1 } else { 64 };
    let mut bytes = Vec::with_capacity((side * side * 4) as usize);
    for j in 0..side {
        for i in 0..side {
            let x = (i as f32 - 31.5) / 32.;
            let y = (j as f32 - 31.5) / 32.;
            let r = x * x + y * y;
            let a = match mode {
                1 => {
                    let f = x.atan2(-y);
                    let edge = 0.55 + 0.31 * (f * 7.).cos() - 0.22 * y;
                    (edge - r.sqrt()) * 18.
                }
                2 => {
                    let k = x + 0.16 * (y * 6.).sin() + 0.08 * (y * 13.).sin();
                    (-6. * k * k - 3. * y * y).exp() * (1. + y) * 0.78
                }
                3 => (0.6 - x.abs() - y.abs() * 0.6) * 10.,
                4 => {
                    let line = x + 0.12 * (13. * y).sin() + 0.045 * (36. * y).sin();
                    (-180. * line * line).exp() * (1. - y.abs())
                }
                5 => (-12. * x * x).exp() * (1. - y.abs()),
                6 => (-24. * x * x).exp() * (1. - y.abs()) * 0.24,
                7 => {
                    (-3. * r).exp()
                        * (0.32 + 0.12 * (12. * x + 3. * (7. * y).sin()).sin())
                        * (1. - r)
                }
                8 => (-9. * r).exp() * 0.6 + (-38. * r).exp() * 0.4,
                _ => 1.,
            };
            let rgb = match mode {
                1 => [255, (120. - 75. * y) as u8, 48],
                2 => [255, 227, 175],
                _ => [255; 3],
            };
            bytes.extend(rgb);
            bytes.push((a.clamp(0., 1.) * 255.) as u8);
        }
    }
    Some(super::texture::Pixels {
        width: side,
        height: side,
        size: [side; 2],
        pitch: 4 * side,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
        bytes: bytes.into(),
        uv: [1.; 2],
        sheet: None,
    })
}
fn parts<'a>(cfg: &'a Value, key: &str) -> &'a [Value] {
    match &cfg[key] {
        Value::Array(a) => a,
        part @ Value::Object(_) => std::slice::from_ref(part),
        _ => &[],
    }
}
fn name(v: &Value) -> &str {
    v["name"].as_str().unwrap_or("")
}
fn pair(v: &Value) -> [f32; 2] {
    [num(&v["min"], 0.), num(&v["max"], num(&v["min"], 0.))]
}
fn color(v: &Value) -> [f32; 3] {
    let rgb = vecn(v, [1.; 3]);
    if rgb.iter().any(|n| *n > 1.) {
        rgb.map(|n| n / 255.)
    } else {
        rgb
    }
}

impl Loader<'_> {
    pub(super) fn particles(
        &mut self,
        obj: &Value,
        canvas: [f32; 2],
        parallax: f32,
        missed: &mut usize,
    ) -> Result<Layer> {
        let definition;
        let doc = match value(&obj["particle"]) {
            Value::String(path) => {
                definition = self.project.json(path)?;
                &definition
            }
            inline @ Value::Object(_) => inline,
            _ => return Err("无效的粒子定义".into()),
        };
        let renderer = parts(doc, "renderer").first().unwrap_or(&Value::Null);
        let trail = match name(renderer) {
            "sprite" | "" => 0.,
            "spritetrail" | "ropetrail" => num(&renderer["length"], 0.1).clamp(0.001, 1.),
            _ => return Err("未知粒子渲染器".into()),
        };
        let emitters = parts(doc, "emitter");
        let emitter = emitters.first().ok_or("缺少粒子发射器")?;
        *missed += emitters.len() - 1;
        let sphere = match name(emitter) {
            "boxrandom" | "box" | "" => false,
            "sphererandom" | "sphere" => true,
            _ => return Err("不支持的粒子发射器".into()),
        };
        let material = doc["material"].as_str().ok_or("缺少粒子材质")?;
        let image = serde_json::json!({
            "image":material, "material":material, "origin":obj["origin"],
            "scale":obj["scale"],"size":[1,1],"angles":obj["angles"],
            "parallaxDepth":obj["parallaxDepth"]
        });
        let mut layer = self.layer(&image, canvas, parallax, missed)?;
        let p = &mut layer.params;
        let prefs = &obj["instanceoverride"];
        p.particle[0] = trail;
        p.particle[1] = num(&renderer["maxlength"], 600.);
        let mut life = [2., 2.];
        let mut sizes = [5., 25.];
        let mut alpha = [1., 1.];
        let mut v0 = [0., 0.];
        let mut v1 = [0., 0.];
        let mut rgb0 = [1.; 3];
        let mut rgb1 = [1.; 3];
        let mut gravity = [0., 0.];
        let mut fade = [0., 0.];
        let mut spin = [0.; 2];
        for init in parts(doc, "initializer") {
            match name(init) {
                "lifetimerandom" => life = pair(init),
                "sizerandom" => {
                    sizes = pair(init);
                    p.gust[3] = num(&init["exponent"], 1.).clamp(0.1, 8.);
                }
                "rotationrandom" => {
                    p.tumble = [
                        vecn(&init["min"], [0.; 3])[2],
                        vecn(&init["max"], [std::f32::consts::TAU; 3])[2],
                        1.,
                        0.,
                    ];
                }
                "turbulentvelocityrandom" => {
                    p.gust[..3].copy_from_slice(&[
                        num(&init["speedmin"], 0.),
                        num(&init["speedmax"], 0.),
                        num(&init["scale"], 1.).clamp(0.1, 10.),
                    ]);
                    p.tumble[3] = num(&init["offset"], 0.);
                }
                "mapsequencearoundcontrolpoint" | "mapsequencebetweencontrolpoints" => {
                    p.field[3] = if name(init).contains("around") {
                        1.
                    } else {
                        2.
                    };
                    p.field[2] = num(&init["count"], 1.).max(1.);
                }
                "alpharandom" => alpha = pair(init),
                "velocityrandom" => {
                    v0 = vecn(&init["min"], v0);
                    v1 = vecn(&init["max"], v0);
                }
                "colorrandom" => {
                    rgb0 = color(&init["min"]);
                    rgb1 = color(&init["max"]);
                }
                "angularvelocityrandom" => {
                    spin = [
                        vecn(&init["min"], [0.; 3])[2],
                        vecn(&init["max"], [0.; 3])[2],
                    ]
                }
                _ => *missed += 1,
            }
        }
        for op in parts(doc, "operator") {
            match name(op) {
                "movement" => gravity = vecn(&op["gravity"], gravity),
                "alphafade" => {
                    fade = [
                        num(&op["fadeintime"], 0.5),
                        1. - num(&op["fadeouttime"], 0.5),
                    ]
                }
                "angularmovement" => {
                    p.particle[2] = vecn(&op["force"], [0.; 3])[2];
                }
                "sizechange" => {
                    let slot = usize::from(p.resize[0][1] != 0.);
                    p.resize[slot] = [
                        num(&op["starttime"], 0.),
                        num(&op["endtime"], 1.),
                        num(&op["startvalue"], 1.),
                        num(&op["endvalue"], 1.),
                    ];
                }
                "colorchange" => {
                    let a = color(&op["startvalue"]);
                    let b = color(&op["endvalue"]);
                    p.start_rgb = [a[0], a[1], a[2], num(&op["starttime"], 0.)];
                    p.end_rgb = [b[0], b[1], b[2], num(&op["endtime"], 1.)];
                }
                "oscillatealpha" | "oscillateposition" | "oscillatesize" => {
                    let n = match name(op) {
                        "oscillatealpha" => 0,
                        "oscillateposition" => 1,
                        _ => 2,
                    };
                    let amplitude = vecn(&op["mask"], [1.; 3])[0];
                    p.osc[n] = [
                        num(&op["frequencymin"], 0.5),
                        num(&op["frequencymax"], 2.),
                        amplitude * num(&op["scalemin"], 0.),
                        amplitude * num(&op["scalemax"], 1.),
                    ];
                }
                "vortex" => {
                    p.field[0] =
                        num(&op["speedinner"], 1.) / num(&op["distanceouter"], 100.).max(1.)
                }
                "controlpointattract" => {
                    let origin = vecn(&op["origin"], [0.; 2]);
                    p.pull = [
                        origin[0],
                        origin[1],
                        num(&op["scale"], 1.),
                        num(&op["threshold"], 1000.),
                    ];
                }
                "turbulence" => p.field[1] = num(&op["scale"], 1.).clamp(0., 20.),
                _ => *missed += 1,
            }
        }
        let [cw, ch] = canvas;
        let [ox, oy] = vecn(&emitter["origin"], [0., 0.]);
        p.pose[0] += 2. * ox * p.pose[2];
        p.pose[1] += 2. * oy * p.pose[3];
        let [left, bottom] = vecn(&emitter["distancemin"], [0., 0.]);
        let [right, top] = vecn(&emitter["distancemax"], [256., 256.]);
        let [dx, dy] = vecn(&emitter["directions"], [1., 1.]);
        let speed = num(&prefs["speed"], 1.);
        let rgb = color(&prefs["colorn"]);
        p.tint = [rgb[0], rgb[1], rgb[2], num(&prefs["alpha"], 1.)];
        life = life.map(|n| (n * num(&prefs["lifetime"], 1.)).clamp(0.05, 180.));
        sizes = sizes.map(|n| (n * num(&prefs["size"], 1.)).clamp(0., cw.min(ch) * 0.5));
        let rate = num(&emitter["rate"], 10.) * num(&prefs["rate"], 1.) * num(&prefs["count"], 1.);
        let max = num(&doc["maxcount"], 1024.).clamp(0., 2048.) as u32;
        let count = ((rate * (life[0] + life[1]) * 0.5).ceil() as u32).min(max);
        // Bound both the number and combined projected area of sprites.
        let side = ((sizes[0] * sizes[0] + sizes[0] * sizes[1] + sizes[1] * sizes[1]) / 3.).sqrt();
        let area = (side * side * p.pose[2] * p.pose[3]).abs().max(0.000001);
        let count = count
            .min(self.sprites)
            .min((self.coverage / area).ceil() as u32);
        if count == 0 {
            return Err("发射器已关闭或超出粒子预算".into());
        }
        self.sprites -= count;
        self.coverage = (self.coverage - area * count as f32).max(0.);
        p.gust[0] *= speed;
        p.gust[1] *= speed;
        p.emitter = [left * dx, bottom * dy, right * dx, top * dy];
        p.drift = [v0[0], v0[1], v1[0], v1[1]].map(|v| v * speed);
        p.life = [life[0], life[1], sizes[0], sizes[1]];
        p.force = [gravity[0], gravity[1], fade[0], fade[1]];
        p.low = [rgb0[0], rgb0[1], rgb0[2], alpha[0]];
        p.high = [rgb1[0], rgb1[1], rgb1[2], alpha[1]];
        p.spin = [
            spin[0],
            spin[1],
            if sphere { 1. } else { 0. },
            num(&obj["id"], 1.),
        ];
        if material.contains("dust_motes") {
            p.tint[3] *= 0.32;
        }
        if material.contains("torch") || material.contains("wildfire") {
            p.tint[3] *= 0.48;
        }
        layer.instances = count;
        layer.animate = true;
        Ok(layer)
    }
}
