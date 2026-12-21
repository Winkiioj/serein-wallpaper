use crate::{Result, win};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};
use windows::core::w;

pub fn home() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        if cfg!(test) {
            return PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        }
        let exe = env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        // Build outputs in this checkout share the same durable library.
        // A portable copy outside the checkout always uses its own data folder.
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        if [
            "target/debug",
            "target/release",
            "target/portable/release",
            "dist",
        ]
        .iter()
        .any(|p| repo.join(p) == dir)
            && repo.join("Cargo.toml").is_file()
            && repo.join("tools/steam").is_dir()
        {
            return repo.to_path_buf();
        }
        dir.to_owned()
    })
}

pub fn assets() -> PathBuf {
    let base = home();
    if base.ends_with("target/debug") || base.ends_with("target/release") {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets");
    }
    base.join("assets")
}

pub fn read<T: DeserializeOwned>(name: &str) -> Result<T> {
    Ok(serde_json::from_slice(&fs::read(
        home().join("data").join(name),
    )?)?)
}

pub fn save(name: &str, value: &impl Serialize) -> Result<()> {
    let dir = home().join("data");
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(tmp, dir.join(name))?;
    Ok(())
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Collection {
    pub imports: Vec<PathBuf>,
    pub folders: Vec<PathBuf>,
    pub stars: HashSet<PathBuf>,
    pub workshop_stars: BTreeMap<u64, crate::workshop::Entry>,
}

impl Collection {
    pub fn starred(&self, item: &Item) -> bool {
        self.stars.contains(&item.path)
            || crate::workshop::item_id(item)
                .is_some_and(|id| self.workshop_stars.contains_key(&id))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Image,
    Video,
    Scene,
    Web,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "静态",
            Self::Video => "视频",
            Self::Scene => "场景",
            Self::Web => "网页",
        }
    }
    pub fn project(self) -> bool {
        matches!(self, Self::Scene | Self::Web)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Stock,
    Windows,
    Local,
    Steam,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stock => "霁光精选",
            Self::Windows => "Windows",
            Self::Local => "本地文件",
            Self::Steam => "Wallpaper Engine",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub path: PathBuf,
    pub title: String,
    pub kind: Kind,
    pub source: Source,
    pub preview: Option<PathBuf>,
    #[serde(default)]
    pub still: Option<PathBuf>,
}

pub fn media(path: &Path) -> Option<Kind> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "png" | "bmp" => Some(Kind::Image),
        "mp4" | "m4v" | "mov" | "wmv" | "webm" | "mkv" | "avi" => Some(Kind::Video),
        _ => None,
    }
}

impl Item {
    pub fn local(path: PathBuf) -> Option<Self> {
        Some(Self {
            title: path.file_stem()?.to_string_lossy().into(),
            kind: media(&path)?,
            source: Source::Local,
            path,
            preview: None,
            still: None,
        })
    }

    fn stock(path: PathBuf, title: &str, source: Source) -> Option<Self> {
        let mut item = Self::local(path)?;
        item.title = title.to_owned();
        item.source = source;
        if source == Source::Stock {
            item.preview = Some(item.path.with_extension("jpg"));
        }
        Some(item)
    }
}

fn vdf_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('"');
            let key = fields.nth(1)?;
            let val = fields.nth(1)?;
            if key.eq_ignore_ascii_case("path") || key.parse::<u32>().is_ok() {
                let p = PathBuf::from(val.replace("\\\\", "\\"));
                if p.is_absolute() {
                    return Some(p);
                }
            }
            None
        })
        .collect()
}

pub fn libraries() -> Vec<PathBuf> {
    let mut roots = vec![];
    if let Some(steam) = win::reg_string(w!("Software\\Valve\\Steam"), w!("SteamPath")) {
        let p = PathBuf::from(steam.replace('/', "\\"));
        if let Ok(text) = fs::read_to_string(p.join("steamapps/libraryfolders.vdf")) {
            roots = vdf_paths(&text);
        }
        roots.push(p);
    }
    if let Some(base) = env::var_os("ProgramFiles(x86)") {
        roots.push(PathBuf::from(base).join("Steam"));
    }
    let mut seen = HashSet::new();
    roots.retain(|p| p.is_dir() && seen.insert(p.to_string_lossy().to_lowercase()));
    roots
}

