use super::*;
use crate::workshop::{self, BrowsePosition, Entry, Event, Job, Task};
use serde_json::json;
use std::collections::HashSet;
const TYPES: [(&str, &str); 4] = [
    ("", "全部类型"),
    ("Scene", "场景"),
    ("Web", "网页"),
    ("Video", "视频"),
];
const GENRES: [(&str, &str); 8] = [
    ("", "全部题材"),
    ("Landscape", "风景"),
    ("Anime", "动漫"),
    ("Game", "游戏"),
    ("Nature", "自然"),
    ("Abstract", "抽象"),
    ("Pixel art", "像素"),
    ("Relaxing", "治愈"),
];
const SIZES: [(&str, &str); 7] = [
    ("", "全部分辨率"),
    ("1920 x 1080", "1080p"),
    ("2560 x 1440", "1440p"),
    ("3840 x 2160", "4K"),
    ("Portrait 1080 x 1920", "竖屏 1080p"),
    ("Portrait 2160 x 3840", "竖屏 4K"),
    ("Dual 3840 x 1080", "双屏 1080p"),
];
const SORT: [(usize, &str); 4] = [
    (0, "相关度"),
    (1, "最新发布"),
    (2, "订阅最多"),
    (3, "本周热门"),
];
fn sort_options(searching: bool) -> &'static [(usize, &'static str)] {
    if searching { &SORT } else { &SORT[1..] }
}

