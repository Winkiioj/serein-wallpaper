use crate::Result;
use std::{borrow::Cow, rc::Rc};
use windows::Win32::{
    Graphics::{Dxgi::Common::*, Imaging::*},
    System::Com::*,
};

pub(super) struct Pixels<'a> {
    pub width: u32,
    pub height: u32,
    pub format: DXGI_FORMAT,
    pub pitch: u32,
    pub bytes: Cow<'a, [u8]>,
    pub size: [u32; 2],
    pub sheet: Option<Rc<Sheet>>,
    pub uv: [f32; 2],
}

fn valid(w: u32, h: u32) -> bool {
    (1..=16384).contains(&w) && (1..=16384).contains(&h) && w * h <= 48 * 1024 * 1024
}

pub(super) fn wic(bytes: &[u8], max: u32) -> Result<Pixels<'static>> {
    // The memory backing IWICStream outlives every WIC object in this block.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let size = [w, h];
        if !valid(w, h) {
            return Err("图片分辨率超出上限".into());
        }
        let rgba = if w.max(h) > max {
            let scale = max as f32 / w.max(h) as f32;
            w = ((w as f32 * scale).round() as u32).max(1);
            h = ((h as f32 * scale).round() as u32).max(1);
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeLinear)?;
            WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &scaler)?
        } else {
            WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &frame)?
        };
        if w * h > 32 * 1024 * 1024 {
            return Err("解码后图像超出 128 MiB".into());
        }
        let mut bytes = vec![0; (w * h * 4) as usize];
        rgba.CopyPixels(std::ptr::null(), w * 4, &mut bytes)?;
        Ok(Pixels {
            width: w,
            height: h,
            format: DXGI_FORMAT_R8G8B8A8_UNORM,
            pitch: w * 4,
            bytes: bytes.into(),
            size,
            sheet: None,
            uv: [1.; 2],
        })
    }
}