// A Workshop manifest can refer only to files inside its own project.
pub fn within(base: &Path, entry: &str) -> Option<PathBuf> {
    let sub = Path::new(entry);
    if !sub
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        || entry.contains(':')
    {
        return None;
    }
    let file = base.join(sub);
    (file.is_file()
        && file
            .canonicalize()
            .ok()?
            .starts_with(base.canonicalize().ok()?))
    .then_some(file)
}

pub fn project(dir: &Path) -> Option<Item> {
    let json = dir.join("project.json");
    if fs::metadata(&json).ok()?.len() > 4 * 1024 * 1024 {
        return None;
    }
    let raw = fs::read_to_string(&json).ok()?;
    let m: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    let field = |name: &str| m.get(name).and_then(|v| v.as_str()).unwrap_or("").trim();
    let name = field("file");
    let file = within(dir, name);
    let ty = field("type").to_ascii_lowercase();
    let (path, kind) = match ty.as_str() {
        "scene" => (json, Kind::Scene),
        "" if name.eq_ignore_ascii_case("scene.json") || name.eq_ignore_ascii_case("scene.pkg") => {
            (json, Kind::Scene)
        }
        "web"
            if file.is_some()
                || dir.join("scene.pkg").is_file()
                || (name.is_empty() && dir.join("index.html").is_file()) =>
        {
            (json, Kind::Web)
        }
        "video" | "image" | "" => {
            let file = file?;
            let kind = media(&file)?;
            (file, kind)
        }
        _ => return None,
    };
    let title = if field("title").is_empty() {
        dir.file_name()?.to_string_lossy().into_owned()
    } else {
        field("title").chars().take(150).collect()
    };
    let still = if kind == Kind::Scene {
        // Unpacked editor projects often have a single original background.
        // Avoid all subdirectories (effect maps), symlinks and archive content.
        let folder = dir.join("materials");
        fs::read_dir(&folder)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if media(&p) != Some(Kind::Image)
                    || p.file_stem()?
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains("mask")
                {
                    return None;
                }
                let sub = p.strip_prefix(dir).ok()?.to_str()?;
                let file = within(dir, sub)?;
                Some((file.metadata().ok()?.len(), file))
            })
            .max_by_key(|entry| entry.0)
            .map(|entry| entry.1)
    } else {
        None
    };
    let preview = within(dir, field("preview"))
        .or_else(|| {
            ["preview.jpg", "preview.png", "preview.gif"]
                .iter()
                .find_map(|name| within(dir, name))
        })
        .or_else(|| still.clone());
    Some(Item {
        path,
        title,
        kind,
        source: Source::Steam,
        preview,
        still,
    })
}

fn project_roots(root: &Path) -> Vec<PathBuf> {
    [
        "steamapps/workshop/content/431960",
        "steamapps/common/wallpaper_engine/projects/myprojects",
        "steamapps/common/wallpaper_engine/projects/defaultprojects",
    ]
    .map(|p| root.join(p))
    .into()
}

fn scan_directory(root: &Path, items: &mut Vec<Item>) {
    if let Some(p) = project(root) {
        items.push(p);
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        if path.is_dir() {
            if let Some(p) = project(&path) {
                items.push(p);
            }
        } else if let Some(p) = Item::local(path) {
            items.push(p);
        }
    }
}

