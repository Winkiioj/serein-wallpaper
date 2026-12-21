//! Read-only asset namespace for loose projects and the unencrypted PKGV format.
//! Entries are addressed in place. Package filenames never become output paths.
use crate::{
    Result,
    library::{Kind, within},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const JSON_LIMIT: u64 = 8 << 20;
pub const ASSET_LIMIT: u64 = 128 << 20;
pub fn key(name: &str) -> Result<String> {
    if name.is_empty() || name.len() > 2048 || name.contains([':', '\0']) {
        return Err("无效的项目资源路径".into());
    }
    let name = name.replace('\\', "/");
    let name = name.trim_start_matches("./");
    if name
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == ".." || s.ends_with(['.', ' ']))
    {
        return Err("项目路径越界".into());
    }
    Ok(name.to_owned())
}
fn word(reader: &mut impl Read) -> Result<u32> {
    let mut b = [0; 4];
    reader.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn string(reader: &mut impl Read) -> Result<String> {
    let count = word(reader)? as usize;
    if !(1..=2048).contains(&count) {
        return Err("包内文件名长度异常".into());
    }
    let mut bytes = vec![0; count];
    reader.read_exact(&mut bytes)?;
    Ok(String::from_utf8(bytes)?)
}
struct Package {
    file: File,
    entries: HashMap<String, (u64, u64)>,
}
impl Package {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut reader = BufReader::new(&file);
        let signature = string(&mut reader)?;
        if signature.len() != 8
            || !signature.starts_with("PKGV")
            || !signature[4..].bytes().all(|c| c.is_ascii_digit())
        {
            return Err("无法识别这个资源包，仅支持普通 PKGV 项目".into());
        }
        let count = word(&mut reader)?;
        if count > 65536 {
            return Err("项目文件数量超过上限".into());
        }
        let mut entries = HashMap::new();
        for _ in 0..count {
            let name = key(&string(&mut reader)?)?.to_lowercase();
            let offset = u64::from(word(&mut reader)?);
            let length = u64::from(word(&mut reader)?);
            if reader.stream_position()? > 16 << 20
                || entries.insert(name, (offset, length)).is_some()
            {
                return Err("资源包目录重复或过大".into());
            }
        }
        let base = reader.stream_position()?;
        for (pos, len) in entries.values_mut() {
            *pos += base;
            if *pos + *len > size {
                return Err("资源包内容不完整".into());
            }
        }
        Ok(Self { file, entries })
    }
    fn resource(&self, name: &str) -> Option<Resource<'_>> {
        let &(offset, length) = self.entries.get(&name.to_lowercase())?;
        Some(Resource {
            source: Source::Packed(&self.file, offset),
            length,
        })
    }
}

enum Source<'a> {
    Loose(PathBuf),
    Packed(&'a File, u64),
}
pub struct Resource<'a> {
    source: Source<'a>,
    pub length: u64,
}
impl Resource<'_> {
    pub fn path(&self) -> Option<&Path> {
        if let Source::Loose(path) = &self.source {
            Some(path)
        } else {
            None
        }
    }
    pub fn read(&self, offset: u64, count: u64, limit: u64) -> Result<Vec<u8>> {
        if count > limit || offset > self.length || count > self.length - offset {
            return Err("项目资源过大或读取范围越界".into());
        }
        let loose;
        let (mut f, base) = match &self.source {
            Source::Packed(f, pos) => (*f, *pos),
            Source::Loose(path) => {
                loose = File::open(path)?;
                (&loose, 0)
            }
        };
        f.seek(SeekFrom::Start(base + offset))?;
        let mut data = vec![0; count as usize];
        f.read_exact(&mut data)?;
        Ok(data)
    }
}