fn encoded(b: &[u8]) -> bool {
    b.starts_with(b"\x89PNG")
        || b.starts_with(b"\xff\xd8\xff")
        || b.starts_with(b"GIF8")
        || b.starts_with(b"BM")
        || b.starts_with(b"RIFF")
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, tail) = self.0.split_at_checked(n).ok_or("纹理数据截断")?;
        self.0 = tail;
        Ok(part)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn scalar(&mut self) -> Result<f32> {
        let n = f32::from_bits(self.u32()?);
        if !n.is_finite() || n.abs() > 65536. {
            return Err("异常的序列帧参数".into());
        }
        Ok(n)
    }
}
struct Frame {
    end: f32,
    origin: [f32; 2],
    basis: [f32; 4],
}
pub(super) struct Sheet {
    frames: Vec<Frame>,
    duration: f32,
}
impl Sheet {
    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }
    pub fn sample(&self, t: f32) -> ([f32; 2], [f32; 4]) {
        let phase = t.rem_euclid(self.duration);
        let i = self.frames.partition_point(|frame| frame.end <= phase);
        let f = &self.frames[i.min(self.frames.len() - 1)];
        (f.origin, f.basis)
    }
}
// The frame table immediately follows the mip chain. Positions and the two
// (potentially rotated) axes are in original, unscaled atlas pixels.
fn attach_sheet(r: &mut Reader<'_>, pixels: &mut Pixels<'_>, tw: u32, th: u32) -> Result<()> {
    if !r.0.starts_with(b"TEXS") {
        return Ok(());
    }
    let v3 = match r.take(9)? {
        b"TEXS0002\0" => false,
        b"TEXS0003\0" => true,
        _ => return Err("未知的序列帧版本".into()),
    };
    let count = r.u32()?;
    if !(1..=8192).contains(&count) {
        return Err("序列帧数量无效".into());
    }
    if v3 {
        let (width, height) = (r.u32()?, r.u32()?);
        if valid(width, height) {
            pixels.size = [width, height];
        }
    }
    let (x, y) = (tw as f32, th as f32);
    let mut frames = Vec::with_capacity(count as usize);
    let mut duration = 0.;
    for _ in 0..count {
        if r.u32()? != 0 {
            return Err("暂不支持多页序列帧".into());
        }
        duration += r.scalar()?.clamp(0.001, 3600.);
        let origin = [r.scalar()? / x, r.scalar()? / y];
        let basis = [
            r.scalar()? / x,
            r.scalar()? / y,
            r.scalar()? / x,
            r.scalar()? / y,
        ];
        if frames.is_empty() && !v3 {
            pixels.size = [
                (basis[0] * x).hypot(basis[1] * y).round().max(1.) as u32,
                (basis[2] * x).hypot(basis[3] * y).round().max(1.) as u32,
            ];
        }
        frames.push(Frame {
            end: duration,
            origin,
            basis,
        });
    }
    pixels.sheet = Some(Rc::new(Sheet { frames, duration }));
    Ok(())
}
pub(super) fn decode(data: &[u8], max: u32) -> Result<Pixels<'_>> {
    if encoded(data) {
        return wic(data, max);
    }
    let mut r = Reader(data);
    if r.take(18)? != b"TEXV0005\0TEXI0001\0" {
        return Err("不支持的 TEX 头".into());
    }
    let format = r.u32()?;
    r.take(4)?;
    let (tw, th, iw, ih) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    r.take(4)?;
    let version = match r.take(9)? {
        b"TEXB0001\0" => 1,
        b"TEXB0002\0" => 2,
        b"TEXB0003\0" => 3,
        b"TEXB0004\0" => 4,
        _ => return Err("不支持的 TEXB 版本".into()),
    };
    let pages = r.u32()?;
    if pages == 0 || !valid(tw, th) {
        return Err("纹理尺寸或数量无效".into());
    }
    if version >= 3 {
        r.take(4)?;
    }
    if version == 4 && r.u32()? != 0 {
        return Err("暂不支持内嵌视频纹理".into());
    }
    let levels = r.u32()?;
    if !(1..=24).contains(&levels) {
        return Err("纹理层数无效".into());
    }
    let mut chosen = None;
    let mut selected = false;
    for level in 0..levels {
        let (w, h) = (r.u32()?, r.u32()?);
        if !valid(w, h) {
            return Err("纹理分辨率超出上限".into());
        }
        let (compression, raw) = if version >= 2 {
            (r.u32()?, r.u32()?)
        } else {
            (0, 0)
        };
        let n = r.u32()? as usize;
        let b = r.take(n)?;
        if !selected && (level == 0 || w.max(h) >= max) {
            chosen = Some((w, h, compression, raw, b));
        }
        if w.max(h) <= max {
            selected = true;
        }
    }
    let (w, h, compression, raw, b) = chosen.ok_or("空纹理")?;
    let b = match compression {
        0 => Cow::Borrowed(b),
        1 if raw > 0 && raw <= 128 << 20 => {
            let decoded = lz4_flex::block::decompress(b, raw as usize)?;
            if decoded.len() != raw as usize {
                return Err("纹理解压尺寸异常".into());
            }
            Cow::Owned(decoded)
        }
        _ => return Err("未知纹理压缩格式".into()),
    };
    if encoded(&b) {
        let mut px = wic(&b, max)?;
        if valid(iw, ih) {
            px.size = [iw, ih];
        }
        if pages == 1 {
            attach_sheet(&mut r, &mut px, tw, th)?;
        }
        return Ok(px);
    }
    let (fmt, block, unit) = match format {
        0 => (DXGI_FORMAT_R8G8B8A8_UNORM, 1, 4),
        1 | 2 => (DXGI_FORMAT_BC2_UNORM, 4, 16),
        4 => (DXGI_FORMAT_BC3_UNORM, 4, 16),
        7 => (DXGI_FORMAT_BC1_UNORM, 4, 8),
        8 => (DXGI_FORMAT_R8G8_UNORM, 1, 2),
        9 => (DXGI_FORMAT_R8_UNORM, 1, 1),
        _ => return Err("不支持的原始纹理格式".into()),
    };
    let pitch = w.div_ceil(block) * unit;
    if b.len() != (pitch * h.div_ceil(block)) as usize {
        return Err("纹理字节数不匹配".into());
    }
    let uv = if iw > 0 && ih > 0 && iw <= tw && ih <= th {
        [iw as f32 / tw as f32, ih as f32 / th as f32]
    } else {
        [1., 1.]
    };
    let mut px = Pixels {
        width: w,
        height: h,
        format: fmt,
        pitch,
        bytes: b,
        size: if valid(iw, ih) { [iw, ih] } else { [tw, th] },
        sheet: None,
        uv,
    };
    if pages == 1 {
        attach_sheet(&mut r, &mut px, tw, th)?;
    }
    Ok(px)
}

#[cfg(test)]
pub(super) fn fixture() -> Vec<u8> {
    let mut tex = b"TEXV0005\0TEXI0001\0".to_vec();
    for v in [7u32, 0, 4, 4, 4, 4, 0] {
        tex.extend(v.to_le_bytes());
    }
    tex.extend(b"TEXB0002\0");
    for v in [1u32, 1, 4, 4, 1, 8, 9] {
        tex.extend(v.to_le_bytes());
    }
    tex.extend([0x80, 0, 0xf8, 0, 0, 0, 0, 0, 0]);
    tex
}
#[test]
fn atlas_frame_durations_and_bounds() {
    let mut bytes = fixture();
    bytes.extend(b"TEXS0003\0");
    for n in [2_u32, 2, 4] {
        bytes.extend(n.to_le_bytes());
    }
    for x in [0.0, 2.0] {
        for n in [0_f32, 0.25, x, 0., 2., 0., 0., 4.] {
            bytes.extend(n.to_le_bytes());
        }
    }
    let p = decode(&bytes, 1440).unwrap();
    assert_eq!(p.size, [2, 4]);
    let sheet = p.sheet.unwrap();
    assert_eq!(sheet.sample(0.3), ([0.5, 0.], [0.5, 0., 0., 1.]));
    assert_eq!(sheet.sample(0.51), sheet.sample(0.));
    bytes.pop();
    assert!(decode(&bytes, 1440).is_err());
}
#[test]
fn compressed_tex_and_corruption() {
    let bytes = fixture();
    let t = decode(&bytes, 2048).unwrap();
    assert_eq!(t.format, DXGI_FORMAT_BC1_UNORM);
    assert_eq!(t.pitch, 8);
    for n in 0..bytes.len() {
        assert!(decode(&bytes[..n], 2048).is_err());
    }
}