pub fn collect(store: &Collection) -> Vec<Item> {
    let mut items = Vec::new();
    if let Some(item) = Item::stock(assets().join("dusk.mp4"), "暮色浮光", Source::Stock) {
        items.push(item);
    }
    for folder in ["tide", "orbit"] {
        if let Some(mut demo) = project(&assets().join(folder)) {
            demo.source = Source::Stock;
            demo.still = None;
            items.push(demo);
        }
    }
    items.extend(store.imports.iter().cloned().filter_map(Item::local));
    let mut roots: Vec<_> = libraries().iter().flat_map(|p| project_roots(p)).collect();
    for root in &store.folders {
        if root.join("steamapps").is_dir() {
            roots.extend(project_roots(root));
        } else {
            roots.push(root.clone());
        }
    }
    let start = items.len();
    scan_directory(&crate::workshop::root().join("library"), &mut items);
    let owned: HashSet<_> = items[start..]
        .iter()
        .filter_map(crate::workshop::item_id)
        .collect();
    for root in roots {
        let first = items.len();
        scan_directory(&root, &mut items);
        if root.ends_with("steamapps/workshop/content/431960") {
            let mut end = first;
            for idx in first..items.len() {
                let id = crate::workshop::item_id(&items[idx]);
                if id.is_some_and(|id| owned.contains(&id)) {
                    continue;
                }
                items.swap(end, idx);
                end += 1;
            }
            items.truncate(end);
        }
    }
    items[start..].sort_by(|a, b| a.title.cmp(&b.title));
    let base =
        PathBuf::from(env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Web/Wallpaper");
    let names = [
        ("ThemeC/img29.jpg", "雪山映湖"),
        ("ThemeD/img32.jpg", "雾蓝折纸"),
        ("ThemeA/img22.jpg", "霞光"),
        ("ThemeB/img25.jpg", "光谱"),
        ("ThemeC/img31.jpg", "静谧"),
        ("ThemeD/img33.jpg", "绸缎"),
        ("ThemeA/img21.jpg", "月影"),
        ("ThemeC/img28.jpg", "远山"),
        ("ThemeD/img34.jpg", "浮雕"),
        ("ThemeB/img26.jpg", "轨迹"),
        ("Windows/img0.jpg", "绽放"),
    ];
    items.extend(
        names
            .iter()
            .filter_map(|(p, title)| Item::stock(base.join(p), title, Source::Windows)),
    );
    items.sort_by_key(|i| i.source == Source::Steam && i.kind.project());
    for item in &mut items {
        item.path = PathBuf::from(item.path.to_string_lossy().replace('/', "\\"));
    }
    let mut seen = HashSet::new();
    items.retain(|item| {
        item.path.is_file()
            && seen.insert(
                item.path
                    .to_string_lossy()
                    .replace('/', "\\")
                    .to_lowercase(),
            )
    });
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steam_libraries() {
        let paths = vdf_paths(
            "\"path\"\t\"D:\\\\My Games\\\\Steam\"\n\"1\" \"F:\\\\库\"\n\"431960\" \"1234\"",
        );
        assert_eq!(
            paths,
            vec![
                PathBuf::from("D:\\My Games\\Steam"),
                PathBuf::from("F:\\库")
            ]
        );
    }
    #[test]
    fn project_types_and_boundaries() {
        let root = env::temp_dir().join(format!("serein-test-{}", std::process::id()));
        let dir = root.join("42");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("雨.MP4"), []).unwrap();
        fs::write(root.join("other.mp4"), []).unwrap();
        let parse = |text: &str| {
            fs::write(dir.join("project.json"), text).unwrap();
            project(&dir).map(|p| p.kind)
        };
        assert_eq!(
            parse(r#"{"type":"Video","file":"雨.MP4"}"#),
            Some(Kind::Video)
        );
        assert_eq!(parse(r#"{"type":"video","file":"../other.mp4"}"#), None);
        assert_eq!(parse(r#"{"file":"scene.json"}"#), Some(Kind::Scene));
        assert_eq!(parse(r#"{"type":"application","file":"a.exe"}"#), None);
        assert_eq!(parse("{"), None);
        fs::write(dir.join("index.html"), []).unwrap();
        assert_eq!(
            parse(r#"{"type":"web","file":"index.html"}"#),
            Some(Kind::Web)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