pub struct Project {
    root: PathBuf,
    pub entry: String,
    pub properties: Value,
    package: Option<Package>,
}
fn json(bytes: &[u8]) -> Result<Value> {
    Ok(serde_json::from_slice(
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes),
    )?)
}
fn loose(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err("项目文件过大".into());
    }
    Ok(bytes)
}
impl Project {
    pub fn open(manifest: &Path, kind: Kind) -> Result<Self> {
        if !manifest.ends_with("project.json") {
            return Err("请选择项目清单".into());
        }
        let root = manifest.parent().ok_or("缺少项目目录")?.to_owned();
        let manifest = within(&root, "project.json").ok_or("项目清单不可用")?;
        let mut meta = json(&loose(&manifest, JSON_LIMIT)?)?;
        let ty = meta["type"].as_str().unwrap_or("").to_ascii_lowercase();
        if !matches!(
            (kind, ty.as_str()),
            (Kind::Web, "web") | (Kind::Scene, "scene" | "")
        ) {
            return Err("项目类型已变更，请刷新壁纸库".into());
        }
        let default = if kind == Kind::Scene {
            "scene.json"
        } else {
            "index.html"
        };
        let name = meta["file"].as_str().unwrap_or(default);
        let mut entry = key(if name.is_empty() { default } else { name })?;
        let archive = if entry.to_lowercase().ends_with(".pkg") {
            std::mem::replace(&mut entry, default.to_owned())
        } else {
            "scene.pkg".into()
        };
        if kind == Kind::Web
            && !entry.to_lowercase().ends_with(".html")
            && !entry.to_lowercase().ends_with(".htm")
        {
            return Err("Web 项目入口必须是本机 HTML 文件".into());
        }
        let package = within(&root, &archive)
            .map(|p| Package::open(&p))
            .transpose()?;
        let properties = meta
            .pointer_mut("/general/properties")
            .map(Value::take)
            .unwrap_or_else(|| serde_json::json!({}));
        let project = Self {
            root,
            entry,
            properties,
            package,
        };
        if !project.exists(&project.entry) {
            return Err("项目缺少入口文件，请检查 Steam 下载是否完整".into());
        }
        Ok(project)
    }
    pub fn exists(&self, name: &str) -> bool {
        let Ok(name) = key(name) else { return false };
        self.package
            .as_ref()
            .is_some_and(|p| p.entries.contains_key(&name.to_lowercase()))
            || within(&self.root, &name).is_some()
    }
    pub fn read(&self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let r = self.resource(name)?;
        r.read(0, r.length, limit)
    }
    pub fn resource(&self, name: &str) -> Result<Resource<'_>> {
        let name = key(name)?;
        if let Some(pkg) = &self.package
            && let Some(resource) = pkg.resource(&name)
        {
            return Ok(resource);
        }
        let file = within(&self.root, &name).ok_or_else(|| format!("缺少项目资源 {name}"))?;
        let length = file.metadata()?.len();
        Ok(Resource {
            source: Source::Loose(file),
            length,
        })
    }
    pub fn json(&self, name: &str) -> Result<Value> {
        json(&self.read(name, JSON_LIMIT)?)
    }
}
#[cfg(test)]
pub mod tests {
    use super::*;
    use std::fs;
    pub fn package(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut bytes = b"\x08\0\0\0PKGV0023".to_vec();
        bytes.extend((entries.len() as u32).to_le_bytes());
        let mut offset = 0u32;
        for (name, data) in entries {
            bytes.extend((name.len() as u32).to_le_bytes());
            bytes.extend(name.as_bytes());
            bytes.extend(offset.to_le_bytes());
            bytes.extend((data.len() as u32).to_le_bytes());
            offset += data.len() as u32;
        }
        for (_, data) in entries {
            bytes.extend(*data);
        }
        bytes
    }
    #[test]
    fn bounded_package_and_paths() -> Result<()> {
        let path = std::env::temp_dir().join(format!("pkg-{}.test", std::process::id()));
        let mut bytes = package(&[("scene.json", b"{}"), ("Materials/A.tex", b"test")]);
        fs::write(&path, &bytes)?;
        {
            let pkg = Package::open(&path)?;
            let r = pkg.resource("materials/a.tex").unwrap();
            assert_eq!(r.read(0, 4, 4)?, b"test");
            assert_eq!(r.read(1, 2, 2)?, b"es");
            assert!(r.read(1, 4, 4).is_err());
            assert!(pkg.resource("scene.json").unwrap().read(0, 2, 1).is_err());
        }
        bytes.pop();
        fs::write(&path, bytes)?;
        assert!(Package::open(&path).is_err());
        fs::write(&path, package(&[("../bad", b"")]))?;
        assert!(Package::open(&path).is_err());
        fs::remove_file(path)?;
        for p in [
            "..\\a",
            "c:/a",
            "//server/a",
            "./../a",
            "CON:foo",
            "a/../b",
            "/a",
            ".. /b",
        ] {
            assert!(key(p).is_err());
        }
        Ok(())
    }
}
