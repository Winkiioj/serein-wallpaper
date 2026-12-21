// The same rasterizer supplies the Windows executable, taskbar and panel.
const FRAME: [[f32; 2]; 8] = [
    [0.19, 0.04],
    [0.82, 0.04],
    [0.96, 0.18],
    [0.96, 0.82],
    [0.82, 0.96],
    [0.18, 0.96],
    [0.04, 0.82],
    [0.04, 0.19],
];
const BEAM: [[f32; 2]; 6] = [
    [0.18, 0.74],
    [0.50, 0.21],
    [0.68, 0.21],
    [0.39, 0.69],
    [0.80, 0.69],
    [0.72, 0.82],
];
const RAY: [[f32; 2]; 4] = [[0.62, 0.47], [0.79, 0.19], [0.87, 0.19], [0.70, 0.47]];

fn contains(x: f32, y: f32, points: &[[f32; 2]]) -> bool {
    let mut inside = false;
    let mut previous = points[points.len() - 1];
    for &point in points {
        if (point[1] > y) != (previous[1] > y) {
            let intercept =
                point[0] + (previous[0] - point[0]) * (y - point[1]) / (previous[1] - point[1]);
            inside ^= x < intercept;
        }
        previous = point;
    }
    inside
}

pub fn mark(side: usize) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(side * side * 4);
    for row in 0..side {
        for col in 0..side {
            let mut color = [0u32; 3];
            let mut covered = 0;
            for sub in 0..16 {
                let x = (col as f32 + ((sub % 4) as f32 + 0.5) / 4.) / side as f32;
                let y = (row as f32 + ((sub / 4) as f32 + 0.5) / 4.) / side as f32;
                if !contains(x, y, &FRAME) {
                    continue;
                }
                let rgb = if contains(x, y, &BEAM) {
                    [198, 253, 217]
                } else if contains(x, y, &RAY) {
                    [251, 211, 140]
                } else {
                    let shade = (x * (1. - y) * 35.) as u32;
                    [17 + shade / 4, 44 + shade, 39 + shade * 3 / 4]
                };
                for (sum, channel) in color.iter_mut().zip(rgb) {
                    *sum += channel;
                }
                covered += 1;
            }
            pixels.extend(color.map(|channel| (channel / covered.max(1)) as u8));
            pixels.push((covered * 255 / 16) as u8);
        }
    }
    pixels
}
