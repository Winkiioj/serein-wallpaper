//! Generate the two original demo backgrounds as PPM files. No external assets.
use std::{f32::consts::PI, fs};
type Color = [f32; 3];
fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0., 1.))
}
fn rand(i: u32) -> f32 {
    let n = i.wrapping_mul(0xadb43fed);
    let n = (n ^ (n >> 16)).wrapping_mul(0x4521df3);
    (n ^ (n >> 16)) as f32 / u32::MAX as f32
}
fn noise(x: f32, offset: u32) -> f32 {
    let i = x.floor() as u32;
    let t = x.fract();
    rand(i + offset) * (1. - t) + rand(i + offset + 1) * t
}
fn ocean(x: f32, y: f32) -> Color {
    let h = (x - 0.62).hypot((y - 0.38) * 0.5625);
    let mut c = mix([24., 69., 116.], [130., 231., 216.], y * 1.7);
    c = mix(c, [235., 255., 227.], (-h * 8.).exp());
    let cloud =
        noise(y * 50. + x * x * 3., 83) * noise(y * 91. + x * 9., 231) * noise(x * 10., 312);
    c = mix(c, [211., 255., 250.], cloud * 0.54);
    c = mix(c, [253., 255., 221.], (0.061 - h) * 1900.);
    for l in 0..5 {
        let d = l as f32;
        let mut yy = 0.56 + d * 0.034 - (x - 0.55).abs() * (0.55 - d * 0.029);
        for k in 0..8 {
            let f = 2f32.powi(k);
            yy += (noise(x * f * 4.5, 41 * l + 200) - 0.5) * 0.21 / f.powf(0.87);
        }
        let ridge = mix([59., 142., 166.], [5., 31., 60.], d / 4.);
        if y > yy {
            c = mix(ridge, [109., 202., 199.], (y - yy) * (2.1 - d * 0.34));
        }
    }
    c
}
fn space(x: f32, y: f32) -> Color {
    let dx = x - 0.67;
    let dy = (y - 0.46) * 0.5625;
    let r = dx.hypot(dy);
    let mut c = mix([9., 12., 37.], [67., 46., 114.], x * 0.45 + y * 0.4);
    c = mix(c, [225., 136., 156.], (-8. * r).exp());
    let a = (0.25 * (x - 0.5) + y * 0.5625 - 0.26).abs();
    let mut nebula = 0.;
    for k in 1..8 {
        let scale = 2f32.powi(k);
        nebula += (noise(
            x * scale + 1.5 * (y * 7. + x * 5.).cos() + 4.,
            k as u32 * 773,
        ) * noise((a + 0.05 * x) * scale * 2., 1230 + k as u32))
            / scale.powf(0.48);
    }
    c = mix(c, [115., 86., 202.], nebula * (-a * 14.).exp() * 0.54);
    let dist = r - 0.123;
    if dist < 0. {
        let light = (1. + (dx * 0.83 + dy * 0.64) / 0.123).clamp(0., 1.);
        let band = noise((dy + 0.12 + dx * 0.27) * 340. + 50., 884);
        c = mix(
            [25., 20., 54.],
            [213., 121., 170.],
            (1. - light).powf(1.3) * (0.89 + 0.11 * band),
        );
        c = mix(c, [255., 201., 183.], (dist * 180.).exp() * (1. - light));
    }
    let rx = dx * 0.965 - dy * 0.262;
    let ry = dx * 0.262 + dy * 0.965;
    let ring = rx.hypot(ry * 6.4);
    if (ry >= 0. || dist > 0.) && (0.15..0.233).contains(&ring) {
        let opacity = (0.5 - 0.5 * ((ring - 0.15) / 0.083 * 2. * PI).cos())
            * (0.27 + noise(ring * 900., 35) * 0.47);
        c = mix(
            c,
            [247., 190., 228.],
            if (0.206..0.212).contains(&ring) {
                0.015
            } else {
                opacity
            },
        );
    }
    c
}
fn main() {
    let (w, h) = (1600usize, 900usize);
    let ppm = |name: &str, color: &dyn Fn(f32, f32) -> Color| {
        let mut pixels = format!("P6\n{w} {h}\n255\n").into_bytes();
        for j in 0..h {
            for i in 0..w {
                let x = i as f32 / w as f32;
                let y = j as f32 / h as f32;
                let mut c = color(x, y);
                let seed = (j * w + i) as u32;
                if name == "orbit"
                    && rand(seed) > 0.99925
                    && (x - 0.67).hypot((y - 0.46) * 0.5625) > 0.123
                {
                    c = mix(c, [235., 219., 255.], rand(seed + 171));
                }
                pixels.extend(c.map(|v| (v + rand(seed + 17) * 2. - 1.) as u8));
            }
        }
        fs::write(format!(".local/tmp/{name}.ppm"), pixels).unwrap();
    };
    ppm("orbit", &space);
    ppm("mask", &|_, y| {
        [255. * ((y - 0.666) * 14.).clamp(0., 1.); 3]
    });
    ppm("tide", &|x, y| {
        if y < 0.666 {
            ocean(x, y)
        } else {
            let depth = y - 0.666;
            let v = 0.666 - depth * (0.97 + 0.035 * (y * 240. + x * 22.).sin());
            let reflection = mix(ocean(x, v), [6., 63., 98.], 0.29 + depth * 0.65);
            mix(
                reflection,
                [223., 252., 217.],
                ((x - 0.62).abs() * -12.).exp() * depth * 0.83,
            )
        }
    });
}
