use super::{online::Intent, player::Player, *};
use crate::workshop::{self, Entry, Task};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const TITLE: &str = "壁纸预览 · 霁光";
pub(super) fn window() -> cpui::Window {
    cpui::Window::named("wallpaper-preview")
}

pub(super) struct Preview {
    entry: Option<Entry>,
    pub item: Option<Item>,
    player: Option<Player>,
    pending: Option<(RECT, Instant)>,
    actual: Option<RECT>,
    failure: bool,
    web_allowed: bool,
    steam_management: bool,
    confirm_unsubscribe: bool,
    confirm_remove: bool,
}
impl Preview {
    pub fn local(item: Item) -> Self {
        Self::new(None, Some(item))
    }
    pub fn online(entry: Entry, item: Option<Item>) -> Self {
        Self::new(Some(entry), item)
    }
    fn new(entry: Option<Entry>, item: Option<Item>) -> Self {
        let web_allowed = item.as_ref().is_some_and(|i| i.source == Source::Stock);
        Self {
            entry,
            item,
            player: None,
            pending: None,
            actual: None,
            failure: false,
            web_allowed,
            steam_management: false,
            confirm_unsubscribe: false,
            confirm_remove: false,
        }
    }
    fn id(&self) -> Option<u64> {
        self.entry
            .as_ref()
            .map(|e| e.id)
            .or_else(|| self.item.as_ref().and_then(workshop::item_id))
    }
    pub fn downloaded(&mut self, id: u64, item: Item) {
        if self.id() == Some(id) {
            self.item = Some(item);
            self.failure = false;
            self.actual = None;
        }
    }
    fn title(&self) -> &str {
        self.item
            .as_ref()
            .map(|i| i.title.as_str())
            .or_else(|| self.entry.as_ref().map(|e| e.title.as_str()))
            .unwrap_or("壁纸预览")
    }
    fn cover(&self) -> Option<PathBuf> {
        if let Some(item) = &self.item {
            if item.kind == Kind::Image {
                return Some(item.path.clone());
            }
            if let Some(cover) = &item.preview {
                return Some(cover.clone());
            }
        }
        self.entry
            .as_ref()
            .map(|entry| workshop::preview_path(entry.id, entry.updated))
    }
    pub(super) fn cover_arrived(&mut self, id: u64, updated: u32, cache: &mut Previews) {
        if self.id() != Some(id) {
            return;
        }
        if let Some(entry) = &mut self.entry
            && updated != 0
        {
            entry.updated = updated;
        }
        if let Some(path) = self.cover() {
            cache.retry_file(&path);
        }
    }
    fn web_needs_consent(&self) -> bool {
        self.item
            .as_ref()
            .is_some_and(|item| item.kind == Kind::Web)
            && !self.web_allowed
    }
    fn stop(&mut self) {
        self.player = None;
        self.pending = None;
        self.actual = None;
    }
    fn native_bounds(ui: &Ui, rect: cpui::Rect) -> Option<(HWND, RECT)> {
        unsafe {
            let hwnd = FindWindowW(None, w!("壁纸预览 · 霁光")).ok()?;
            let mut owner = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            if owner != std::process::id() {
                return None;
            }
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client).ok()?;
            let (w, h) = ui.window_size();
            if w < 1. || h < 1. || rect.w < 80. || rect.h < 80. {
                return None;
            }
            let (sx, sy) = (client.right as f32 / w, client.bottom as f32 / h);
            let bounds = RECT {
                left: (rect.x * sx).round() as i32,
                top: (rect.y * sy).round() as i32,
                right: ((rect.x + rect.w) * sx).round() as i32,
                bottom: ((rect.y + rect.h) * sy).round() as i32,
            };
            ((bounds.right - bounds.left).min(bounds.bottom - bounds.top) > 50)
                .then_some((hwnd, bounds))
        }
    }
    fn render_live(&mut self, ui: &mut Ui, rect: cpui::Rect) {
        if self.player.as_ref().is_some_and(Player::failed) {
            self.failure = true;
            self.stop();
        }
        if self.failure || self.web_needs_consent() {
            return;
        }
        let Some(item) = self.item.as_ref().filter(|i| i.kind != Kind::Image) else {
            return;
        };
        let Some((hwnd, area)) = Self::native_bounds(ui, rect) else {
            #[cfg(not(test))]
            ui.request_repaint_after(Duration::from_millis(80));
            return;
        };
        if self.actual == Some(area) && self.player.is_some() {
            return;
        }
        if self.pending.is_none_or(|(candidate, _)| candidate != area) {
            self.pending = Some((area, Instant::now()));
        }
        let delay = Duration::from_millis(160);
        let elapsed = self.pending.unwrap().1.elapsed();
        if elapsed < delay {
            ui.request_repaint_after(delay - elapsed);
            return;
        }
        self.player = None;
        match Player::open(hwnd, area, item, ui.waker()) {
            Ok(player) => {
                self.player = Some(player);
                self.actual = Some(area);
            }
            Err(_) => self.failure = true,
        }
    }
}
impl Panel {
    pub(super) fn open_preview(&mut self, ui: &mut Ui, preview: Preview) {
        self.close_preview();
        self.preview = Some(preview);
        ui.open_window(
            window(),
            Options::new(TITLE)
                .size(960, 650)
                .min_size(760, 480)
                .centered()
                .parent(cpui::Window::MAIN)
                .icon(self.logo.clone()),
        );
    }
    pub(super) fn close_preview(&mut self) {
        self.preview = None;
        self.web_consent = None;
        self.previews.release_preview_image();
    }