#[cfg(test)]
#[test]
fn visible_sort_options_are_distinct() {
    for searching in [false, true] {
        let options = sort_options(searching);
        assert_eq!(
            options
                .iter()
                .filter(|(_, name)| *name == "本周热门")
                .count(),
            1
        );
        assert_eq!(
            options.iter().filter(|(_, name)| *name == "相关度").count(),
            usize::from(searching)
        );
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Filters {
    kind: usize,
    genre: usize,
    size: usize,
    everyone: bool,
    approved: bool,
}
impl Filters {
    fn tags(self) -> Vec<&'static str> {
        [
            TYPES[self.kind].0,
            GENRES[self.genre].0,
            SIZES[self.size].0,
            if self.everyone { "Everyone" } else { "" },
            if self.approved { "Approved" } else { "" },
        ]
        .into_iter()
        .filter(|tag| !tag.is_empty())
        .collect()
    }
    fn advanced_count(self) -> usize {
        usize::from(self.genre != 0)
            + usize::from(self.size != 0)
            + usize::from(self.everyone)
            + usize::from(self.approved)
    }
}
const MAX_PAGES: u32 = 1000;
type BrowseKey = (String, Filters, usize, u32, usize);
struct CachedPage {
    query: BrowseKey,
    created: Instant,
    items: Vec<Entry>,
    total: u32,
}

#[derive(Default)]
pub(super) struct Workshop {
    pub local: bool,
    started: bool,
    job: Option<Job>,
    catalog: Option<Job>,
    catalog_error: Option<String>,
    slots: usize,
    jump: String,
    anchors: Vec<(BrowseKey, BrowsePosition)>,
    search: String,
    term: String,
    sort: usize,
    filters: Filters,
    more: bool,
    page: u32,
    total: u32,
    items: Vec<Entry>,
    ready: HashSet<u64>,
    subscriptions: Option<HashSet<u64>>,
    fetched: Option<Instant>,
    download_apply: bool,
    code: Option<Bitmap>,
    resume: Option<Intent>,
    percent: Option<u8>,
    error: Option<String>,
    signed: bool,

    recent: Vec<CachedPage>,
}
#[derive(Clone, Copy)]
pub(super) enum Intent {
    Download(u64, bool),
    Subscription(u64, bool),
}
impl Workshop {
    pub(super) fn reset_catalog(&mut self) {
        self.catalog = None;
        self.ready.clear();
        self.recent.clear();
        self.started = false;
    }
    pub(super) fn task(&self) -> Option<Task> {
        self.job.as_ref().map(|j| j.task)
    }
    pub fn leave(&mut self) {
        if self.catalog.take().is_some() {
            self.started = false;
        }
        if self.task() == Some(Task::Login) {
            self.cancel();
        }
    }
    pub(super) fn cancel(&mut self) {
        self.job = None;
        self.resume = None;
        self.code = None;
        self.percent = None;
        self.signed = workshop::logged_in();
        if self.items.is_empty() {
            self.started = false;
        }
    }
    fn launch(&mut self, ui: &Ui, task: Task, request: serde_json::Value) {
        self.job = None;
        self.error = None;
        self.code = None;
        self.percent = None;
        match Job::start(task, request, ui.waker()) {
            Ok(job) => self.job = Some(job),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    fn page_size(&self) -> usize {
        if self.slots == 0 { PAGE } else { self.slots }
    }
    fn layout(width: f32, height: f32) -> (usize, f32, usize) {
        let columns = if width >= 1280. {
            5
        } else if width >= 960. {
            4
        } else {
            3
        };
        let card = ((width - 8. - 16. * (columns - 1) as f32) / columns as f32).floor();
        let rows = (((height - 181.) / (card * 9. / 16. + 42.)).ceil() as usize).clamp(3, 4);
        (columns, card, columns * rows)
    }
    fn browse(&mut self, ui: &Ui, page: u32) {
        if self.term.is_empty() && self.sort == 0 {
            self.sort = 3;
        }
        self.started = true;
        self.catalog_error = None;
        self.catalog = None;
        self.page = page.clamp(1, MAX_PAGES);
        self.items.clear();
        self.ready.clear();
        self.signed = workshop::logged_in();
        let key = self.cache_key(self.page);
        if let Some(hit) = self
            .recent
            .iter()
            .find(|entry| entry.query == key && entry.created.elapsed().as_secs() < 180)
        {
            self.items = hit.items.clone();
            self.total = hit.total;
            self.ready.extend(
                self.items
                    .iter()
                    .filter(|entry| workshop::preview_path(entry.id, entry.updated).is_file())
                    .map(|entry| entry.id),
            );
            if self.ready.len() == self.items.len() {
                return;
            }
        }
        let start = self
            .anchors
            .iter()
            .find_map(|(query, pos)| (*query == key).then_some(*pos));
        let sort = [12, 1, 9, 3][self.sort];
        let request = json!({"op":"browse","query":self.term,"sort":sort,"tags":self.filters.tags(),
            "page":self.page,"page_size":self.page_size(),"start":start});
        match Job::start(Task::Browse, request, ui.waker()) {
            Ok(job) => self.catalog = Some(job),
            Err(error) => self.catalog_error = Some(error.to_string()),
        }
    }
    fn first_page(&mut self, ui: &Ui) {
        self.jump.clear();
        self.total = 0;
        self.browse(ui, 1);
    }
    fn footer(&mut self, ui: &mut Ui) {
        let pages = self
            .total
            .div_ceil(self.page_size() as u32)
            .clamp(1, MAX_PAGES)
            .max(self.page);
        ui.row().h(34).w_fill().center().gap(9).children(|ui| {
            if let Some(page) = pager(ui, self.page as usize, pages as usize, &mut self.jump) {
                self.browse(ui, page as u32);
            }
        });
    }
    fn cache_key(&self, page: u32) -> BrowseKey {
        (
            self.term.clone(),
            self.filters,
            self.sort,
            page,
            self.page_size(),
        )
    }
    fn cache(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let query = self.cache_key(self.page);
        self.recent
            .retain(|entry| entry.query != query && entry.created.elapsed().as_secs() < 180);
        if self.recent.len() >= 6 {
            self.recent.remove(0);
        }
        self.recent.push(CachedPage {
            query,
            created: Instant::now(),
            items: self.items.clone(),
            total: self.total,
        });
    }
    pub(super) fn catalog_busy(&self) -> bool {
        self.catalog.is_some()
    }
    pub(super) fn retry_cover(&mut self, ui: &Ui, id: u64) {
        if self.catalog.is_some() {
            return;
        }
        self.catalog_error = None;
        match Job::start(Task::Cover, json!({"op":"cover","id":id}), ui.waker()) {
            Ok(job) => self.catalog = Some(job),
            Err(error) => self.catalog_error = Some(error.to_string()),
        }
    }
    pub(super) fn login(&mut self, ui: &Ui, after: Option<Intent>) {
        self.subscriptions = None;
        self.fetched = None;
        self.resume = after;
        self.launch(ui, Task::Login, json!({"op":"login"}));
    }
    pub(super) fn busy(&self) -> bool {
        matches!(
            self.task(),
            Some(Task::Login | Task::Download(_) | Task::ChangeSubscription)
        )
    }
    pub(super) fn request(&mut self, ui: &Ui, intent: Intent) {
        if !workshop::logged_in() {
            self.login(ui, Some(intent));
            return;
        }
        match intent {
            Intent::Download(id, apply) => {
                self.download_apply = apply;
                self.launch(ui, Task::Download(id), json!({"op":"download","id":id}));
            }
            Intent::Subscription(id, subscribe) => {
                let op = if subscribe {
                    "subscribe"
                } else {
                    "unsubscribe"
                };
                self.launch(ui, Task::ChangeSubscription, json!({"op":op,"id":id}));
            }
        }
    }
    pub(super) fn refresh_subscriptions(&mut self, ui: &Ui, force: bool) {
        if self.job.is_none()
            && workshop::logged_in()
            && (force
                || self
                    .fetched
                    .is_none_or(|fetched| fetched.elapsed().as_secs() > 120))
        {
            self.fetched = Some(Instant::now());
            self.launch(ui, Task::Subscriptions, json!({"op":"subscriptions"}));
        }
    }
    pub(super) fn subscribed(&self, id: u64) -> Option<bool> {
        self.subscriptions.as_ref().map(|items| items.contains(&id))
    }
    pub(super) fn qr(&self) -> Option<&Bitmap> {
        self.code.as_ref()
    }
    pub(super) fn progress(&self) -> Option<u8> {
        self.percent
    }
    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

impl Panel {
    pub(super) fn apply_download(&mut self, ui: &mut Ui, item: Item) {
        if item.kind == Kind::Web {
            self.web_consent = Some(item);
            ui.open_dialog("web");
        } else {
            self.report(
                ui,
                service::APPLY,
                service::send(service::APPLY, Some(&item)),
            );
        }
    }

    fn catalog_events(&mut self, ui: &mut Ui) {
        while let Some(job) = self.workshop.catalog.as_mut() {
            let task = job.task;
            let Some(event) = job.poll() else {
                ui.request_repaint_after(job.until_timeout());
                break;
            };
            let ws = &mut self.workshop;
            match event {
                Event::List {
                    mut items,
                    total,
                    next,
                } if task == Task::Browse => {
                    items.truncate(ws.page_size());
                    for entry in &mut items {
                        entry.title = entry
                            .title
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(150)
                            .collect();
                    }
                    ws.ready.clear();
                    ws.ready.extend(items.iter().filter_map(|entry| {
                        workshop::preview_path(entry.id, entry.updated)
                            .is_file()
                            .then_some(entry.id)
                    }));
                    ws.items = items;
                    ws.total = total;
                    let next_key = ws.cache_key(ws.page.saturating_add(1));
                    let old = ws
                        .anchors
                        .iter()
                        .find_map(|(key, position)| (*key == next_key).then_some(*position));
                    if old != next {
                        ws.recent.retain(|page| page.query != next_key);
                    }
                    ws.anchors.retain(|(key, _)| *key != next_key);
                    if let Some(next) = next {
                        if ws.anchors.len() >= 48 {
                            ws.anchors.remove(0);
                        }
                        ws.anchors.push((next_key, next));
                    }
                }
                Event::Image { id, updated } => {
                    ws.ready.insert(id);
                    if let Some(entry) = ws.items.iter_mut().find(|entry| entry.id == id) {
                        if updated != 0 {
                            entry.updated = updated;
                        }
                        self.previews
                            .retry_file(&workshop::preview_path(id, entry.updated));
                    }
                    if let Some(preview) = &mut self.preview {
                        preview.cover_arrived(id, updated, &mut self.previews);
                    }
                    if updated != 0
                        && let Some(entry) = self.store.workshop_stars.get_mut(&id)
                        && entry.updated != updated
                    {
                        entry.updated = updated;
                        self.save(ui);
                    }
                }
                Event::Done => {
                    ws.catalog = None;
                    if task == Task::Browse {
                        ws.cache();
                    }
                }
                Event::Error { code } => {
                    ws.catalog = None;
                    ws.catalog_error = Some(workshop::message(&code).into());
                }
                _ => {}
            }
        }
    }
    pub(super) fn workshop_events(&mut self, ui: &mut Ui) {
        self.catalog_events(ui);
        while let Some(job) = self.workshop.job.as_mut() {
            let task = job.task;
            let Some(event) = job.poll() else {
                ui.request_repaint_after(job.until_timeout());
                break;
            };
            let ws = &mut self.workshop;
            match event {
                Event::Subscriptions { ids }
                    if matches!(task, Task::Subscriptions | Task::ChangeSubscription) =>
                {
                    ws.subscriptions = Some(ids.into_iter().collect());
                    ws.fetched = Some(Instant::now());
                }
                Event::Qr { side, bits } if task == Task::Login => {
                    ws.code = workshop::qr(side, &bits);
                    if ws.code.is_none() {
                        ws.cancel();
                        ws.error = Some(workshop::message("challenge").into());
                    }
                }
                Event::Progress { percent } if matches!(task, Task::Download(_)) => {
                    ws.percent = Some(percent.min(100));
                }
                Event::Done => {
                    ws.job = None;
                    ws.code = None;
                    ws.percent = None;
                    ws.signed = workshop::logged_in();
                    match task {
                        Task::Login => {
                            if !ws.signed {
                                ws.error = Some("未能保存登录状态，请重新扫码。".into());
                                break;
                            }
                            ui.toast("Steam 登录成功").success();
                            if let Some(intent) = ws.resume.take() {
                                ws.request(ui, intent);
                            } else if self.preview.is_none()
                                && self.page == Page::Steam
                                && !ws.started
                            {
                                ws.first_page(ui);
                            }
                        }
                        Task::Browse | Task::Cover => {}
                        Task::Subscriptions | Task::ChangeSubscription => {}
                        Task::Download(id) => match workshop::finish(id) {
                            Ok(item) => {
                                let apply = ws.download_apply;
                                if let Some(preview) = self.preview.as_mut() {
                                    preview.downloaded(id, item.clone());
                                }
                                self.scan(ui);
                                if apply {
                                    self.apply_download(ui, item);
                                } else {
                                    ui.toast("原资源已下载").success();
                                }
                            }
                            Err(e) => self.workshop.error = Some(e.to_string()),
                        },
                    }
                }
                Event::Error { code } => {
                    ws.cancel();
                    ws.started = true;
                    ws.error = Some(workshop::message(&code).into());
                    if self.page != Page::Steam {
                        ui.toast(workshop::message(&code)).danger();
                    }
                }
                _ => {}
            }
        }
    }
    pub(super) fn online(&mut self, ui: &mut Ui, width: f32, height: f32) {
        let palette = ui.theme();
        let ws = &mut self.workshop;
        let (cols, card, slots) = Workshop::layout(width, height);
        if !ws.started {
            ws.slots = slots;
            ws.first_page(ui);
        }
        let compact = width < 810.;
        let busy = ws.busy();
        ui.row()
            .w_fill()
            .h(42)
            .items_center()
            .gap(if compact { 8 } else { 12 })
            .children(|ui| {
                let submit = ui
                    .text_input(&mut ws.search)
                    .placeholder("关键词、链接或 ID")
                    .clearable()
                    .w((width * 0.32).clamp(175., 320.))
                    .submitted();
                if ui
                    .button("搜索")
                    .icon(Icon::Search)
                    .primary()
                    .disabled(busy)
                    .clicked()
                    || submit && !busy
                {
                    let term = workshop::search_term(&ws.search);
                    if ws.term.is_empty() && !term.is_empty() && ws.sort == 3 {
                        ws.sort = 0;
                    }
                    ws.term = term;
                    ws.slots = slots;
                    ws.first_page(ui);
                }
                ui.spacer();
                if ws.signed {
                    if ui
                        .button("退出登录")
                        .ghost()
                        .disabled(busy)
                        .tooltip("清除此目录保存的 Steam 登录，保留壁纸")
                        .clicked()
                    {
                        ws.cancel();
                        match workshop::logout() {
                            Ok(()) => {
                                ws.signed = false;
                                ws.subscriptions = None;
                                ws.fetched = None;
                                ws.slots = slots;
                                ws.first_page(ui);
                            }
                            Err(e) => ws.error = Some(e.to_string()),
                        }
                    }
                } else if ui.button("扫码登录").disabled(busy).clicked() {
                    ws.login(ui, None);
                }
            });
        if ws.task() == Some(Task::Login) {
            ui.column()
                .fill()
                .center()
                .gap(12)
                .rounded(16)
                .bg(palette.surface)
                .children(|ui| {
                    ui.text("使用 Steam 手机应用扫码").font_bold().text_size(19);
                    if let Some(bitmap) = &ws.code {
                        let size = (height - 275.).clamp(208., 300.);
                        ui.image(bitmap).size(size, size);
                    } else {
                        ui.text("正在向 Steam 请求二维码…")
                            .text_color(palette.accent);
                    }
                    ui.text("核对设备 Serein - DepotDownloader 后确认，登录凭据仅在本机加密保存。")
                        .text_size(13)
                        .text_color(palette.muted_foreground);
                    if ws.resume.is_some() {
                        ui.text("登录成功后继续下载并应用所选壁纸")
                            .text_color(palette.accent)
                            .text_size(13);
                    }
                    if ui.button("取消登录").clicked() {
                        ws.cancel();
                    }
                });
            return;
        }
        if let Some(Task::Download(_)) = ws.task() {
            ui.row()
                .w_fill()
                .h(40)
                .gap(12)
                .items_center()
                .children(|ui| {
                    ui.text(ws.percent.map_or_else(
                        || "正在核对 Steam 权限与资源清单…".into(),
                        |p| format!("正在下载   {p}%"),
                    ))
                    .text_color(palette.accent)
                    .font_medium();
                    ui.spacer();
                    ui.text("请保持面板打开")
                        .text_color(palette.muted_foreground)
                        .text_size(13);
                    if ui.button("取消下载").small().clicked() {
                        ws.cancel();
                    }
                });
        } else {
            let mut changed = false;
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                let types = [
                    (0, TYPES[0].1),
                    (1, TYPES[1].1),
                    (2, TYPES[2].1),
                    (3, TYPES[3].1),
                ];
                changed |= ui.select(&mut ws.filters.kind, &types).w(108.).changed();
                let sorting = sort_options(!ws.term.is_empty());
                changed |= ui.select(&mut ws.sort, sorting).w(116.).changed();
                let count = ws.filters.advanced_count();
                let label = if count == 0 {
                    "更多筛选".to_string()
                } else {
                    format!("更多筛选 ({count})")
                };
                if ui.button(label).ghost().clicked() {
                    ws.more = !ws.more;
                }
                ui.spacer();
                ui.text(format!("{} 项", ws.total))
                    .text_color(palette.muted_foreground)
                    .text_size(13);
            });
            if ws.more {
                let genres = std::array::from_fn::<_, { GENRES.len() }, _>(|i| (i, GENRES[i].1));
                let sizes = std::array::from_fn::<_, { SIZES.len() }, _>(|i| (i, SIZES[i].1));
                ui.row()
                    .w_fill()
                    .rounded(8)
                    .bg(palette.surface)
                    .p(10)
                    .gap(10)
                    .items_center()
                    .children(|ui| {
                        changed |= ui.select(&mut ws.filters.genre, &genres).w(116.).changed();
                        changed |= ui.select(&mut ws.filters.size, &sizes).w(122.).changed();
                        changed |= ui.checkbox(&mut ws.filters.everyone, "全年龄").changed();
                        changed |= ui.checkbox(&mut ws.filters.approved, "官方精选").changed();
                        ui.spacer();
                        if ui
                            .button("清除筛选")
                            .small()
                            .ghost()
                            .disabled(ws.filters == Filters::default())
                            .clicked()
                        {
                            ws.filters = Filters::default();
                            changed = true;
                        }
                    });
            }
            if changed {
                ws.browse(ui, 1);
            }
        }
        if let Some(msg) = ws.catalog_error.clone() {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(msg)
                    .w_fill()
                    .text_color(Color::hex(0xffad96))
                    .text_size(13)
                    .truncate();
                if ui.button("重新加载").small().clicked() {
                    ws.browse(ui, ws.page);
                }
            });
        }
        if ws.items.is_empty() {
            ui.column()
                .fill()
                .center()
                .rounded(16)
                .bg(palette.surface)
                .gap(12)
                .children(|ui| {
                    ui.icon(Icon::Globe).size(34).text_color(palette.accent);
                    ui.text(if ws.catalog_busy() {
                        "正在连接 Steam 工坊…"
                    } else if ws.catalog_error.is_some() {
                        "暂时无法显示工坊内容"
                    } else {
                        "没有匹配的壁纸"
                    })
                    .font_medium();
                    if ws.catalog_busy() {
                        if ui.button("取消").small().clicked() {
                            ws.catalog = None;
                            ws.catalog_error = Some("查询已取消".into());
                        }
                    } else if ui.button("浏览本地项目").clicked() {
                        ws.local = true;
                    }
                });
            ws.footer(ui);
            return;
        }
        let size = card;
        let gap = 16.;
        let mut selected = None;
        ui.key(("workshop", ws.page, ws.sort, ws.filters, &ws.term), |ui| {
            ui.scroll().fill().p(3).gap(16).children(|ui| {
                for row in ws.items.chunks(cols) {
                    ui.row().gap(gap).children(|ui| {
                        for item in row {
                            let thumb = if ws.ready.contains(&item.id) {
                                self.previews.request(
                                    ui,
                                    (workshop::preview_path(item.id, item.updated), THUMBNAIL),
                                )
                            } else {
                                None
                            };
                            if cover_tile(
                                ui,
                                &item.title,
                                thumb.as_ref(),
                                size,
                                self.store.workshop_stars.contains_key(&item.id),
                            ) {
                                selected = Some(item.clone());
                            }
                        }
                    });
                }
            });
        });
        ws.footer(ui);
        if let Some(entry) = selected {
            self.open_workshop_entry(ui, entry);
        }
    }

    pub(super) fn open_workshop_entry(&mut self, ui: &mut Ui, entry: Entry) {
        let item = workshop::installed(entry.id).or_else(|| {
            self.items
                .iter()
                .find(|item| workshop::item_id(item) == Some(entry.id))
                .cloned()
        });
        self.open_preview(ui, preview::Preview::online(entry, item));
    }
}

