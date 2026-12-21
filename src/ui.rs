mod online;
mod player;
mod preview;
use crate::{
    Result,
    library::{self, Collection, Item, Kind, Source},
    mark,
    service::{self, Session},
    win,
};
use cpui::{
    App, Appearance, Bitmap, Color, CursorIcon, FileDialog, Gradient, IconName as Icon, Locale,
    Options, Theme, Ui,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

const PAGE: usize = 12;
const THUMBNAIL: i32 = 320;
const STORE: &str = "library.json";
const APPEARANCE: &str = "appearance.json";
const SESSION_STATUS: &str = "session.json";

#[derive(Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Look {
    #[default]
    System,
    Light,
    Dark,
}

impl Look {
    fn appearance(self) -> Appearance {
        match self {
            Self::System => Appearance::System,
            Self::Light => Appearance::Light,
            Self::Dark => Appearance::Dark,
        }
    }
}

fn theme(light: bool) -> Theme {
    let base = if light { Theme::light() } else { Theme::dark() };
    let [
        background,
        surface,
        foreground,
        muted_foreground,
        border,
        accent,
        accent_foreground,
    ] = if light {
        [
            0xf1f3f2, 0xffffff, 0x172421, 0x52635d, 0xdce4e0, 0x176953, 0xffffff,
        ]
    } else {
        [
            0x101716, 0x17201e, 0xf0f7f3, 0xa0b4ab, 0x2c3a35, 0x90ebc7, 0x102c23,
        ]
    }
    .map(Color::hex);
    Theme {
        background,
        surface,
        foreground,
        muted_foreground,
        border,
        accent,
        accent_foreground,
        muted: border,
        border_strong: muted_foreground,
        accent_hover: accent,
        accent_active: accent,
        radius: 8.,
        radius_sm: 5.,
        control_height: 34.,
        control_height_lg: 42.,
        ring: accent.alpha(0.55),
        ..base
    }
}
fn pager(ui: &mut Ui, page: usize, pages: usize, jump: &mut String) -> Option<usize> {
    let muted = ui.theme().muted_foreground;
    if pages <= 1 {
        return None;
    }
    let mut next = None;
    ui.row().items_center().gap(4).children(|ui| {
        if ui
            .button("上一页")
            .small()
            .ghost()
            .icon_only()
            .tooltip("上一页")
            .icon(Icon::ChevronLeft)
            .disabled(page == 1)
            .clicked()
        {
            next = Some(page - 1);
        }
        let start = page.saturating_sub(1).min(pages.saturating_sub(2)).max(1);
        let end = (start + 2).min(pages);
        let page_button = |ui: &mut Ui, n: usize| {
            let button = ui.button(n.to_string()).small();
            if page == n {
                button.primary().clicked()
            } else {
                button.ghost().clicked()
            }
        };
        if start > 1 && page_button(ui, 1) {
            next = Some(1);
        }
        if start > 2 {
            ui.text("…").text_color(muted);
        }
        for number in start..=end {
            if page_button(ui, number) {
                next = Some(number);
            }
        }
        if end + 1 < pages {
            ui.text("…").text_color(muted);
        }
        if end < pages && page_button(ui, pages) {
            next = Some(pages);
        }
        if ui
            .button("下一页")
            .small()
            .ghost()
            .icon_only()
            .tooltip("下一页")
            .icon(Icon::ChevronRight)
            .disabled(page >= pages)
            .clicked()
        {
            next = Some(page + 1);
        }
    });
    ui.row().items_center().gap(6).children(|ui| {
        let enter = ui.text_input(jump).placeholder("页码").w(62.).submitted();
        let go = ui.button("跳转").small().ghost().clicked();
        if enter || go {
            match jump_page(jump, pages) {
                Some(value) => {
                    next = Some(value);
                    jump.clear();
                }
                None => {
                    ui.toast(format!("请输入 1 到 {pages} 之间的页码")).danger();
                }
            }
        }
    });
    next.filter(|&value| value != page)
}
fn jump_page(value: &str, pages: usize) -> Option<usize> {
    value
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|page| (1..=pages).contains(page))
}

fn watch_session(ui: &Ui) -> (Sender<()>, Receiver<()>) {
    let (end, stop) = mpsc::channel::<()>();
    let (signal, update) = mpsc::sync_channel(1);
    let waker = ui.waker();
    let path = library::home().join("data").join(SESSION_STATUS);
    std::thread::spawn(move || {
        let stamp = || {
            std::fs::metadata(&path)
                .ok()
                .and_then(|info| Some((info.modified().ok()?, info.len())))
        };
        let mut last = stamp();
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            stop.recv_timeout(Duration::from_millis(950))
        {
            let modified = stamp();
            if modified != last {
                last = modified;
                if signal.try_send(()).is_ok() {
                    waker.wake();
                }
            }
        }
    });
    (end, update)
}
fn logo() -> Bitmap {
    Bitmap::from_rgba(96, 96, mark::mark(96)).unwrap()
}

pub fn run() -> Result<()> {
    use windows::{
        Win32::{
            Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::CreateMutexW,
        },
        core::w,
    };
    unsafe {
        let _guard = CreateMutexW(None, false, w!("Local\\Serein.Wallpaper.Panel.1"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
    }
    let panel = Panel::new();
    let options = Options::new(service::TITLE)
        .size(1100, 748)
        .min_size(800, 540)
        .centered()
        .appearance(panel.look.appearance())
        .themes(theme(true), theme(false))
        .locale(Locale::zh_cn())
        .icon(logo());
    cpui::run(options, panel)?;
    Ok(())
}

#[derive(PartialEq, Eq, Copy, Clone, Hash)]
enum Page {
    All,
    Starred,
    Local,
    Steam,
    Settings,
}
impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::All => "壁纸库",
            Self::Starred => "我的收藏",
            Self::Local => "本地导入",
            Self::Steam => "Steam 创意工坊",
            Self::Settings => "设置",
        }
    }
    fn icon(self) -> Icon {
        match self {
            Self::All => Icon::Image,
            Self::Starred => Icon::Heart,
            Self::Local => Icon::Folder,
            Self::Steam => Icon::Package,
            Self::Settings => Icon::Settings,
        }
    }
}

