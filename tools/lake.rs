//! Offline artwork generator. Run from the project root with the path to ffmpeg.
use std::{
    f32::consts::TAU,
    io::Write,
    process::{Command, Stdio},
};
type Rgb = [f32; 3];
const W: usize = 1920;
const H: usize = 1080;
const SHORE: usize = 710;
const FRAMES: usize = 288;

fn lerp(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0., 1.);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}
fn hash(i: i32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x7feb352d);
    x = (x ^ (x >> 16)).wrapping_mul(0x846ca68b);
    ((x ^ (x >> 16)) as f32) / u32::MAX as f32
}
fn noise(x: f32) -> f32 {
    let i = x.floor() as i32;
    let t = x - i as f32;
    hash(i) + (hash(i + 1) - hash(i)) * t
}
fn ridge(x: f32, layer: usize) -> f32 {
    let s = x + layer as f32 * 2127.5;
    let edge = (x - 1150.).abs() / 1150.;
    let mut y = [445., 490., 546., 590., 650., 690.][layer]
        - edge * [100., 126., 174., 195., 145., 118.][layer];
    for k in 0..9 {
        let f = 2f32.powi(k);
        y -= (noise(s * f / 437.) - 0.5) * 210. / f.powf(0.86);
    }
    if layer >= 3 {
        y -= (noise(s * 0.22) * noise(s * 0.06) * noise(s * 0.83)) * ((layer - 2) as f32) * 13.;
    }
    y
}
fn landscape() -> Vec<Rgb> {
    let mut sky = vec![[0.; 3]; W * SHORE];
    let colors = [
        [151., 134., 181.],
        [115., 111., 164.],
        [78., 89., 144.],
        [46., 66., 118.],
        [24., 45., 91.],
        [12., 28., 61.],
    ];
    for i in 0..W {
        let x = i as f32;
        let peaks: [f32; 6] = std::array::from_fn(|layer| ridge(x, layer));
        for j in 0..SHORE {
            let y = j as f32;
            let d = (x - 1190.).hypot(y - 347.);
            let mut c = lerp([43., 64., 133.], [224., 148., 181.], y / 348.);
            c = lerp(c, [255., 199., 146.], (y - 300.) / 180.);
            c = lerp(c, [255., 182., 141.], (-d / 350.).exp() * 1.5);
            let cloud =
                noise(y / 15. + x / 280.) * noise(y / 5. + x / 240.) * noise(x / 310. + y / 47.);
            c = lerp(c, [255., 194., 178.], (cloud - 0.12).max(0.) * 0.72);
            c = lerp(c, [255., 224., 158.], (-d / 113.).exp() * 1.6);
            c = lerp(c, [255., 251., 210.], 69.6 - d);
            if hash((j * W + i) as i32) > 0.99948 && j < 255 {
                c = lerp(c, [255.; 3], (255. - y) / 355.);
            }
            for (l, &height) in peaks.iter().enumerate() {
                if y >= height {
                    let mist = (y - height) / (SHORE as f32 - height).max(1.);
                    c = lerp(
                        colors[l],
                        [194., 162., 192.],
                        mist * (0.58 - l as f32 * 0.096),
                    );
                    c = lerp(
                        c,
                        [255., 176., 137.],
                        (-d / 260.).exp() * (1.16 - l as f32 * 0.195),
                    );
                }
            }
            sky[j * W + i] = c;
        }
    }
    sky
}
fn main() {
    let mut ff = Command::new(std::env::args_os().nth(1).unwrap())
        .args([
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            "1920x1080",
            "-r",
            "24",
            "-i",
            "pipe:0",
            "-an",
            "-vcodec",
            "libx264",
            "-threads",
            "4",
            "-crf",
            "19",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "assets/dusk.mp4",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let sky = landscape();
    let mut frame = vec![0u8; W * H * 3];
    for (pix, c) in frame.chunks_exact_mut(3).zip(&sky) {
        pix.copy_from_slice(&c.map(|v| v as u8));
    }
    for n in 0..FRAMES {
        let phase = n as f32 * TAU / FRAMES as f32;
        for j in SHORE..H {
            let y = (j - SHORE) as f32;
            let t = y / (H - SHORE) as f32;
            let row = hash(j as i32) * TAU;
            let depth = (t * 43. + 1.).ln() * 25.;
            let r = depth - phase * 2. + row * 0.14;
            for i in 0..W {
                let x = i as f32;
                let wave = (r + x * 0.012 + 1.2 * (x * 0.003 + r * 0.4 + phase * 0.8).cos()).sin()
                    + 0.36 * (depth * 3. + x * 0.029 + phase * 3. + row).cos();
                let v = (y * 1.34 + wave * (3. + t * 17.)).max(0.) as usize;
                let u = (x + wave * t * 9.).clamp(0., (W - 1) as f32) as usize;
                let reflected = sky[(SHORE - 1 - v) * W + u];
                let c = lerp(reflected, [9., 39., 94.], 0.28 + t * 0.25 + wave * 0.055);
                let glint = (1. - (x - 1190. + wave * 38.).abs() / (36. + y * 0.48)).max(0.);
                let c = lerp(
                    c,
                    [255., 218., 156.],
                    glint * glint * (wave * 2.9 - 0.83).max(0.),
                );
                let p = (j * W + i) * 3;
                frame[p..p + 3].copy_from_slice(&c.map(|v| v as u8));
            }
        }
        ff.stdin.as_mut().unwrap().write_all(&frame).unwrap();
    }
    assert!(ff.wait().unwrap().success());
}