    fn recycle_download(&mut self, ui: &mut Ui, preview: &Preview, item: &Item) -> Result<()> {
        let dir = workshop::download_folder(item).ok_or("只能移除霁光独立库内的下载。")?;
        let canonical = dir.canonicalize()?;
        if Session::load()
            .current
            .and_then(|active| active.path.canonicalize().ok())
            .is_some_and(|path| path.starts_with(&canonical))
        {
            return Err("请先切换壁纸或停止播放，再移除这项下载。".into());
        }
        win::recycle_folder(&dir)?;
        if self.store.starred(item)
            && let Some(id) = workshop::item_id(item)
        {
            let entry = preview.entry.clone().unwrap_or_else(|| Entry {
                id,
                title: item.title.clone(),
                bytes: 0,
                updated: 0,
                subs: 0,
                resolution: String::new(),
                media: format!("{:?}", item.kind),
            });
            self.store.workshop_stars.entry(id).or_insert(entry);
            self.store.stars.remove(&item.path);
            self.save(ui);
        }
        self.scan(ui);
        ui.toast("下载已移到回收站").success();
        Ok(())
    }

    fn preview_star(&mut self, ui: &mut Ui, preview: &Preview) {
        let starred = preview
            .id()
            .is_some_and(|id| self.store.workshop_stars.contains_key(&id))
            || preview
                .item
                .as_ref()
                .is_some_and(|item| self.store.starred(item));
        if !ui
            .button(if starred { "取消收藏" } else { "收藏" })
            .small()
            .ghost()
            .icon(Icon::Heart)
            .clicked()
        {
            return;
        }
        if starred {
            if let Some(id) = preview.id() {
                self.store.workshop_stars.remove(&id);
                for item in self
                    .items
                    .iter()
                    .filter(|item| workshop::item_id(item) == Some(id))
                {
                    self.store.stars.remove(&item.path);
                }
            }
            if let Some(item) = &preview.item {
                self.store.stars.remove(&item.path);
            }
        } else if let Some(entry) = &preview.entry {
            self.store.workshop_stars.insert(entry.id, entry.clone());
        } else if let Some(item) = &preview.item {
            self.store.stars.insert(item.path.clone());
        }
        self.save(ui);
    }

