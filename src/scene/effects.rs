//! Common declarative 2D effects. Each effect owns its parameters and mask slot.
use super::{
    Loader,
    gpu::{Effect, FX_LIMIT, Params, Resources},
    num, value, vecn, visible,
};
use serde_json::Value;

impl Loader<'_> {
    pub(super) fn effects(
        &mut self,
        obj: &Value,
        aspect: f32,
        params: &mut Params,
        resources: &mut Resources,
        missed: &mut usize,
    ) -> ([f32; 2], bool) {
        let mut pointer = [0.; 2];
        let mut animate = false;
        let Some(effects) = obj["effects"].as_array() else {
            return (pointer, animate);
        };
        for effect in effects.iter().filter(|e| visible(e, self.project)).take(32) {
            let name = effect["file"]
                .as_str()
                .unwrap_or("")
                .rsplit('/')
                .nth(1)
                .unwrap_or("")
                .to_ascii_lowercase();
            let pass = &effect["passes"][0];
            let constants = &pass["constantshadervalues"];
            let setting = |key: &str, default: f32| {
                let v = &constants[key];
                num(
                    v["user"]
                        .as_str()
                        .and_then(|k| self.project.properties.get(k))
                        .unwrap_or(v),
                    default,
                )
            };
            let speed = setting("speed", 1.).clamp(-20., 20.);
            let strength = setting("strength", setting("amount", 1.)).clamp(-10., 10.);
            let direction = setting("direction", setting("scrolldirection", 0.));
            let center = vecn(&constants["center"], [0.5; 2]);
            let mut extra = [0.; 4];
            let (code, amount, rate, moving) = match name.as_str() {
                "depthparallax" => {
                    let scale = vecn(&constants["scale"], [1.; 2]);
                    pointer = scale.map(|v| v * setting("sens", 1.).clamp(-3., 3.) * 0.035);
                    continue;
                }
                "waterwaves" | "wave2" | "wave" => {
                    extra = [
                        direction.cos(),
                        direction.sin(),
                        setting("scale", 16.).clamp(0.1, 120.),
                        setting("exponent", 1.).clamp(0.2, 8.),
                    ];
                    (1, strength * 0.34, speed, true)
                }
                "waterripple" | "ripple" | "cursorripple" => {
                    let scale = setting("scale", setting("ripplescale", 1.)).clamp(0.1, 20.);
                    extra = [
                        center[0],
                        center[1],
                        48. * scale,
                        setting("ratio", 1.).clamp(0.2, 5.),
                    ];
                    (
                        2,
                        setting("ripplestrength", strength).clamp(0., 2.) * 0.042,
                        setting("animationspeed", speed) * 6.,
                        true,
                    )
                }
                "waterflow" | "distort" | "turbulence" | "shake" | "rotate3d" | "vhs" => {
                    extra = [direction, setting("phasescale", 1.).clamp(0.1, 12.), 0., 0.];
                    let scale = match name.as_str() {
                        "waterflow" => 0.018,
                        "vhs" => 0.006,
                        _ => 0.025,
                    };
                    (3, strength * scale, speed, true)
                }
                "foliagesway" | "sway" | "wind" | "wobble" => {
                    let ratio = (aspect * setting("ratio", 0.3)).clamp(0.05, 20.);
                    let amp = strength * strength * 0.005;
                    let (sin, cos) = direction.sin_cos();
                    extra = [
                        amp * (cos / ratio - sin * ratio),
                        amp * (sin / ratio + cos * ratio),
                        setting("scale", 0.05) * 256.,
                        setting("power", 1.).clamp(0.01, 2.),
                    ];
                    (
                        4,
                        setting("phase", 0.5),
                        setting("speeduv", 5.).clamp(-20., 20.),
                        true,
                    )
                }
                "scroll" => {
                    let [x, y] = vecn(&constants["direction"], [0., 0.]);
                    let repeat = vecn(&constants["repeat"], [1.; 2]);
                    extra = [
                        setting("speedx", x * 0.08),
                        setting("speedy", y * 0.08),
                        repeat[0],
                        repeat[1],
                    ];
                    (5, 1., speed, extra[0] != 0. || extra[1] != 0.)
                }
                "spin" | "rotate2dmask" => {
                    extra = [
                        center[0],
                        center[1],
                        setting("angle", 0.),
                        setting("ratio", 1.).clamp(0.1, 10.),
                    ];
                    if name == "spin" {
                        (6, 1., speed, true)
                    } else {
                        (
                            7,
                            setting("amount", 0.) + setting("noiseamount", 0.15) * 0.25,
                            setting("noisespeed", speed) * 6.,
                            true,
                        )
                    }
                }
                "pulse" | "flicker" | "breathe" => (8, strength * 0.18, speed, true),
                "opacity" => (9, setting("alpha", 1.).clamp(0., 1.), 0., false),
                "tint" => {
                    let c = &constants["color"];
                    let [r, g, b] = vecn(
                        c["user"]
                            .as_str()
                            .and_then(|k| self.project.properties.get(k))
                            .unwrap_or(c),
                        [1.; 3],
                    );
                    extra = [r, g, b, 0.];
                    (10, setting("alpha", 1.).clamp(0., 1.), 0., false)
                }
                "grayscale" => (11, strength.clamp(0., 1.), 0., false),
                "brightness" => (12, setting("brightness", 1.).clamp(0., 8.), 0., false),
                "shimmer" => {
                    let angle = setting(
                        "ui_editor_properties_direction",
                        std::f32::consts::FRAC_PI_2,
                    );
                    let grain = setting("ui_editor_properties_granularity", 1.).clamp(0.1, 16.);
                    let rgb = vecn(&constants["ui_editor_properties_color"], [1.; 3]);
                    // Store direction/spacing apart from color so every shimmer can keep its own mask.
                    extra = [
                        rgb[0],
                        rgb[1],
                        rgb[2],
                        setting("ui_editor_properties_offset", 0.),
                    ];
                    let mut entry = Effect::new(
                        13,
                        setting("ui_editor_properties_brightness", 1.).clamp(0., 5.),
                        setting("ui_editor_properties_speed", 1.),
                        extra,
                    );
                    entry.geometry = [
                        angle.sin() * grain,
                        -angle.cos() * grain,
                        grain * setting("ui_editor_properties_delay", 2.).clamp(1., 16.),
                        setting("ui_editor_properties_width", 1.),
                    ];
                    self.add_effect(pass, entry, params, resources, missed);
                    animate = true;
                    continue;
                }
                "godrays" | "shine" => {
                    extra = [
                        0.42,
                        0.07,
                        setting("noisescale", 4.).clamp(1., 16.),
                        setting("raythreshold", 0.45),
                    ];
                    (
                        14,
                        setting("noiseamount", 0.45).clamp(0., 1.) * 0.45,
                        setting("noisespeed", 0.16),
                        true,
                    )
                }
                "blur" | "blurprecise" | "bloom" => {
                    let t = vecn(&constants["scale"], [setting("radius", 2.); 2]);
                    extra = [
                        t[0].clamp(0., 14.) / obj_dimension(obj, self.limit, 0),
                        t[1].clamp(0., 14.) / obj_dimension(obj, self.limit, 1),
                        setting("threshold", 0.6),
                        0.,
                    ];
                    (
                        if name == "bloom" { 16 } else { 15 },
                        setting("opacity", 1.).clamp(0., 2.),
                        0.,
                        false,
                    )
                }
                "iris" => {
                    extra = [center[0], center[1], 0., 0.];
                    (17, 0.025, speed, true)
                }
                _ => {
                    *missed += 1;
                    continue;
                }
            };
            if self.add_effect(
                pass,
                Effect::new(code, amount, rate, extra),
                params,
                resources,
                missed,
            ) {
                animate |= moving;
            }
        }
        (pointer, animate)
    }

    fn add_effect(
        &mut self,
        pass: &Value,
        mut entry: Effect,
        params: &mut Params,
        resources: &mut Resources,
        missed: &mut usize,
    ) -> bool {
        let index = params.fx_count[0] as usize;
        if index >= FX_LIMIT {
            *missed += 1;
            return false;
        }
        if let Some(path) = pass["textures"].as_array().and_then(|textures| {
            textures
                .iter()
                .skip(1)
                .filter_map(Value::as_str)
                .find(|p| p.to_ascii_lowercase().contains("mask"))
        }) {
            let Ok(mask) = self.asset(path) else {
                *missed += 1;
                return false;
            };
            entry.mask = [mask.uv[0], mask.uv[1], 1., 0.];
            resources[index + 1] = Some(mask.view);
        }
        params.effects[index] = entry;
        params.fx_count[0] += 1.;
        true
    }
}
fn obj_dimension(obj: &Value, limit: u32, axis: usize) -> f32 {
    vecn(value(&obj["size"]), [limit as f32; 2])[axis].clamp(32., 8192.)
}