pub(super) fn cover_tile(
    ui: &mut Ui,
    title: &str,
    thumb: Option<&Bitmap>,
    width: f32,
    starred: bool,
) -> bool {
    let height = width * 9. / 16.;
    let (_, card) = ui.column().w(width).gap(6).children_with_response(|ui| {
        ui.stack()
            .size(width, height)
            .rounded(8)
            .overflow_hidden()
            .children(|ui| {
                artwork(ui, thumb, width, height);
            });
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            ui.text(title).w_fill().truncate().font_medium();
            if starred {
                ui.icon(Icon::Heart)
                    .size(14)
                    .text_color(Color::hex(0xff849c));
            }
        });
    });
    if card.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    card.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Explicitly authorized Steam integration, requires a stopped desktop session, active test service and reviewed local originals"]
    fn workshop_owned() {
        if std::env::var("SEREIN_TEST_OWNED").as_deref() != Ok("approved") {
            return;
        }
        assert!(workshop::logged_in());
        assert!(service::Session::load().current.is_none());
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                let _ = service::send(service::STOP, None);
            }
        }
        let _guard = Restore;
        for id in [3846150629u64, 3841634015, 3858898389] {
            let expected = library::home()
                .join("target/release/data/workshop/library")
                .join(id.to_string());
            let original = library::project(&expected).expect("missing local project");
            let fresh = workshop::installed(id).is_none();
            let mut app = Panel::new();
            app.initialized = true;
            app.change_page(Page::Steam);
            app.workshop.search = id.to_string();
            app.workshop.term = id.to_string();
            let mut target = cpui::Offscreen::new(1100., 748., 1.).unwrap();
            let mut ctx = cpui::Context::new(theme(false));
            let mut frame = |app: &mut Panel, click: Option<(f32, f32)>| {
                if let Some(xy) = click {
                    ctx.input.pointer = Some(xy);
                    ctx.frame(&mut target, app);
                    ctx.input.pressed = true;
                    ctx.input.down = true;
                    ctx.frame(&mut target, app);
                    ctx.input.released = true;
                    ctx.input.down = false;
                    ctx.frame(&mut target, app);
                }
                ctx.frame(&mut target, app);
            };
            for _ in 0..3 {
                frame(&mut app, None)
            }
            let start = Instant::now();
            for step in 0..2 {
                while app.workshop.catalog_busy() {
                    assert!(start.elapsed().as_secs() < 110);
                    std::thread::sleep(Duration::from_millis(110));
                    frame(&mut app, None)
                }
                assert!(
                    app.workshop.catalog_error.is_none(),
                    "{:?}",
                    app.workshop.catalog_error
                );
                if step == 0 {
                    assert_eq!(app.workshop.items[0].id, id);
                    assert!(app.workshop.signed);
                    frame(&mut app, Some((990., 337.)));
                    if fresh {
                        assert!(app.workshop.task() == Some(Task::Download(id)));
                        eprintln!("{id} started Steam download");
                    }
                }
            }
            let item = workshop::installed(id).unwrap();
            assert_eq!(item.kind, original.kind);
            if item.kind == Kind::Web {
                assert!(app.web_consent.is_some());
                let doc = crate::project::Project::open(&item.path, item.kind).unwrap();
                let old = crate::project::Project::open(&original.path, original.kind).unwrap();
                assert!(
                    doc.entry == old.entry
                        && doc.read(&doc.entry, 8 << 20).unwrap()
                            == old.read(&old.entry, 8 << 20).unwrap()
                );
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_millis(30));
                    frame(&mut app, None)
                }
                for pt in [
                    (687., 425.),
                    (689., 418.),
                    (679., 436.),
                    (702., 406.),
                    (676., 416.),
                ] {
                    if app.web_consent.is_none() {
                        break;
                    }
                    frame(&mut app, Some(pt));
                }
                assert!(
                    app.web_consent.is_none(),
                    "web confirmation was not activated"
                );
            }
            for _ in 0..120 {
                let state = service::Session::load();
                assert!(state.error.is_empty(), "{}", state.error);
                if state.current.as_ref().is_some_and(|v| v.path == item.path)
                    && (state.note.contains("WebView2") || state.note.contains("GPU"))
                {
                    eprintln!(
                        "{id} fresh={fresh}, selected and applied {} in {:.1}s",
                        state.note,
                        start.elapsed().as_secs_f32()
                    );
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let state = service::Session::load();
            assert!(
                !state.suspended
                    && !state.note.contains("略过")
                    && (state.note.contains("GPU") || state.note.contains("WebView2"))
            );
            assert_eq!(state.current.unwrap().path, item.path);
            std::thread::sleep(Duration::from_millis(2100));
            service::send(service::STOP, None).unwrap();
        }
    }
    #[test]
    #[ignore = "Requires the compiled helper and a connection to the Steam public catalog"]
    fn workshop_live() {
        if std::env::var_os("SEREIN_TEST_PUBLIC").is_none() {
            return;
        }
        struct PublicCatalog {
            panel: Panel,
            exercise_account_worker: bool,
        }
        impl cpui::App for PublicCatalog {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.panel.ui(ui);
                if self.exercise_account_worker {
                    let ws = &mut self.panel.workshop;
                    assert!(ws.catalog_busy());
                    // The helper's local check returns Done without using a Steam account.
                    ws.launch(ui, Task::Subscriptions, json!({"op":"check"}));
                    assert!(ws.task() == Some(Task::Subscriptions));
                    assert!(ws.catalog_busy());
                    self.exercise_account_worker = false;
                }
            }
        }
        let mut app = Panel::new();
        app.session = Session::default();
        app.initialized = true;
        app.change_page(Page::Steam);
        app.workshop.filters.kind = 1;
        app.workshop.filters.genre = 1;
        app.workshop.filters.size = 1;
        app.workshop.more = true;
        app.workshop.search = "mountain".into();
        app.workshop.term = app.workshop.search.clone();
        let mut test = PublicCatalog {
            panel: app,
            exercise_account_worker: true,
        };
        let start = Instant::now();
        for (label, w, h) in [("online", 1100, 748), ("online-small", 800, 540)] {
            let mut target = cpui::Offscreen::new(w as f32, h as f32, 1.).unwrap();
            let mut ctx = cpui::Context::new(theme(false));
            for _ in 0..3 {
                ctx.frame(&mut target, &mut test);
            }
            while {
                let app = &test.panel;
                app.workshop.catalog_busy()
                    || app.workshop.task().is_some()
                    || (app.workshop.catalog_error.is_none()
                        && app.previews.cache.values().all(|v| v.is_none()))
            } {
                assert!(start.elapsed().as_secs() < 90, "Steam query timed out");
                std::thread::sleep(Duration::from_millis(120));
                ctx.frame(&mut target, &mut test);
            }
            let app = &test.panel;
            assert!(app.workshop.error().is_none(), "{:?}", app.workshop.error());
            assert!(
                app.workshop.catalog_error.is_none(),
                "{:?}",
                app.workshop.catalog_error
            );
            assert!(app.workshop.total > 0 && !app.workshop.ready.is_empty());
            assert!(app.workshop.items.iter().all(|i| i.media == "Scene"));
            for _ in 0..6 {
                std::thread::sleep(Duration::from_millis(60));
                ctx.frame(&mut target, &mut test);
            }
            let snap = target.snapshot();
            let mut rgb = format!("P6\n{} {}\n255\n", snap.width, snap.height).into_bytes();
            for p in &snap.pixels {
                rgb.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
            }
            std::fs::write(
                std::env::temp_dir().join(format!("serein-{label}.ppm")),
                rgb,
            )
            .unwrap();
            assert!(
                test.panel
                    .workshop
                    .items
                    .iter()
                    .all(|item| item.resolution == "1920 x 1080")
            );
        }
        let app = &test.panel;
        eprintln!(
            "Steam returned {} items, {} covers",
            app.workshop.items.len(),
            app.workshop.ready.len()
        );
    }
}