    fn steam_management(&mut self, ui: &mut Ui, preview: &mut Preview, id: u64) {
        let palette = ui.theme();
        let busy = self.workshop.busy();
        if workshop::logged_in() {
            self.workshop.refresh_subscriptions(ui, false);
        }
        ui.column()
            .fill()
            .center()
            .gap(12)
            .bg(palette.surface)
            .children(|ui| {
                ui.text("Steam 管理").text_size(18).font_semibold();
                let status = if workshop::logged_in() {
                    match self.workshop.subscribed(id) {
                        Some(true) => "已订阅",
                        Some(false) => "未订阅",
                        None if self.workshop.task() == Some(Task::Subscriptions) => {
                            "正在核对订阅状态…"
                        }
                        None => "订阅状态暂不可用",
                    }
                } else {
                    "登录 Steam 后管理订阅"
                };
                ui.text(status).text_color(palette.muted_foreground);
                if preview.confirm_unsubscribe {
                    ui.text("取消订阅后，霁光库内的下载仍可使用。")
                        .text_color(palette.muted_foreground);
                }
                ui.row().items_center().gap(8).children(|ui| {
                    if workshop::logged_in() {
                        match self.workshop.subscribed(id) {
                            Some(true) => {
                                let label = if preview.confirm_unsubscribe {
                                    "确认取消订阅"
                                } else {
                                    "取消订阅"
                                };
                                if ui.button(label).small().disabled(busy).clicked() {
                                    if preview.confirm_unsubscribe {
                                        self.workshop.request(ui, Intent::Subscription(id, false));
                                    }
                                    preview.confirm_unsubscribe = !preview.confirm_unsubscribe;
                                }
                            }
                            Some(false) => {
                                if ui.button("订阅").small().disabled(busy).clicked() {
                                    self.workshop.request(ui, Intent::Subscription(id, true));
                                }
                            }
                            None => {
                                if ui
                                    .button("刷新状态")
                                    .small()
                                    .disabled(self.workshop.task().is_some())
                                    .clicked()
                                {
                                    self.workshop.refresh_subscriptions(ui, true);
                                }
                            }
                        }
                    } else if ui.button("扫码登录").small().disabled(busy).clicked() {
                        self.workshop.login(ui, None);
                    }
                    if ui.button("工坊详情").small().ghost().clicked() {
                        open_url(&format!(
                            "https://steamcommunity.com/sharedfiles/filedetails/?id={id}"
                        ));
                    }
                });
            });
    }

