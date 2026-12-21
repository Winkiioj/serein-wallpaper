//! Some full-canvas TEXB0004 resources contain an MP4 instead of pixels.
//! Stream only the video payload, and return its layer key for GPU composition.
use super::{num, value, vecn, visible};
use crate::{
    Result,
    library::{self, Item},
    project::Project,
};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::Write,
    path::PathBuf,
};

fn movie(header: &[u8], available: u64) -> Option<(u64, u64)> {
    let field = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().unwrap());
    if header.len() < 103
        || !header.starts_with(b"TEXV0005\0TEXI0001\0")
        || &header[46..55] != b"TEXB0004\0"
        || field(22) & 32 == 0
        || field(55) != 1
        || field(67) != 1
        || field(79) != 0
        || &header[95..99] != b"ftyp"
    {
        return None;
    }
    let size = u64::from(field(87));
    if !(32..=512 << 20).contains(&size) || size + 91 > available {
        return None;
    }
    Some((91, size))
}
pub(super) fn background(
    item: &Item,
    project: &Project,
    doc: &serde_json::Value,
) -> Result<Option<(PathBuf, String)>> {
    let Some(layer) = doc["objects"].as_array().and_then(|arr| {
        arr.iter()
            .find(|o| o.get("image").is_some() && visible(o, project))
    }) else {
        return Ok(None);
    };
    let projection = &doc["general"]["orthogonalprojection"];
    let size = vecn(&layer["size"], [0.; 2]);
    let scale = vecn(&layer["scale"], [1.; 2]);
    if size[0] * scale[0] < num(&projection["width"], 1920.) * 0.9
        || size[1] * scale[1] < num(&projection["height"], 1080.) * 0.9
    {
        return Ok(None);
    }
    let Some(model) = value(&layer["image"])
        .as_str()
        .and_then(|p| project.json(p).ok())
    else {
        return Ok(None);
    };
    let Some(mat) = model["material"]
        .as_str()
        .and_then(|p| project.json(p).ok())
    else {
        return Ok(None);
    };
    let Some(name) = mat["passes"][0]["textures"][0].as_str() else {
        return Ok(None);
    };
    let key = format!(
        "materials/{}.tex",
        name.trim_start_matches("materials/")
            .trim_end_matches(".tex")
    );
    let Ok(resource) = project.resource(&key) else {
        return Ok(None);
    };
    if resource.length < 103 {
        return Ok(None);
    }
    let header = resource.read(0, 103, 103)?;
    let Some((offset, size)) = movie(&header, resource.length) else {
        return Ok(None);
    };
    let archive = item.path.with_file_name("scene.pkg");
    let source = resource.path().unwrap_or(&archive);
    let meta = fs::metadata(source)?;
    let mut hash = DefaultHasher::new();
    (source, meta.len(), meta.modified()?, &key, size).hash(&mut hash);
    let dir = library::home().join("data").join("video").join("embedded");
    fs::create_dir_all(&dir)?;
    let dest = dir.join(format!("{:016x}.mp4", hash.finish()));
    if let Ok(existing) = dest.metadata() {
        if existing.len() == size {
            return Ok(Some((dest, key)));
        }
        return Err("内嵌视频缓存大小不符，请清理 data/video/embedded".into());
    }
    let temp = dest.with_extension(format!("{}.part", std::process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let copy = || -> Result<()> {
        let mut done = 0;
        while done < size {
            let n = (size - done).min(1 << 20);
            file.write_all(&resource.read(offset + done, n, 1 << 20)?)?;
            done += n;
        }
        file.flush()?;
        drop(file);
        fs::rename(&temp, &dest)?;
        Ok(())
    };
    if let Err(e) = copy() {
        let _ = fs::remove_file(temp);
        return Err(e);
    }
    Ok(Some((dest, key)))
}
#[test]
fn mp4_bounds() {
    let mut header = [0u8; 103];
    header[..18].copy_from_slice(b"TEXV0005\0TEXI0001\0");
    header[46..55].copy_from_slice(b"TEXB0004\0");
    header[22] = 34;
    header[55] = 1;
    header[67] = 1;
    header[87] = 64;
    header[95..99].copy_from_slice(b"ftyp");
    assert_eq!(movie(&header, 155), Some((91, 64)));
    assert_eq!(movie(&header, 154), None);
    assert_eq!(movie(&header[..88], 155), None);
    header[79] = 1;
    assert_eq!(movie(&header, 155), None);
}