type PreviewKey = (PathBuf, i32);
struct Previews {
    cache: HashMap<PreviewKey, Option<Bitmap>>,
    jobs: mpsc::SyncSender<(PreviewKey, cpui::Waker)>,
    order: std::collections::VecDeque<PreviewKey>,
    failed: HashMap<PreviewKey, Instant>,
    done: Receiver<(PreviewKey, Option<Bitmap>)>,
}
impl Previews {
    fn new() -> Self {
        let (jobs, rx) = mpsc::sync_channel::<(PreviewKey, cpui::Waker)>(18);
        let (tx, done) = mpsc::channel();
        std::thread::spawn(move || {
            let _apartment = win::Apartment::new().ok();
            for (key, waker) in rx {
                let image = if key.1 == 1600 || key.0.extension().is_some_and(|s| s == "img") {
                    crate::scene::preview(&key.0, key.1 as u32)
                } else {
                    win::thumbnail(&key.0, key.1)
                };
                if tx.send((key, image)).is_err() {
                    break;
                }
                waker.wake();
            }
        });
        Self {
            cache: HashMap::new(),
            order: Default::default(),
            failed: HashMap::new(),
            jobs,
            done,
        }
    }
    fn get(&mut self, ui: &Ui, item: &Item, size: i32) -> Option<Bitmap> {
        if item.preview.is_none() && item.kind.project() {
            return None;
        }
        let key = (item.preview.as_ref().unwrap_or(&item.path).clone(), size);
        self.request(ui, key)
    }
    fn request(&mut self, ui: &Ui, key: PreviewKey) -> Option<Bitmap> {
        if let Some(value) = self.cache.get(&key) {
            if value.is_some()
                || self
                    .failed
                    .get(&key)
                    .is_none_or(|at| at.elapsed() < Duration::from_secs(8))
            {
                return value.clone();
            }
            self.cache.remove(&key);
            self.failed.remove(&key);
            self.order.retain(|old| *old != key);
        }
        // A workshop cover only becomes readable after the helper publishes it atomically.
        if key.0.extension().is_some_and(|ext| ext == "img") && !key.0.is_file() {
            return None;
        }
        if self.jobs.try_send((key.clone(), ui.waker())).is_err() {
            return None;
        }
        if key.1 > THUMBNAIL {
            self.release_preview_image();
        }
        while self.order.len() >= 27 {
            if let Some(old) = self.order.pop_front() {
                self.cache.remove(&old);
                self.failed.remove(&old);
            }
        }
        self.order.push_back(key.clone());
        self.cache.insert(key, None);
        None
    }
    fn release_preview_image(&mut self) {
        self.cache.retain(|(_, size), _| *size <= THUMBNAIL);
        self.order.retain(|(_, size)| *size <= THUMBNAIL);
        self.failed.retain(|(_, size), _| *size <= THUMBNAIL);
    }
    fn release_workshop_covers(&mut self) {
        let keep = |(file, _): &PreviewKey| file.extension().is_none_or(|ext| ext != "img");
        self.cache.retain(|key, _| keep(key));
        self.failed.retain(|key, _| keep(key));
        self.order.retain(keep);
    }
    fn retry_file(&mut self, path: &std::path::Path) {
        self.failed.retain(|(file, _), _| file != path);
        self.cache
            .retain(|(file, _), bitmap| file != path || bitmap.is_some());
        self.order.retain(|key| self.cache.contains_key(key));
    }
    fn update(&mut self) {
        for (k, image) in self.done.try_iter() {
            if let Some(slot) = self.cache.get_mut(&k) {
                if image.is_none() {
                    self.failed.insert(k, Instant::now());
                }
                *slot = image;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum GalleryEntry {
    Local(usize),
    Workshop(u64),
}

struct Panel {
    cover_cache_usage: Option<String>,
    clone_mismatch: Option<crate::display::CloneMismatch>,
    store: Collection,
    items: Vec<Item>,
    selection: usize,
    page: Page,
    filter: u8,
    query: String,
    offset: usize,
    jump: String,
    session: Session,
    autorun: bool,
    previews: Previews,
    logo: Bitmap,
    look: Look,
    watcher: Option<(Sender<()>, Receiver<()>)>,

    scanning: Option<Receiver<Vec<Item>>>,
    initialized: bool,
    select_after: Option<PathBuf>,
    workshop: online::Workshop,
    web_consent: Option<Item>,
    preview: Option<preview::Preview>,
}
impl Panel {
    fn new() -> Self {
        let store = library::read::<Collection>(STORE).unwrap_or_default();
        let session = Session::load();
        let select_after = session.current.as_ref().map(|i| i.path.clone());
        Self {
            cover_cache_usage: None,
            clone_mismatch: None,
            store,
            items: vec![],
            selection: 0,
            page: Page::All,
            filter: 0,
            query: String::new(),
            offset: 0,
            jump: String::new(),
            session,
            autorun: win::autorun(),
            previews: Previews::new(),
            logo: logo(),
            look: library::read(APPEARANCE).unwrap_or_default(),
            watcher: None,

            scanning: None,
            initialized: false,
            select_after,
            workshop: online::Workshop::default(),
            web_consent: None,
            preview: None,
        }
    }
    fn scan(&mut self, ui: &Ui) {
        let (tx, rx) = mpsc::channel();
        let waker = ui.waker();
        let store = self.store.clone();
        self.scanning = Some(rx);
        self.previews.cache.clear();
        std::thread::spawn(move || {
            let _ = tx.send(library::collect(&store));
            waker.wake();
        });
    }
    fn save(&self, ui: &mut Ui) {
        if let Err(e) = library::save(STORE, &self.store) {
            ui.toast(format!("无法保存壁纸库 · {e}")).danger();
        }
    }
    fn change_page(&mut self, page: Page) {
        if self.page == Page::Steam && page != Page::Steam {
            self.workshop.leave();
        }
        self.page = page;
        self.cover_cache_usage = None;
        if page == Page::Settings {
            self.clone_mismatch = crate::display::clone_mismatch();
        }
        self.offset = 0;
        self.jump.clear();
        self.filter = 0;
        self.query.clear();
    }
    fn action(&mut self, ui: &mut Ui, cmd: usize) {
        let selected = if cmd == service::APPLY {
            self.items.get(self.selection)
        } else {
            None
        };
        let result = service::send(cmd, selected);
        self.report(ui, cmd, result);
    }
    fn report(&mut self, ui: &mut Ui, cmd: usize, result: Result<Session>) {
        match result {
            Ok(session) => {
                if !session.error.is_empty() {
                    ui.toast(&session.error).danger();
                } else if cmd == service::APPLY {
                    ui.toast(if session.note.is_empty() {
                        "壁纸已应用"
                    } else {
                        &session.note
                    })
                    .success();
                }
                self.session = session;
            }
            Err(e) => {
                ui.toast(e).danger();
            }
        }
    }
    fn add(&mut self, ui: &mut Ui, files: Vec<PathBuf>) {
        let mut added = None;
        let mut folder = false;
        for p in files {
            if p.ends_with("project.json")
                && p.is_file()
                && let Some(parent) = p.parent()
            {
                folder = true;
                added = Some(p.clone());
                if !self.store.folders.contains(&parent.to_owned()) {
                    self.store.folders.push(parent.to_owned());
                }
            } else if p.is_dir() {
                folder = true;
                if !self.store.folders.contains(&p) {
                    self.store.folders.push(p);
                }
            } else if library::media(&p).is_some() && p.is_file() {
                self.store.imports.retain(|f| *f != p);
                self.store.imports.insert(0, p.clone());
                added = Some(p);
            }
        }
        if added.is_some() || folder {
            self.select_after = added;
            self.save(ui);
            self.change_page(if folder { Page::All } else { Page::Local });
            self.scan(ui);
        } else {
            ui.toast("请选择图片、视频、project.json 或壁纸文件夹。")
                .warning();
        }
    }

    fn filtered(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter_map(|(n, i)| {
                let group = match self.page {
                    Page::All => true,
                    Page::Starred => self.store.starred(i),
                    Page::Steam => i.source == Source::Steam,
                    Page::Local => i.source == Source::Local,
                    Page::Settings => false,
                };
                let kind = self.matches_kind(Some(i.kind));
                (group && kind && (q.is_empty() || i.title.to_lowercase().contains(&q)))
                    .then_some(n)
            })
            .collect()
    }
    fn matches_kind(&self, kind: Option<Kind>) -> bool {
        match self.filter {
            1 => kind == Some(Kind::Image),
            2 => kind == Some(Kind::Video),
            3 => kind == Some(Kind::Scene),
            4 => kind == Some(Kind::Web),
            _ => true,
        }
    }
    fn gallery_entries(&self) -> Vec<GalleryEntry> {
        let mut list: Vec<_> = self
            .filtered()
            .into_iter()
            .map(GalleryEntry::Local)
            .collect();
        if self.page == Page::Starred && !self.store.workshop_stars.is_empty() {
            let installed: std::collections::HashSet<_> = self
                .items
                .iter()
                .filter_map(crate::workshop::item_id)
                .collect();
            let q = self.query.trim().to_lowercase();
            list.extend(
                self.store
                    .workshop_stars
                    .values()
                    .rev()
                    .filter_map(|entry| {
                        (!installed.contains(&entry.id)
                            && self.matches_kind(entry.media_kind())
                            && (q.is_empty() || entry.title.to_lowercase().contains(&q)))
                        .then_some(GalleryEntry::Workshop(entry.id))
                    }),
            );
        }
        list
    }
    fn navigation(&mut self, ui: &mut Ui) {
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .h(61)
            .px(24)
            .gap(10)
            .items_center()
            .bg(theme.surface)
            .children(|ui| {
                ui.image(&self.logo).size(35, 35);
                ui.text("霁光").font_bold().text_size(20);
                ui.row().w(18);
                for (page, label) in [
                    (Page::All, "壁纸库"),
                    (Page::Starred, "收藏"),
                    (Page::Local, "本地"),
                    (Page::Steam, "Steam 工坊"),
                ] {
                    let active = page == self.page;
                    let button = ui.button(label).icon(page.icon());
                    let response = if active {
                        button.primary().response()
                    } else {
                        button.ghost().response()
                    };
                    if response.clicked() {
                        self.change_page(page);
                    }
                }
                ui.spacer();
                let settings = ui.button("设置").icon(Icon::Settings);
                if if self.page == Page::Settings {
                    settings.primary().clicked()
                } else {
                    settings.ghost().clicked()
                } {
                    self.change_page(Page::Settings);
                }
            });
        ui.row().w_fill().h(1).bg(theme.border);
    }

    fn playback_bar(&mut self, ui: &mut Ui) {
        let theme = ui.theme();
        ui.row().w_fill().h(1).bg(theme.border);
        ui.row()
            .w_fill()
            .h(45)
            .px(24)
            .gap(10)
            .items_center()
            .bg(theme.surface)
            .children(|ui| {
                let playing = self.session.dynamic();
                let paused = self.session.manual || self.session.suspended;
                ui.row().size(7, 7).rounded(4).bg(if playing && !paused {
                    theme.accent
                } else {
                    theme.muted_foreground
                });
                ui.text(if paused {
                    "已暂停"
                } else if playing {
                    "播放中"
                } else {
                    "静态桌面"
                })
                .text_size(12)
                .text_color(theme.muted_foreground);
                if let Some(item) = &self.session.current {
                    ui.text(&item.title)
                        .w(196)
                        .truncate()
                        .font_medium()
                        .text_size(13);
                }
                ui.spacer();
                if self.session.display_count > 1 {
                    let displays = if self.session.covered_displays > 0 && !paused {
                        format!(
                            "{} / {} 屏暂停",
                            self.session.covered_displays, self.session.display_count
                        )
                    } else {
                        format!("{} 屏", self.session.display_count)
                    };
                    ui.text(displays)
                        .text_size(12)
                        .text_color(theme.muted_foreground);
                }
                if !self.session.note.is_empty() {
                    ui.text(&self.session.note)
                        .w(164)
                        .truncate()
                        .text_size(12)
                        .text_color(theme.muted_foreground);
                }
                if playing {
                    let (label, icon) = if self.session.manual {
                        ("继续", Icon::Play)
                    } else {
                        ("暂停", Icon::Pause)
                    };
                    if ui.button(label).small().ghost().icon(icon).clicked() {
                        self.action(ui, service::TOGGLE);
                    }
                    if ui.button("停止").small().ghost().icon(Icon::Stop).clicked() {
                        self.action(ui, service::STOP);
                    }
                }
            });
    }

    fn top(&mut self, ui: &mut Ui, w: f32) {
        ui.row()
            .w_fill()
            .h(42)
            .items_center()
            .gap(12)
            .children(|ui| {
                if self.page != Page::Steam {
                    ui.text(self.page.label()).text_size(25).font_bold();
                }
                ui.spacer();
                if self.page == Page::Settings {
                    return;
                }
                if ui
                    .text_input(&mut self.query)
                    .icon(Icon::Search)
                    .placeholder(if self.page == Page::Steam {
                        "搜索本机项目"
                    } else {
                        "搜索壁纸"
                    })
                    .clearable()
                    .w((w * 0.28).clamp(148., 242.))
                    .changed()
                {
                    self.offset = 0;
                }
                if ui.button("导入壁纸").primary().icon(Icon::Plus).clicked() {
                    ui.show_file_dialog(
                        "media",
                        FileDialog::open_files().title("导入壁纸").filter(
                            "图片、视频和项目清单",
                            &[
                                "jpg", "jpeg", "png", "bmp", "mp4", "m4v", "mov", "wmv", "mkv",
                                "avi", "webm", "json",
                            ],
                        ),
                    );
                }
            });
    }

    fn strip(&mut self, ui: &mut Ui, total: usize) {
        let palette = ui.theme();
        ui.row()
            .w_fill()
            .h(38)
            .gap(6)
            .items_center()
            .children(|ui| {
                for (index, title) in ["全部", "静态", "视频", "场景", "网页"].iter().enumerate()
                {
                    let active = self.filter == index as u8;
                    let (_, r) = ui
                        .row()
                        .h(32)
                        .px(15)
                        .center()
                        .rounded(8)
                        .bg(if active {
                            palette.accent.alpha(0.15)
                        } else {
                            palette.background
                        })
                        .hover(|s| {
                            s.bg(if active {
                                palette.accent.alpha(0.15)
                            } else {
                                palette.border
                            })
                        })
                        .children_with_response(|ui| {
                            ui.text(title).font_medium().text_color(if active {
                                palette.accent
                            } else {
                                palette.muted_foreground
                            });
                        });
                    if r.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if r.clicked() {
                        self.filter = index as u8;
                        self.offset = 0;
                    }
                }
                ui.spacer();
                ui.text(if self.scanning.is_some() {
                    "正在读取…".to_owned()
                } else {
                    format!("{total} 张壁纸")
                })
                .text_color(palette.muted_foreground)
                .text_size(13);
                if ui
                    .button("刷新")
                    .icon_only()
                    .icon(Icon::Refresh)
                    .ghost()
                    .tooltip("重新扫描壁纸库")
                    .clicked()
                {
                    self.scan(ui);
                }
            });
    }

    fn tile(&mut self, ui: &mut Ui, index: usize, w: f32) {
        let palette = ui.theme();
        let item = &self.items[index];
        let h = (w * 9. / 16.).round();
        let pic = self.previews.get(ui, item, THUMBNAIL);
        let selected = index == self.selection;
        let (_, card) = ui.column().w(w).gap(8).children_with_response(|ui| {
            ui.stack()
                .size(w, h)
                .rounded(12)
                .bg(if selected {
                    palette.accent
                } else {
                    palette.border
                })
                .p(if selected { 2 } else { 0 })
                .items_center()
                .children(|ui| {
                    let border = if selected { 4. } else { 0. };
                    ui.stack()
                        .size(w - border, h - border)
                        .rounded(if selected { 10 } else { 12 })
                        .overflow_hidden()
                        .items_center()
                        .children(|ui| {
                            artwork(ui, pic.as_ref(), w - border, h - border);
                            ui.row().fill().p(10).items_start().children(|ui| {
                                if item.kind != Kind::Image {
                                    tag(ui, item.kind, false);
                                }
                                ui.spacer();
                                if selected {
                                    ui.row()
                                        .size(22, 22)
                                        .center()
                                        .rounded(11)
                                        .bg(palette.accent)
                                        .children(|ui| {
                                            ui.icon(Icon::Check)
                                                .size(14)
                                                .text_color(palette.accent_foreground);
                                        });
                                }
                            });
                        });
                });
            ui.row()
                .w_fill()
                .px(2)
                .gap(6)
                .items_center()
                .children(|ui| {
                    ui.text(&item.title)
                        .font_medium()
                        .w_fill()
                        .truncate()
                        .text_color(if selected {
                            palette.accent
                        } else {
                            palette.foreground
                        });
                    if self.store.starred(item) {
                        ui.icon(Icon::Heart)
                            .size(14)
                            .text_color(Color::hex(0xff849c));
                    }
                });
        });
        if card.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if card.clicked() {
            self.selection = index;
            self.open_preview(ui, preview::Preview::local(self.items[index].clone()));
        }
    }

    fn gallery(&mut self, ui: &mut Ui, width: f32) {
        let palette = ui.theme();
        let list = self.gallery_entries();
        if self.offset >= list.len() {
            self.offset = list.len().saturating_sub(1) / PAGE * PAGE;
        }
        if !list.is_empty()
            && let page = &list[self.offset..(self.offset + PAGE).min(list.len())]
            && !page.contains(&GalleryEntry::Local(self.selection))
            && let Some(GalleryEntry::Local(first)) = page.first()
        {
            self.selection = *first;
        }
        self.strip(ui, list.len());
        if self.page == Page::Steam {
            ui.row().items_center().w_fill().gap(10).children(|ui| {
                ui.text("霁光下载和已导入的工坊项目")
                    .text_color(palette.muted_foreground)
                    .text_size(13)
                    .w_fill()
                    .truncate();
                if ui
                    .button("添加目录")
                    .icon(Icon::FolderPlus)
                    .small()
                    .clicked()
                {
                    folder_dialog(ui);
                }
                if ui
                    .button("工坊官网")
                    .icon(Icon::ExternalLink)
                    .small()
                    .clicked()
                {
                    open_workshop();
                }
            });
        }
        if list.is_empty() {
            ui.column().fill().gap(12).center().children(|ui| {
                ui.icon(self.page.icon())
                    .size(36)
                    .text_color(palette.muted_foreground);
                let hint = if self.scanning.is_some() {
                    "正在读取壁纸库…"
                } else if !self.query.is_empty() || self.filter != 0 {
                    "没有符合条件的壁纸"
                } else {
                    match self.page {
                        Page::Starred => "在预览中收藏工坊候选或常用壁纸",
                        Page::Steam => "暂无本机工坊项目，可在线下载或添加项目目录",
                        _ => "拖入图片、视频或文件夹，开始使用",
                    }
                };
                ui.text(hint).text_color(palette.muted_foreground);
            });
            return;
        }
        let cols = if width >= 960. { 4 } else { 3 };
        let gap = 16.;
        let tile_size = ((width - 8. - gap * (cols - 1) as f32) / cols as f32).floor();
        let end = (self.offset + PAGE).min(list.len());
        ui.key((self.page, self.offset, self.filter), |ui| {
            ui.scroll().fill().p(3).gap(16).children(|ui| {
                for row in list[self.offset..end].chunks(cols) {
                    ui.row().gap(gap).children(|ui| {
                        for &entry in row {
                            ui.key(entry, |ui| match entry {
                                GalleryEntry::Local(index) => self.tile(ui, index, tile_size),
                                GalleryEntry::Workshop(id) => self.starred_cover(ui, id, tile_size),
                            });
                        }
                    });
                }
            });
        });
        ui.row().h(34).w_fill().center().gap(9).children(|ui| {
            if let Some(page) = pager(
                ui,
                self.offset / PAGE + 1,
                list.len().div_ceil(PAGE),
                &mut self.jump,
            ) {
                self.offset = (page - 1) * PAGE;
            }
        });
    }

    fn starred_cover(&mut self, ui: &mut Ui, id: u64, width: f32) {
        let Some(entry) = self.store.workshop_stars.get(&id) else {
            return;
        };
        let path = crate::workshop::preview_path(id, entry.updated);
        let thumb = self.previews.request(ui, (path.clone(), THUMBNAIL));
        if online::cover_tile(ui, &entry.title, thumb.as_ref(), width, true) {
            let entry = entry.clone();
            self.open_workshop_entry(ui, entry);
            if !path.is_file() {
                self.workshop.retry_cover(ui, id);
            }
        }
    }

    fn resolution_settings(&mut self, ui: &mut Ui) {
        let palette = ui.theme();
        ui.text("分辨率").font_semibold();
        let [w, h] = self.session.source_size;
        let kind = self.session.current.as_ref().map(|i| i.kind);
        if kind.is_none() {
            ui.text("应用壁纸后显示可用档位")
                .text_size(13)
                .text_color(palette.muted_foreground);
            return;
        }
        let source = if kind == Some(Kind::Web) {
            format!("屏幕 {w} × {h} · 档位适用于随屏幕缩放的画布")
        } else if w > 0 && h > 0 {
            format!("片源 {w} × {h}")
        } else {
            "当前壁纸使用原画".into()
        };
        ui.text(source)
            .text_size(13)
            .text_color(palette.muted_foreground);
        let choices: Vec<_> = service::RESOLUTIONS
            .iter()
            .copied()
            .enumerate()
            .filter(|&(_, limit)| self.session.resolution_available(limit))
            .collect();
        let selected = if self.session.resolution_available(self.session.resolution) {
            self.session.resolution
        } else {
            0
        };
        let columns = (((ui.window_size().0 - 300.) / 108.) as usize).clamp(2, 7);
        for row in choices.chunks(columns) {
            ui.row().gap(8).children(|ui| {
                for &(index, limit) in row {
                    let label = if limit == 0 {
                        "原画".to_string()
                    } else {
                        let [out_w, out_h] = service::resolution_size([w, h], limit);
                        format!("{out_w} × {out_h}")
                    };
                    let action = service::RESOLUTION_ACTION + index;
                    let button = ui.button(label).small();
                    let clicked = if limit == selected {
                        button.primary().clicked()
                    } else {
                        button.clicked()
                    };
                    if clicked {
                        self.action(ui, action);
                    }
                }
            });
        }
    }
    fn settings(&mut self, ui: &mut Ui) {
        let palette = ui.theme();
        ui.scroll().fill().gap(14).children(|ui| {
            ui.row()
                .w_fill()
                .px(20)
                .py(14)
                .rounded(8)
                .bg(palette.surface)
                .items_center()
                .gap(12)
                .children(|ui| {
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text("界面主题").font_semibold();
                        ui.text("选择面板配色")
                            .text_size(13)
                            .text_color(palette.muted_foreground);
                    });
                    let options = [
                        (Look::System, "跟随系统"),
                        (Look::Light, "浅色"),
                        (Look::Dark, "深色"),
                    ];
                    if ui.select(&mut self.look, &options).w(148.).changed() {
                        ui.set_appearance(self.look.appearance());
                        if let Err(error) = library::save(APPEARANCE, &self.look) {
                            ui.toast(error.to_string()).danger();
                        }
                    }
                });
            ui.text("启动与播放").font_semibold().text_size(16);
            if let Some(mismatch) = self.clone_mismatch {
                let [width, height] = mismatch.desktop;
                let [out_width, out_height] = mismatch.output;
                ui.row().w_fill().gap(12).p(16).rounded(8).bg(palette.surface).items_center().children(|ui| {
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(format!("复制模式 · {width} × {height} → {out_width} × {out_height}")).font_semibold();
                        ui.text("两个输出比例不同。选择与目标屏同宽高比的复制分辨率，或切换为扩展模式。")
                            .text_size(13).text_color(palette.muted_foreground);
                    });
                    if ui.button("Windows 显示设置").small().clicked() {
                        open_url("ms-settings:display");
                    }
                });
            }
            ui.column()
                .w_fill()
                .rounded(16)
                .bg(palette.surface)
                .px(22)
                .children(|ui| {
                    if setting(
                        ui,
                        "开机自启动",
                        "登录 Windows 后在托盘运行，不打开面板。",
                        &mut self.autorun,
                    ) {
                        if let Err(e) = win::set_autorun(self.autorun) {
                            ui.toast(e).danger();
                        }
                        self.autorun = win::autorun();
                    }
                    ui.row().w_fill().h(1).bg(palette.border);
                    let mut auto = self.session.auto;
                    if setting(
                        ui,
                        "桌面被遮挡时暂停",
                        "每块屏幕独立判断。桌面被覆盖后暂停动态壁纸，露出后继续播放。",
                        &mut auto,
                    ) {
                        self.action(ui, service::AUTO);
                    }
                    ui.row().w_fill().h(1).bg(palette.border);
                    let mut primary_only = self.session.primary_only;
                    if setting(
                        ui,
                        "仅主屏播放动态壁纸",
                        "关闭时，各扩展屏幕独立适配同一张壁纸。",
                        &mut primary_only,
                    ) {
                        self.action(ui, service::PRIMARY_ONLY);
                    }
                    ui.row().w_fill().h(1).bg(palette.border);
                    let mut fit = self.session.fit;
                    if setting(
                        ui,
                        "完整显示场景",
                        "按比例保留整幅画面，宽高比不同时留边。关闭时居中铺满。",
                        &mut fit,
                    ) {
                        self.action(ui, service::FIT);
                    }
                    ui.row().w_fill().h(1).bg(palette.border);
                    ui.column().w_fill().py(18).gap(6).children(|ui| {
                        ui.row().w_fill().items_center().gap(12).children(|ui| {
                            let mut quality = if self.session.quality <= 2 {
                                self.session.quality
                            } else {
                                0
                            };
                            ui.column().w_fill().gap(6).children(|ui| {
                                ui.text("动态帧率").font_semibold();
                                ui.text("用于场景与网页。普通视频按片源帧率播放。")
                                    .text_color(palette.muted_foreground)
                                    .text_size(13);
                            });
                            if ui
                                .select(&mut quality, &service::PROFILES)
                                .w(162.)
                                .changed()
                            {
                                self.action(ui, service::PROFILE_ACTION + quality as usize);
                            }
                        });
                    });
                    ui.row().w_fill().h(1).bg(palette.border);
                    ui.column().w_fill().py(18).gap(6).children(|ui| {
                        self.resolution_settings(ui);
                    });
                });
            self.storage_settings(ui);
            ui.text("壁纸来源").font_semibold().text_size(16);
            ui.column()
                .w_fill()
                .rounded(16)
                .bg(palette.surface)
                .p(22)
                .gap(16)
                .children(|ui| {
                    ui.row().items_center().w_fill().gap(12).children(|ui| {
                        ui.column().w_fill().gap(6).children(|ui| {
                            ui.text("Steam · Wallpaper Engine").font_semibold();
                            ui.text("本机播放 2D 场景和离线网页，无需启动官方程序。")
                                .text_color(palette.muted_foreground)
                                .text_size(13);
                        });
                        if ui.button("浏览工坊").icon(Icon::ExternalLink).clicked() {
                            self.workshop.local = false;
                            self.change_page(Page::Steam);
                        }
                    });
                    ui.row().w_fill().h(1).bg(palette.border);
                    ui.row().w_fill().items_center().gap(12).children(|ui| {
                        ui.column().w_fill().gap(6).children(|ui| {
                            ui.text("额外目录").font_semibold();
                            ui.text("支持本地文件夹、Steam 库、431960 或单个项目目录。")
                                .text_color(palette.muted_foreground)
                                .text_size(13);
                        });
                        if ui.button("添加目录").icon(Icon::FolderPlus).clicked() {
                            folder_dialog(ui);
                        }
                    });
                    let mut remove = None;
                    for (i, p) in self.store.folders.iter().enumerate() {
                        ui.row().w_fill().items_center().gap(10).children(|ui| {
                            ui.icon(Icon::Folder).text_color(palette.muted_foreground);
                            ui.text(p.display())
                                .w_fill()
                                .truncate()
                                .tooltip(p.display());
                            if ui.button("移除").ghost().icon(Icon::Minus).clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        self.store.folders.remove(i);
                        self.save(ui);
                        self.scan(ui);
                    }
                });
            ui.row().w_fill().items_center().children(|ui| {
                ui.text(concat!("霁光   /   Serein   ", env!("CARGO_PKG_VERSION")))
                    .text_size(13)
                    .text_color(palette.muted_foreground);
                ui.spacer();
                if ui.button("退出霁光").icon(Icon::Power).ghost().clicked() {
                    self.action(ui, service::EXIT);
                    ui.quit();
                }
            });
        });
    }
}

fn setting(ui: &mut Ui, title: &str, detail: &str, value: &mut bool) -> bool {
    let palette = ui.theme();
    ui.row()
        .w_fill()
        .items_center()
        .py(18)
        .gap(14)
        .children(|ui| {
            ui.column().w_fill().gap(6).children(|ui| {
                ui.text(title).font_semibold();
                ui.text(detail)
                    .text_size(13)
                    .text_color(palette.muted_foreground);
            });
            ui.switch(value, "").tooltip(title).changed()
        })
}
fn folder_dialog(ui: &mut Ui) {
    ui.show_file_dialog(
        "folder",
        FileDialog::open_folder().title("选择壁纸文件夹或 Steam 库"),
    );
}
fn open_workshop() {
    open_url("https://steamcommunity.com/workshop/browse/?appid=431960");
}
fn open_url(url: &str) {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{HSTRING, w},
    };
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn artwork(ui: &mut Ui, pic: Option<&Bitmap>, width: f32, height: f32) {
    let palette = ui.theme();
    if let Some(image) = pic {
        let scale = (width * 9. / 16. - height).max(0.);
        ui.column()
            .size(width, height)
            .translate(0., -scale * 0.40)
            .children(|ui| {
                ui.image(image).size(width, height + scale);
            });
    } else {
        ui.row()
            .fill()
            .center()
            .bg_gradient(Gradient::linear(
                125.,
                Color::hex(0x233249),
                Color::hex(0x233e41),
            ))
            .children(|ui| {
                ui.icon(Icon::Layers)
                    .size(34)
                    .text_color(palette.muted_foreground);
            });
    }
}
fn tag(ui: &mut Ui, kind: Kind, current: bool) {
    let label_color = Color::hex(0xf3f9f5);
    ui.row()
        .h(25)
        .px(9)
        .gap(5)
        .items_center()
        .rounded(13)
        .bg(Color::hex(0x09111f).alpha(0.62))
        .children(|ui| {
            ui.icon(if current {
                Icon::Check
            } else {
                match kind {
                    Kind::Scene => Icon::Layers,
                    Kind::Video => Icon::Play,
                    Kind::Web => Icon::Globe,
                    Kind::Image => Icon::Image,
                }
            })
            .size(13)
            .text_color(label_color);
            ui.text(if current { "使用中" } else { kind.label() })
                .text_size(12)
                .text_color(label_color)
                .font_medium();
        });
}

impl App for Panel {
    fn close_requested(&mut self, window: cpui::Window) -> bool {
        if window == preview::window() {
            self.close_preview();
        }
        true
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if ui.window() == preview::window() {
            self.preview_ui(ui);
            self.render_web_consent(ui);
            return;
        }
        if !self.initialized {
            self.initialized = true;
            self.watcher = Some(watch_session(ui));
            self.session = Session::load();
            self.scan(ui);
        }
        if let Some(rx) = &self.scanning
            && let Ok(items) = rx.try_recv()
        {
            if let Some(path) = self
                .select_after
                .take()
                .or_else(|| self.items.get(self.selection).map(|i| i.path.clone()))
            {
                self.selection = items.iter().position(|i| i.path == path).unwrap_or(0);
                if self.page == Page::All {
                    self.offset = self.selection / PAGE * PAGE;
                }
            }
            self.items = items;
            self.scanning = None;
        }
        self.previews.update();
        self.workshop_events(ui);
        if self
            .watcher
            .as_ref()
            .is_some_and(|(_, rx)| rx.try_recv().is_ok())
        {
            let new = Session::load();
            if !new.error.is_empty() && new.error != self.session.error {
                ui.toast(&new.error).danger();
            }
            self.session = new;
            if self.page == Page::Settings {
                self.clone_mismatch = crate::display::clone_mismatch();
            }
        }
        for key in ["media", "folder"] {
            if let Some(files) = ui.file_dialog_result(key)
                && !files.is_empty()
            {
                self.add(ui, files.to_vec());
            }
        }
        if !ui.dropped_files().is_empty() {
            self.add(ui, ui.dropped_files().to_vec());
        }
        let (w, h) = ui.window_size();
        let pad = if w < 960. { 20. } else { 28. };
        let width = w - 2. * pad;
        let theme = ui.theme();
        ui.column().fill().bg(theme.background).children(|ui| {
            self.navigation(ui);
            ui.column()
                .fill()
                .px(pad)
                .pt(18)
                .pb(12)
                .gap(12)
                .children(|ui| {
                    if self.page == Page::Steam {
                        self.workshop_tabs(ui);
                        if self.workshop.local {
                            self.top(ui, width);
                            self.gallery(ui, width);
                        } else {
                            self.online(ui, width, h - 113.);
                        }
                    } else {
                        self.top(ui, width);
                        if self.page == Page::Settings {
                            self.settings(ui);
                        } else {
                            self.gallery(ui, width);
                        }
                    }
                });
            self.playback_bar(ui);
        });
        self.render_web_consent(ui);
    }
}
impl Panel {
    fn storage_settings(&mut self, ui: &mut Ui) {
        let palette = ui.theme();
        let usage = self
            .cover_cache_usage
            .get_or_insert_with(|| {
                crate::workshop::cover_cache(false)
                    .map(|bytes| format!("{:.1} MiB", bytes as f64 / 1048576.))
                    .unwrap_or_else(|_| "无法读取".into())
            })
            .clone();
        ui.text("存储管理").font_semibold().text_size(16);
        ui.row()
            .w_fill()
            .p(18)
            .gap(10)
            .rounded(16)
            .bg(palette.surface)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(format!("工坊封面缓存 · {usage}")).font_semibold();
                    ui.text("自动整理约 96 MiB。原资源可从本机项目的预览窗口移除。")
                        .text_color(palette.muted_foreground)
                        .text_size(13)
                        .truncate();
                });
                if ui.button("清理封面").small().clicked() {
                    self.workshop.reset_catalog();
                    let result = crate::workshop::cover_cache(true);
                    self.previews.release_workshop_covers();
                    self.cover_cache_usage = None;
                    match result {
                        Ok(bytes) => {
                            ui.toast(format!(
                                "已清理 {:.1} MiB 工坊封面",
                                bytes as f64 / 1048576.
                            ))
                            .success();
                        }
                        Err(error) => {
                            ui.toast(error).danger();
                        }
                    }
                }
                if ui.button("打开下载目录").small().clicked()
                    && let Err(error) = std::process::Command::new("explorer.exe")
                        .arg(crate::workshop::root().join("library"))
                        .spawn()
                {
                    ui.toast(error.to_string()).danger();
                }
            });
    }

    fn workshop_tabs(&mut self, ui: &mut Ui) {
        ui.row()
            .w_fill()
            .h(36)
            .items_center()
            .gap(7)
            .children(|ui| {
                for (local, label, icon) in [
                    (false, "在线工坊", Icon::Globe),
                    (true, "本机项目", Icon::Folder),
                ] {
                    let tab = ui.button(label).icon(icon);
                    let clicked = if self.workshop.local == local {
                        tab.primary().clicked()
                    } else {
                        tab.ghost().clicked()
                    };
                    if clicked && self.workshop.local != local {
                        self.workshop.local = local;
                        self.offset = 0;
                        self.jump.clear();
                    }
                }
            });
    }

    fn render_web_consent(&mut self, ui: &mut Ui) {
        if ui
            .alert_dialog("web", "播放本地网页壁纸？")
            .description("项目脚本将在系统 WebView2 中运行。仅打开可信项目，远程资源默认被拦截。")
            .confirm("打开项目")
            .confirmed()
            && let Some(item) = self.web_consent.take()
        {
            self.report(
                ui,
                service::APPLY,
                service::send(service::APPLY, Some(&item)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workshop_favorite_survives_download_and_can_be_filtered() {
        let mut app = Panel::new();
        app.store = serde_json::from_str(r#"{"stars":["local.jpg"]}"#).unwrap();
        app.page = Page::Starred;
        let entry: crate::workshop::Entry = serde_json::from_str(
            r#"{"id":123,"title":"候选壁纸","media":"Video","bytes":30,"updated":24,"subs":10}"#,
        )
        .unwrap();
        app.store.workshop_stars.insert(entry.id, entry);
        app.store = serde_json::from_slice(&serde_json::to_vec(&app.store).unwrap()).unwrap();
        app.items = vec![Item::local(PathBuf::from("local.jpg")).unwrap()];
        let initial = app.gallery_entries();
        assert!(initial == [GalleryEntry::Local(0), GalleryEntry::Workshop(123)]);
        app.filter = 2;
        app.query = "候选".into();
        assert!(app.gallery_entries() == [GalleryEntry::Workshop(123)]);
        app.items.push(Item {
            path: PathBuf::from(r"data\workshop\library\123\videos\clip.mp4"),
            title: "候选壁纸".into(),
            kind: Kind::Video,
            source: Source::Steam,
            still: None,
            preview: None,
        });
        assert!(app.gallery_entries() == [GalleryEntry::Local(1)]);
    }

    #[test]
    fn close_preview_releases_full_cover_and_keeps_thumbnails() {
        let mut app = Panel::new();
        let path = PathBuf::from("fixture.jpg");
        for size in [THUMBNAIL, 1600] {
            let key = (path.clone(), size);
            app.previews.order.push_back(key.clone());
            app.previews
                .cache
                .insert(key, Bitmap::from_rgba(1, 1, vec![0, 0, 0, 255]));
        }
        app.preview = Some(preview::Preview::local(Item::local(path.clone()).unwrap()));
        app.close_preview();
        assert!(app.preview.is_none());
        let thumbnail = (path, THUMBNAIL);
        assert_eq!(app.previews.order.front(), Some(&thumbnail));
        assert_eq!(app.previews.order.len(), 1);
        assert!(app.previews.cache[&thumbnail].is_some());
        assert_eq!(app.previews.cache.len(), 1);
    }

    #[test]
    fn choose_filter_and_navigate() {
        let mut app = Panel::new();
        app.initialized = true;
        app.session = Session::default();
        app.items = ["a.mp4", "b.png", "c.jpg"]
            .iter()
            .map(|name| Item::local(PathBuf::from(name)).unwrap())
            .collect();
        let mut target = cpui::Offscreen::new(1100., 748., 1.).unwrap();
        let mut ctx = cpui::Context::new(theme(false));
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        let mut click = |app: &mut Panel, xy| {
            ctx.input.pointer = Some(xy);
            ctx.frame(&mut target, app);
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut target, app);
            ctx.input.released = true;
            ctx.input.down = false;
            ctx.frame(&mut target, app);
            ctx.frame(&mut target, app);
        };
        click(&mut app, (362., 240.));
        assert_eq!(app.selection, 1);
        assert_eq!(
            app.preview
                .as_ref()
                .and_then(|p| p.item.as_ref())
                .map(|i| i.path.as_path()),
            Some(std::path::Path::new("b.png"))
        );
        click(&mut app, (185., 153.));
        assert_eq!(app.filter, 2);
        assert_eq!(app.filtered(), vec![0]);
        click(&mut app, (297., 30.));
        assert!(app.page == Page::Starred);
        click(&mut app, (1030., 30.));
        assert!(app.page == Page::Settings);
    }
    #[test]
    fn jump_to_page_requires_valid_range() {
        assert_eq!(jump_page(" 13 ", 17), Some(13));
        for value in [
            "",
            "0",
            "-1",
            "18",
            "3x",
            "99999999999999999999999999999999",
        ] {
            assert_eq!(jump_page(value, 17), None);
        }
    }

    #[test]
    #[ignore = "requires the Windows image codec"]
    fn late_cover_recovers_after_publication() {
        struct Probe(Previews, PreviewKey, bool);
        impl App for Probe {
            fn ui(&mut self, ui: &mut Ui) {
                self.0.update();
                self.2 = self.0.request(ui, self.1.clone()).is_some();
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cover = std::env::temp_dir().join(format!("serein-late-{stamp}.img"));
        let mut app = Probe(Previews::new(), (cover.clone(), 320), false);
        let mut view = cpui::Offscreen::new(420., 220., 1.).unwrap();
        let mut ctx = cpui::Context::new(theme(false));
        ctx.frame(&mut view, &mut app);
        assert!(!app.2 && !app.0.cache.contains_key(&app.1));
        let partial = cover.with_extension("part");
        std::fs::write(&partial, include_bytes!("../assets/dusk.jpg")).unwrap();
        std::fs::rename(partial, &cover).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while !app.2 && Instant::now() < until {
            ctx.frame(&mut view, &mut app);
            std::thread::sleep(Duration::from_millis(15));
        }
        std::fs::remove_file(&cover).unwrap();
        assert!(app.2);
    }

    #[test]
    #[ignore = "renders the panel with Windows fonts and local media"]
    fn snapshots() {
        let mut app = Panel::new();
        app.initialized = true;
        app.items = library::collect(&app.store);
        assert!(app.items.iter().any(|i| i.kind == Kind::Video));
        let _com = win::Apartment::new().unwrap();
        for item in app.items.iter().take(PAGE) {
            let p = item.preview.as_ref().unwrap_or(&item.path);
            app.previews
                .cache
                .insert((p.to_owned(), THUMBNAIL), win::thumbnail(p, THUMBNAIL));
        }
        for (name, w, h, page) in [
            ("main", 1100, 748, Page::All),
            ("small", 800, 540, Page::All),
            ("web", 800, 540, Page::All),
            ("settings", 960, 680, Page::Settings),
            ("light", 1100, 748, Page::All),
            ("steam", 800, 540, Page::Steam),
        ] {
            let mut target = cpui::Offscreen::new(w as f32, h as f32, 1.).unwrap();
            let mut ctx = cpui::Context::new(theme(false));
            ctx.set_themes(theme(true), theme(false));
            ctx.set_appearance(if name == "light" {
                Appearance::Light
            } else {
                Appearance::Dark
            });
            app.change_page(page);
            app.workshop.local = true;
            if name == "settings" {
                app.session = Session {
                    current: app.items.iter().find(|i| i.kind == Kind::Scene).cloned(),
                    source_size: [3840, 2160],
                    resolution: 1920,
                    ..Default::default()
                };
            } else if name == "web" {
                app.filter = 4;
                app.session.current = app.items.iter().find(|i| i.kind == Kind::Web).cloned();
                app.session.note = "WebView2 · 20 FPS".into();
            } else {
                app.session = Session::default();
            }
            for _ in 0..3 {
                ctx.frame(&mut target, &mut app);
            }
            let snap = target.snapshot();
            let mut rgb = format!("P6\n{} {}\n255\n", snap.width, snap.height).into_bytes();
            for p in &snap.pixels {
                rgb.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
            }
            std::fs::write(std::env::temp_dir().join(format!("serein-{name}.ppm")), rgb).unwrap();
        }
    }
}