    pub(super) fn preview_ui(&mut self, ui: &mut Ui) {
        self.previews.update();
        self.workshop_events(ui);
        let Some(mut preview) = self.preview.take() else {
            ui.close_window();
            return;
        };
        let palette = ui.theme();
        let id = preview.id();
        let login = self.workshop.task() == Some(Task::Login);
        let busy = self.workshop.busy();
        let mut closing = false;
        let mut applied = None;

        // Do not route a native child above the confirmation, QR, or error UI.
        let waiting_for_consent = self.web_consent.is_some();
        let can_play = !login
            && !waiting_for_consent
            && !preview.steam_management
            && !preview.confirm_remove
            && !preview.web_needs_consent()
            && !preview.failure;
        if !can_play {
            preview.stop();
        }
        let cover_size = if preview
            .item
            .as_ref()
            .is_some_and(|item| item.kind != Kind::Image)
            && !preview.failure
        {
            THUMBNAIL
        } else {
            1600
        };
        let cover_path = (!login && !preview.steam_management)
            .then(|| preview.cover())
            .flatten();
        let cover = cover_path
            .as_ref()
            .and_then(|path| self.previews.request(ui, (path.clone(), cover_size)))
            .or_else(|| {
                cover_path
                    .as_ref()
                    .filter(|_| cover_size != THUMBNAIL)
                    .and_then(|path| self.previews.request(ui, (path.clone(), THUMBNAIL)))
            });
        let current = preview.item.as_ref().is_some_and(|item| {
            self.session
                .current
                .as_ref()
                .is_some_and(|active| active.path == item.path)
        });
        ui.column()
            .fill()
            .bg(palette.background)
            .px(20)
            .py(14)
            .gap(12)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(48)
                    .items_center()
                    .gap(8)
                    .children(|ui| {
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(preview.title())
                                .font_bold()
                                .text_size(20)
                                .w_fill()
                                .truncate();
                            let label = if let Some(item) = &preview.item {
                                format!(
                                    "{} · {} · 原资源预览 · 静音",
                                    item.kind.label(),
                                    if item.path.starts_with(workshop::root().join("library")) {
                                        "霁光独立库"
                                    } else {
                                        item.source.label()
                                    }
                                )
                            } else if let Some(entry) = &preview.entry {
                                let resolution = if entry.resolution.is_empty() {
                                    String::new()
                                } else {
                                    format!(" · {}", entry.resolution)
                                };
                                format!(
                                    "{}{resolution} · {} · {} 次订阅 · 下载后预览原资源",
                                    entry.label(),
                                    entry.size(),
                                    entry.subs
                                )
                            } else {
                                "壁纸预览".into()
                            };
                            ui.text(label)
                                .w_fill()
                                .truncate()
                                .text_size(13)
                                .text_color(palette.muted_foreground);
                        });
                        if ui.button("关闭").ghost().clicked() || ui.key_pressed(cpui::Key::Escape)
                        {
                            closing = true;
                        }
                    });
                let (_, media) = ui
                    .column()
                    .fill()
                    .rounded(8)
                    .overflow_hidden()
                    .bg(Color::hex(0x0a0c0b))
                    .center()
                    .children_with_response(|ui| {
                        if login {
                            ui.column()
                                .fill()
                                .center()
                                .gap(9)
                                .bg(palette.surface)
                                .children(|ui| {
                                    ui.text("使用 Steam 手机应用扫码").font_semibold();
                                    if let Some(qr) = self.workshop.qr() {
                                        ui.image(qr).size(184, 184);
                                    } else {
                                        ui.text("正在获取二维码…")
                                            .text_color(palette.muted_foreground);
                                    }
                                    if ui.button("取消登录").ghost().clicked() {
                                        self.workshop.cancel();
                                    }
                                });
                        } else if preview.steam_management
                            && let Some(id) = id
                        {
                            self.steam_management(ui, &mut preview, id);
                        } else if !preview.web_needs_consent() {
                            if let Some(cover) = &cover {
                                let (w, h) = cover.size();
                                let (vw, vh) = ui.window_size();
                                let scale =
                                    ((vw - 52.) / w as f32).min((vh - 198.).max(120.) / h as f32);
                                ui.image(cover).size(w as f32 * scale, h as f32 * scale);
                            } else {
                                let loading = self.workshop.catalog_busy();
                                ui.column().center().gap(12).children(|ui| {
                                    ui.icon(Icon::Image)
                                        .size(30)
                                        .text_color(Color::hex(0x9eb3a9));
                                    ui.text(if loading {
                                        "正在获取工坊封面…"
                                    } else if preview.item.is_none() {
                                        "工坊封面暂不可用"
                                    } else {
                                        "正在准备原资源预览…"
                                    })
                                    .text_color(Color::hex(0xdce8e2));
                                    if let Some(id) = id
                                        && preview.item.is_none()
                                        && !loading
                                        && ui.button("重新获取封面").small().clicked()
                                    {
                                        self.workshop.retry_cover(ui, id);
                                    }
                                });
                            }
                        } else {
                            ui.column()
                                .fill()
                                .center()
                                .gap(9)
                                .bg(palette.surface)
                                .children(|ui| {
                                    ui.text("此壁纸需要运行本地网页脚本").font_semibold();
                                    if ui.button("运行网页预览").primary().clicked() {
                                        preview.web_allowed = true;
                                    }
                                });
                        }
                    });
                if can_play && !closing {
                    preview.render_live(ui, media.rect());
                }
                if preview.failure {
                    ui.text("原资源暂时无法播放 · 显示封面")
                        .text_size(13)
                        .text_color(palette.muted_foreground);
                }
                if let Some(progress) = self.workshop.progress() {
                    ui.text(format!("正在下载原资源 · {progress}%"))
                        .text_color(palette.accent)
                        .text_size(13);
                } else if let Some(error) = self.workshop.error() {
                    ui.text(error)
                        .text_color(palette.muted_foreground)
                        .truncate()
                        .text_size(13);
                }
                ui.row()
                    .w_fill()
                    .h(38)
                    .items_center()
                    .gap(8)
                    .children(|ui| {
                        if id.is_some()
                            && ui
                                .button(if preview.steam_management {
                                    "返回预览"
                                } else {
                                    "Steam 管理"
                                })
                                .small()
                                .ghost()
                                .disabled(login)
                                .clicked()
                        {
                            preview.steam_management = !preview.steam_management;
                            preview.confirm_unsubscribe = false;
                            if preview.steam_management {
                                preview.stop();
                                self.previews.release_preview_image();
                            }
                        }
                        ui.spacer();
                        self.preview_star(ui, &preview);
                        if let Some(item) = preview.item.as_ref() {
                            if let Some(still) = &item.still
                                && ui
                                    .button("应用静态底图")
                                    .small()
                                    .ghost()
                                    .disabled(busy)
                                    .clicked()
                            {
                                applied = Some(Item {
                                    kind: Kind::Image,
                                    path: still.clone(),
                                    title: item.title.clone(),
                                    source: item.source,
                                    still: None,
                                    preview: None,
                                });
                            }
                            if self.store.imports.contains(&item.path)
                                && ui.button("移出列表").small().ghost().clicked()
                            {
                                self.store.imports.retain(|path| path != &item.path);
                                self.save(ui);
                                self.scan(ui);
                                closing = true;
                            }
                            let owned = id.is_some_and(|id| {
                                item.path.starts_with(
                                    workshop::root().join("library").join(id.to_string()),
                                )
                            });
                            if owned
                                && ui
                                    .button("移除下载")
                                    .small()
                                    .ghost()
                                    .disabled(busy || current)
                                    .clicked()
                            {
                                preview.confirm_remove = true;
                                ui.open_dialog("remove-download");
                            }
                            if ui
                                .button(if current { "已应用" } else { "应用壁纸" })
                                .primary()
                                .icon(Icon::Play)
                                .disabled(busy || current)
                                .clicked()
                            {
                                applied = Some(item.clone());
                            }
                        } else if let Some(id) = id {
                            if ui.button("下载预览").small().disabled(busy).clicked() {
                                preview.steam_management = false;
                                self.workshop.request(ui, Intent::Download(id, false));
                            }
                            if ui.button("下载并应用").primary().disabled(busy).clicked() {
                                preview.steam_management = false;
                                self.workshop.request(ui, Intent::Download(id, true));
                            }
                        }
                    });
            });
        if preview.confirm_remove {
            preview.stop();
            if ui
                .alert_dialog("remove-download", "移除霁光下载？")
                .description("原资源将移到 Windows 回收站。Steam 订阅和收藏会保留。")
                .confirm("移到回收站")
                .confirmed()
                && let Some(item) = &preview.item
            {
                match self.recycle_download(ui, &preview, item) {
                    Ok(()) => closing = true,
                    Err(error) => {
                        ui.toast(error).danger();
                    }
                }
                preview.confirm_remove = false;
            } else if ui.dialog_dismissed("remove-download") {
                preview.confirm_remove = false;
            }
        }
        if let Some(item) = applied {
            if item.kind == Kind::Web && !preview.web_allowed {
                preview.stop();
            }
            if item.kind == Kind::Web && preview.web_allowed {
                self.report(
                    ui,
                    service::APPLY,
                    service::send(service::APPLY, Some(&item)),
                );
            } else {
                self.apply_download(ui, item);
            }
        }
        if closing {
            preview.stop();
            self.close_preview();
            ui.request_close();
        } else {
            self.preview = Some(preview);
        }
    }
}
