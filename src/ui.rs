use crate::{
    analysis::{Bucket, CHARTS, ChartKind, DetailRequest, DetailScope, Node, Snapshot, UsageTree},
    collector::{self, Health},
    database,
    model::{self, Activity, CATEGORIES, DEFAULTS, Rule, Settings},
    native, store,
    workspace::{self, Card, Preview},
};
use anyhow::{Context, Result};
use chrono::{Datelike, Local, NaiveDate, TimeZone};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

fn point_select<T: PartialEq>(
    ui: &mut egui::Ui,
    value: &mut T,
    choice: T,
    label: impl Into<egui::WidgetText>,
) -> egui::Response {
    ui.selectable_value(value, choice, label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn check(ui: &mut egui::Ui, value: &mut bool, label: &str) -> egui::Response {
    check_box(ui, value, label, false)
}

fn setting_check(ui: &mut egui::Ui, value: &mut bool, label: &str) -> egui::Response {
    check_box(ui, value, label, true)
}

fn check_box(ui: &mut egui::Ui, value: &mut bool, label: &str, full_row: bool) -> egui::Response {
    let p = Palette::new(!ui.visuals().dark_mode);
    let ink = if ui.is_enabled() { p.ink } else { p.muted };
    let text = ui.painter().layout(
        label.into(),
        FontId::proportional(13.5),
        ink,
        (ui.available_width() - 34.).max(30.),
    );
    let width = if full_row {
        ui.available_width()
    } else {
        text.size().x + 34.
    };
    let size = Vec2::new(width, (text.size().y + 8.).max(30.));
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *value, label)
    });
    let painter = ui.painter();
    if response.is_pointer_button_down_on() {
        painter.rect_filled(rect, 6., p.selected);
    } else if response.hovered() && ui.is_enabled() {
        painter.rect_filled(rect, 6., p.raised);
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            6.,
            Stroke::new(1., p.accent),
            egui::StrokeKind::Inside,
        );
    }
    let indicator = Rect::from_center_size(
        Pos2::new(rect.left() + 14., rect.center().y),
        Vec2::splat(17.),
    );
    let fill = if *value && ui.is_enabled() {
        p.accent
    } else {
        p.raised
    };
    let edge = if response.hovered() || *value {
        p.accent
    } else {
        p.muted
    };
    painter.rect_filled(indicator, 4., fill);
    painter.rect_stroke(
        indicator,
        4.,
        Stroke::new(1., edge),
        egui::StrokeKind::Inside,
    );
    if *value {
        let c = indicator.center();
        painter.add(egui::Shape::line(
            vec![
                c + Vec2::new(-4., 0.),
                c + Vec2::new(-1., 3.),
                c + Vec2::new(4.5, -3.5),
            ],
            Stroke::new(1.8, if ui.is_enabled() { p.back } else { p.muted }),
        ));
    }
    painter.galley(
        Pos2::new(rect.left() + 29., rect.center().y - text.size().y / 2.),
        text,
        ink,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn dialog<T>(
    ctx: &egui::Context,
    p: Palette,
    id: &str,
    title: &str,
    content: impl FnOnce(&mut egui::Ui) -> T,
) -> egui::ModalResponse<T> {
    let width = (ctx.content_rect().width() - 68.).clamp(220., 458.);
    egui::Modal::new(egui::Id::unique(id))
        .backdrop_color(Color32::from_black_alpha(145))
        .frame(
            egui::Frame::new()
                .stroke(Stroke::new(1., p.line))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 8],
                    blur: 26,
                    spread: 1,
                    color: Color32::from_black_alpha(95),
                })
                .fill(p.surface)
                .inner_margin(20)
                .corner_radius(12),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.set_max_width(width);
            ui.label(RichText::new(title).font(heading_font(20.)));
            ui.add_space(9.);
            content(ui)
        })
}

pub const PROJECT_URL: &str = "https://github.com/MarinoLinic/tools-daymark";

pub fn color(category: &str, light: bool) -> Color32 {
    let c = model::category_rgb(category, light);
    Color32::from_rgb(c[0], c[1], c[2])
}
fn category_text(category: &str, light: bool) -> Color32 {
    let tint = color(category, light);
    // Keep custom category labels readable on light controls and panels.
    if light {
        tint.lerp_to_gamma(Palette::new(true).ink, 0.45)
    } else {
        tint
    }
}
fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Overview,
    Activity,
    Usage,
    Charts,
    Categories,
    Renames,
    Archives,
    Data,
    Settings,
}
pub const PAGES: [(Page, &str); 9] = [
    (Page::Overview, "Overview"),
    (Page::Activity, "Activity"),
    (Page::Usage, "Usage"),
    (Page::Charts, "Charts"),
    (Page::Categories, "Categories"),
    (Page::Renames, "Renames"),
    (Page::Archives, "Archives"),
    (Page::Data, "Data"),
    (Page::Settings, "Settings"),
];
#[derive(Clone, Copy)]
pub struct Palette {
    pub back: Color32,
    rail: Color32,
    selected: Color32,
    pub surface: Color32,
    pub raised: Color32,
    pub line: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub accent: Color32,
}
impl Palette {
    pub fn new(light: bool) -> Self {
        if light {
            Self {
                back: rgb(249, 250, 252),
                rail: rgb(239, 243, 248),
                selected: rgb(222, 234, 252),
                surface: Color32::WHITE,
                raised: rgb(233, 239, 247),
                line: rgb(203, 213, 227),
                ink: rgb(22, 29, 42),
                muted: rgb(65, 81, 105),
                accent: rgb(23, 81, 156),
            }
        } else {
            Self {
                back: rgb(13, 15, 19),
                rail: rgb(17, 20, 25),
                selected: rgb(33, 44, 62),
                surface: rgb(22, 26, 33),
                raised: rgb(30, 36, 45),
                line: rgb(48, 57, 70),
                ink: rgb(236, 240, 247),
                muted: rgb(157, 170, 191),
                accent: rgb(146, 187, 250),
            }
        }
    }
}
pub fn configure(ctx: &egui::Context, light: bool) {
    let p = Palette::new(light);
    let mut style = egui::Style {
        visuals: if light {
            egui::Visuals::light()
        } else {
            egui::Visuals::dark()
        },
        animation_time: 0.,
        scroll_animation: egui::style::ScrollAnimation::none(),
        ..Default::default()
    };
    style.interaction.selectable_labels = false;
    style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    style.interaction.tooltip_delay = 0.;
    style.interaction.tooltip_grace_time = 0.;
    style.interaction.show_tooltips_only_when_still = false;
    style.visuals.panel_fill = p.back;
    style.visuals.window_fill = p.surface;
    style.visuals.extreme_bg_color = p.raised;
    style.visuals.override_text_color = Some(p.ink);
    style.visuals.widgets.noninteractive.bg_fill = p.surface;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., p.line);
    style.visuals.widgets.inactive.bg_fill = p.raised;
    style.visuals.widgets.inactive.weak_bg_fill = p.raised;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1., p.line);
    style.visuals.widgets.hovered.bg_fill = p.raised;
    style.visuals.widgets.hovered.weak_bg_fill = p.raised;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1., p.accent);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1., p.ink);
    style.visuals.widgets.open.bg_fill = p.surface;
    style.visuals.widgets.open.weak_bg_fill = p.rail;
    style.visuals.widgets.open.bg_stroke = Stroke::new(1., p.line);
    style.visuals.widgets.active.bg_fill = p.selected;
    style.visuals.widgets.active.weak_bg_fill = p.selected;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1., p.accent);
    style.visuals.selection.bg_fill = p.selected;
    style.visuals.selection.stroke = Stroke::new(1., p.accent);
    style.visuals.window_stroke = Stroke::new(1., p.line);
    style.visuals.window_corner_radius = 12.into();
    style.visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 5],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(55),
    };
    style.spacing.item_spacing = Vec2::new(10., 8.);
    style.spacing.button_padding = Vec2::new(12., 7.);
    style.spacing.interact_size = Vec2::new(40., 32.);
    style.spacing.scroll.kinetic.rubber_band = false;
    style.spacing.scroll.kinetic.decay_time = 0.;
    style.spacing.scroll.fade.strength = 0.;
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, heading_font(29.));
    let theme = if light {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    };
    ctx.set_theme(theme);
    ctx.set_style_of(theme, style);
}
pub fn heading_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("Daymark heading".into()))
}
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/segoeui.ttf") {
        fonts
            .font_data
            .insert("Segoe UI".into(), egui::FontData::from_owned(bytes).into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "Segoe UI".into());
    }
    let mut headings = fonts.families[&egui::FontFamily::Proportional].clone();
    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/seguisb.ttf") {
        fonts.font_data.insert(
            "Segoe UI Semibold".into(),
            egui::FontData::from_owned(bytes).into(),
        );
        headings.insert(0, "Segoe UI Semibold".into());
    }
    fonts.families.insert(heading_font(1.).family, headings);
    ctx.set_fonts(fonts);
}
#[derive(Clone)]
struct TableRow {
    label: String,
    category: String,
    seconds: f64,
    detail: String,
    kind: String,
    pattern: String,
    title: Option<Arc<str>>,
    video: Option<Arc<crate::youtube::Video>>,
}
#[derive(Default)]
struct DatabaseView {
    months: Vec<String>,
    month: String,
    offset: usize,
    page: database::Page,
    schema: Vec<String>,
    selected: Option<usize>,
    initialized: bool,
    applied_filter: String,
    limit: usize,
}
enum Job {
    Database(DatabaseView),
    Sql(Result<database::SqlResult, String>),
    Details {
        generation: u64,
        data: DetailData,
    },
    Loaded {
        generation: u64,
        source_revision: u64,
        rows: Arc<Vec<Arc<Activity>>>,
        snapshot: Snapshot,
        tree: Option<UsageTree>,
        table: Vec<TableRow>,
        warnings: Vec<String>,
        bytes: u64,
        background: Option<f64>,
    },
    Done(String),
    Removal(PathBuf, Result<store::RemovalReport>),
    Exported {
        folder: PathBuf,
        from: i64,
        to: i64,
        remove: bool,
    },
    Error(String),
}
pub struct DetailData {
    pub snapshot: Snapshot,
    tree: UsageTree,
    flat: Vec<usize>,
    expanded: HashSet<u64>,
    collapsed: HashSet<u64>,
}
impl DetailData {
    fn build(source: Snapshot, request: DetailRequest) -> Self {
        let snapshot = source.select(&request);
        let tree = UsageTree::build(&snapshot, "Details", "");
        let expanded = HashSet::new();
        let collapsed = HashSet::new();
        let flat = tree.visible(2, &expanded, &collapsed, 0.);
        Self {
            snapshot,
            tree,
            flat,
            expanded,
            collapsed,
        }
    }
}
pub struct DetailPanel {
    generation: u64,
    pub title: String,
    category: Option<Arc<str>>,
    pub data: Option<DetailData>,
    presented: bool,
    hover_origin: Option<Pos2>,
}
#[derive(Default)]
struct RenameDraft {
    source: String,
    name: String,
    editing: bool,
    error: String,
}

#[derive(Default)]
struct ExclusionDraft {
    domain: String,
    error: String,
}

struct PendingArchive {
    folder: PathBuf,
    from: i64,
    to: i64,
}
#[derive(Clone)]
pub struct Editor {
    pub original: Option<usize>,
    pub kind: String,
    pub pattern: String,
    pub title_domain: String,
    pub category: String,
    pub keep: bool,
    pub exclude: bool,
}
#[derive(Clone, Copy)]
pub struct ScrollProbe {
    pub viewport: Rect,
    pub content: Vec2,
    pub offset: Vec2,
    pub overscroll: Vec2,
}
const ACTIVITY_ROW_HEIGHT: f32 = 36.;
const USAGE_ROW_HEIGHT: f32 = 32.;
const RULE_ROW_HEIGHT: f32 = 39.;

// show_rows adds inter-row spacing itself. Separators must be painted inside
// this fixed rectangle, never allocated as additional layout items.
fn table_row(ui: &mut egui::Ui, height: f32, contents: impl FnOnce(&mut egui::Ui)) {
    let row = ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), height),
        Layout::left_to_right(Align::Center),
        contents,
    );
    let rect = row.response.rect;
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1., ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
}

fn left_cell(ui: &mut egui::Ui, width: f32, height: f32, text: RichText) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, height),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_width(width);
            ui.add(egui::Label::new(text).truncate());
        },
    );
}

fn overview_row(
    ui: &mut egui::Ui,
    p: Palette,
    label: &str,
    duration: &str,
    tint: Color32,
    share: Option<f32>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(
            ui.available_width(),
            if share.is_some() { 36. } else { 32. },
        ),
        Sense::click(),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let paint = ui.painter();
    if response.hovered() || response.has_focus() {
        paint.rect_filled(rect, 5., p.raised);
    }
    let center = rect.center().y - if share.is_some() { 3. } else { 0. };
    let font = egui::FontId::proportional(13.);
    let time = paint.layout_no_wrap(duration.to_owned(), font.clone(), p.muted);
    let right = rect.right() - 10.;
    paint.galley(
        egui::pos2(right - time.size().x, center - time.size().y / 2.),
        time.clone(),
        p.muted,
    );
    paint.circle_filled(egui::pos2(rect.left() + 13., center), 3.5, tint);
    let mut job = egui::text::LayoutJob::simple(
        label.to_owned(),
        font,
        p.ink,
        (right - time.size().x - rect.left() - 35.).max(1.),
    );
    job.wrap.max_rows = 1;
    let name = paint.layout_job(job);
    paint.galley(
        egui::pos2(rect.left() + 25., center - name.size().y / 2.),
        name,
        p.ink,
    );
    if let Some(share) = share {
        let track = Rect::from_min_max(
            egui::pos2(rect.left() + 10., rect.bottom() - 8.),
            egui::pos2(right, rect.bottom() - 5.),
        );
        paint.rect_filled(
            track,
            1.,
            if response.hovered() { p.line } else { p.raised },
        );
        paint.rect_filled(
            Rect::from_min_size(
                track.min,
                Vec2::new(track.width() * share.clamp(0., 1.), track.height()),
            ),
            1.,
            tint,
        );
    }
    response
}
const INSPECTOR_WIDTH: f32 = 306.;
const DETAIL_ROW_HEIGHT: f32 = 43.;

fn app_count(count: usize) -> String {
    format!("{count} {}", if count == 1 { "app" } else { "apps" })
}

#[derive(Default)]
struct OverviewSelection {
    card: Option<Card>,
    request: Option<DetailRequest>,
}

impl OverviewSelection {
    fn observe(
        &mut self,
        row: &egui::Response,
        title: &str,
        context: &str,
        duration: String,
        share: f64,
        tint: Color32,
    ) {
        if row.hovered() || (row.has_focus() && self.card.is_none()) {
            self.card = Some(Card {
                id: row.id,
                rect: row.rect,
                hovered: row.hovered(),
                title: title.into(),
                context: context.into(),
                duration,
                share: format!("{:.0}% of range", share * 100.),
                tint,
            });
        }
    }
}

pub struct DaymarkUi {
    pub settings: Settings,
    pub root: PathBuf,
    pub page: Page,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub idle: bool,
    pub category: String,
    pub chart: ChartKind,
    pub(crate) overview_chart: ChartKind,
    pub snapshot: Snapshot,
    pub rows: Arc<Vec<Arc<Activity>>>,
    pub usage: UsageTree,
    pub group: String,
    pub search: String,
    pub minimum: f64,
    pub levels: usize,
    pub expanded: HashSet<u64>,
    pub collapsed: HashSet<u64>,
    pub flat: Vec<usize>,
    table: Vec<TableRow>,
    pub(crate) activity_mode: usize,
    activity_search: String,
    health: Health,
    last_health: Instant,
    last_refresh: Instant,
    bytes: u64,
    pub(crate) background: Option<f64>,
    warnings: Vec<String>,
    job: Option<Receiver<Job>>,
    pending_reload: bool,
    source_revision: u64,
    loaded_source_revision: Option<u64>,
    snapshot_source_revision: Option<u64>,
    report_rules: Vec<Rule>,
    debounce: Instant,
    generation: u64,
    applied_generation: u64,
    notice: String,
    feedback: Option<(String, Instant)>,
    pub(crate) editor: Option<Editor>,
    preview: Preview,
    pub(crate) motion: bool,
    pending_archive: Option<PendingArchive>,
    archive_error: Option<String>,
    database: DatabaseView,
    rename_search: String,
    rename_editor: Option<RenameDraft>,
    exclusion_editor: Option<ExclusionDraft>,
    database_limit: usize,
    database_query: String,
    database_find_at: Option<Instant>,
    pub(crate) sql_tab: bool,
    pub(crate) sql: String,
    pub(crate) sql_result: Option<Result<database::SqlResult, String>>,
    pub proof: bool,
    pub probes: HashMap<String, Rect>,
    pub scroll_probe: Option<ScrollProbe>,
    pub details: Option<DetailPanel>,
    leaving_detail: Option<DetailPanel>,
    detail_generation: u64,
    pending_detail: Option<(u64, Snapshot, DetailRequest)>,
    startup: bool,
    paused: bool,
    quit: Option<native::Handle>,
}
impl DaymarkUi {
    pub fn new(proof: bool) -> Result<Self> {
        Ok(Self::with_settings(
            Settings::load()?,
            Settings::root(),
            proof,
        ))
    }
    pub fn fixture(root: PathBuf) -> Self {
        Self::with_settings(Settings::default(), root, true)
    }
    fn with_settings(settings: Settings, root: PathBuf, proof: bool) -> Self {
        let date = Local::now().date_naive();
        let rows = Arc::new(vec![]);
        let snapshot = Snapshot::new(&rows, &settings, date, date, false, "All categories", "");
        let usage = UsageTree::build(&snapshot, "Apps", "");
        Self {
            root,
            settings,
            page: Page::Overview,
            from: date,
            to: date,
            idle: false,
            category: "All categories".into(),
            chart: ChartKind::Categories,
            overview_chart: ChartKind::Hours,
            snapshot,
            rows,
            usage,
            group: "Apps".into(),
            search: String::new(),
            minimum: 0.,
            levels: 2,
            expanded: HashSet::new(),
            collapsed: HashSet::new(),
            flat: vec![0],
            table: vec![],
            activity_mode: 0,
            activity_search: String::new(),
            health: Health::default(),
            last_health: Instant::now() - Duration::from_secs(3),
            last_refresh: Instant::now(),
            bytes: 0,
            background: None,
            warnings: vec![],
            job: None,
            pending_reload: !proof,
            source_revision: 0,
            loaded_source_revision: None,
            snapshot_source_revision: None,
            report_rules: vec![],
            debounce: Instant::now() - Duration::from_secs(1),
            generation: 0,
            applied_generation: 0,
            notice: String::new(),
            feedback: None,
            editor: None,
            preview: Preview::default(),
            motion: proof || workspace::allows_motion(),
            pending_archive: None,
            archive_error: None,
            database: DatabaseView::default(),
            rename_search: String::new(),
            rename_editor: None,
            exclusion_editor: None,
            database_limit: database::PAGE_SIZE,
            database_query: String::new(),
            database_find_at: None,
            sql_tab: false,
            sql: "SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL;".into(),
            sql_result: None,
            proof,
            probes: HashMap::new(),
            scroll_probe: None,
            details: None,
            leaving_detail: None,
            detail_generation: 0,
            pending_detail: None,
            startup: !proof && native::startup_enabled(),
            paused: false,
            quit: if proof {
                None
            } else {
                Some(native::ui_quit_event())
            },
        }
    }
    pub fn request(&mut self, source: bool) {
        self.generation += 1;
        self.pending_reload = true;
        if source {
            self.source_revision += 1;
        }
        self.debounce = Instant::now();
    }
    fn open_details(&mut self, source: Snapshot, request: DetailRequest) {
        self.detail_generation += 1;
        let title = request.label.clone();
        let category = request.category.clone().or_else(|| {
            if let DetailScope::Category(category) = &request.scope {
                Some(category.clone())
            } else {
                None
            }
        });
        let data = if self.proof {
            Some(DetailData::build(source.clone(), request.clone()))
        } else {
            None
        };
        self.leaving_detail = None;
        self.details = Some(DetailPanel {
            generation: self.detail_generation,
            title,
            category,
            data,
            presented: false,
            hover_origin: None,
        });
        if !self.proof {
            self.pending_detail = Some((self.detail_generation, source, request));
            self.start_pending_detail();
        }
    }
    fn start_pending_detail(&mut self) {
        if self.job.is_none()
            && let Some((generation, source, request)) = self.pending_detail.take()
        {
            self.spawn_job(move || {
                Ok(Job::Details {
                    generation,
                    data: DetailData::build(source, request),
                })
            });
        }
    }
    fn open_chart_details(&mut self, kind: ChartKind, hit: ChartHover) {
        if !hit.clicked {
            return;
        }
        let bucket = self.snapshot.buckets(kind)[hit.bucket_index].clone();
        self.open_details(
            self.snapshot.clone(),
            DetailRequest {
                label: bucket.label,
                scope: bucket.scope,
                category: hit.category.map(Into::into),
            },
        );
    }
    fn observe_scroll<R>(&mut self, output: &egui::scroll_area::ScrollAreaOutput<R>) {
        if self.proof {
            self.scroll_probe = Some(ScrollProbe {
                viewport: output.inner_rect,
                content: output.content_size,
                offset: output.state.unclamped_offset(),
                overscroll: output.state.overscroll(),
            });
        }
    }
    pub fn range(&self) -> Result<(i64, i64)> {
        date_range(self.from, self.to)
    }
    pub fn review_storage_size(&mut self) {
        self.bytes = store::disk_size(&self.root.join("data"));
    }
    pub fn recompute_proof(&mut self) {
        self.snapshot = Snapshot::new(
            &self.rows,
            &self.settings,
            self.from,
            self.to,
            self.idle,
            &self.category,
            &self.notice,
        );
        self.usage = UsageTree::build(&self.snapshot, &self.group, &self.search);
        self.flat = self
            .usage
            .visible(self.levels, &self.expanded, &self.collapsed, self.minimum);
        self.table = table_rows(&self.snapshot, self.activity_mode, &self.activity_search);
    }
    fn poll(&mut self, ctx: &egui::Context) {
        if self.proof {
            return;
        }
        if self.quit.as_ref().is_some_and(native::signalled) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.last_health.elapsed() > Duration::from_secs(2) {
            let (health, pause) = collector::status(&self.root);
            self.health = health;
            self.paused = pause.manual;
            self.last_health = Instant::now();
        }
        let finished = self
            .job
            .as_ref()
            .and_then(|receiver| match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Job::Error("Report worker stopped unexpectedly.".into()))
                }
            });
        if let Some(result) = finished {
            self.job = None;
            match result {
                Job::Details { generation, data } => {
                    if let Some(panel) = &mut self.details
                        && panel.generation == generation
                    {
                        panel.data = Some(data);
                    }
                }
                Job::Loaded {
                    generation,
                    source_revision,
                    rows,
                    snapshot,
                    tree,
                    table,
                    warnings,
                    bytes,
                    background,
                } => {
                    if source_revision == self.source_revision {
                        self.rows = rows;
                        self.warnings = warnings;
                        self.loaded_source_revision = Some(source_revision);
                    }
                    if generation == self.generation {
                        self.applied_generation = generation;
                        self.snapshot_source_revision = Some(source_revision);
                        self.report_rules.clone_from(&self.settings.rules);
                        self.snapshot = snapshot;
                        if let Some(tree) = tree {
                            self.usage = tree;
                            self.flat = self.usage.visible(
                                self.levels,
                                &self.expanded,
                                &self.collapsed,
                                self.minimum,
                            )
                        }
                        self.table = table;
                        self.bytes = bytes;
                        self.background = background;
                        self.last_refresh = Instant::now();
                    }
                }
                Job::Done(message) => {
                    self.feedback = Some((message, Instant::now() + Duration::from_secs(6)));
                    self.request(true)
                }
                Job::Removal(folder, result) => {
                    // A later failure can still leave earlier months committed.
                    self.database.initialized = false;
                    self.request(true);
                    match result {
                        Ok(report) => {
                            self.feedback = Some((
                                format!("{report}. Compaction complete. {}", folder.display()),
                                Instant::now() + Duration::from_secs(6),
                            ));
                        }
                        Err(error) => {
                            self.archive_error = Some(format!(
                                "{error:#}\n\nArchive retained at {}",
                                folder.display()
                            ));
                        }
                    }
                }
                Job::Exported {
                    folder,
                    from,
                    to,
                    remove,
                } => {
                    if remove {
                        self.pending_archive = Some(PendingArchive { folder, from, to })
                    } else {
                        self.feedback = Some((
                            format!("Archive verified: {}", folder.display()),
                            Instant::now() + Duration::from_secs(6),
                        ));
                    }
                }
                Job::Database(view) => {
                    self.notice.clear();
                    self.database = view;
                }
                Job::Sql(result) => self.sql_result = Some(result),
                Job::Error(error) => self.notice = error,
            }
            ctx.request_repaint();
        }
        if self.last_refresh.elapsed() > Duration::from_secs(15)
            && !self.pending_reload
            && self.job.is_none()
            && self.to >= Local::now().date_naive()
            && self.from <= self.to
            && matches!(self.page, Page::Overview | Page::Activity | Page::Charts)
        {
            self.pending_reload = true;
            self.source_revision += 1;
        }
        self.start_pending_detail();
        if self.pending_reload
            && self.job.is_none()
            && self.debounce.elapsed() > Duration::from_millis(90)
        {
            let (from, to) = match self.range() {
                Ok(r) => r,
                Err(e) => {
                    self.notice = e.to_string();
                    self.pending_reload = false;
                    return;
                }
            };
            let settings = self.settings.clone();
            let root = self.root.join("data");
            let background_root = self.root.join("background-media");
            let cached = self.rows.clone();
            let source_revision = self.source_revision;
            let source = self.loaded_source_revision != Some(source_revision);
            let start = self.from;
            let end = self.to;
            let idle = self.idle;
            let category = self.category.clone();
            let group = self.group.clone();
            let search = self.search.clone();
            let page = self.page;
            let cached_snapshot = (!source
                && self.snapshot_source_revision == Some(source_revision)
                && self.snapshot.from == start
                && self.snapshot.to == end
                && self.snapshot.include_idle == idle
                && self.snapshot.filter == category
                && self.report_rules == settings.rules)
                .then(|| self.snapshot.clone());
            let activity_mode = self.activity_mode;
            let activity_search = self.activity_search.clone();
            let warnings = self.warnings.clone();
            let generation = self.generation;
            let (sender, receiver) = mpsc::sync_channel(1);
            self.job = Some(receiver);
            self.pending_reload = false;
            let context = ctx.clone();
            std::thread::spawn(move || {
                let result = if source {
                    let result = store::read(&root, &settings, from, to, true);
                    (
                        Arc::new(result.rows.into_iter().map(Arc::new).collect()),
                        result.warnings,
                    )
                } else {
                    (cached, warnings)
                };
                let snapshot = cached_snapshot.unwrap_or_else(|| {
                    Snapshot::new(
                        &result.0,
                        &settings,
                        start,
                        end,
                        idle,
                        &category,
                        if result.1.is_empty() {
                            ""
                        } else {
                            "Some archive data is unavailable."
                        },
                    )
                });
                let charts: &[ChartKind] = match page {
                    Page::Overview => &[ChartKind::Hours, ChartKind::Apps],
                    Page::Charts => &[
                        ChartKind::Categories,
                        ChartKind::OverTime,
                        ChartKind::Hours,
                        ChartKind::Apps,
                        ChartKind::Websites,
                    ],
                    _ => &[],
                };
                for &kind in charts {
                    snapshot.buckets(kind);
                }
                let tree =
                    (page == Page::Usage).then(|| UsageTree::build(&snapshot, &group, &search));
                let table = if page == Page::Activity {
                    table_rows(&snapshot, activity_mode, &activity_search)
                } else {
                    vec![]
                };
                let background = (page == Page::Overview && background_root.is_dir())
                    .then(|| {
                        let media = store::read(&background_root, &settings, from, to, false);
                        media.warnings.is_empty().then(|| {
                            media
                                .rows
                                .iter()
                                .map(|a| (a.end - a.start) as f64 / 1000.)
                                .sum()
                        })
                    })
                    .flatten();
                let _ = sender.send(Job::Loaded {
                    generation,
                    source_revision,
                    rows: result.0,
                    snapshot,
                    tree,
                    table,
                    warnings: result.1,
                    bytes: store::disk_size(&root),
                    background,
                });
                context.request_repaint();
            });
        }
        ctx.request_repaint_after(if self.job.is_some() {
            Duration::from_millis(100)
        } else if self.pending_reload {
            Duration::from_millis(90)
                .saturating_sub(self.debounce.elapsed())
                .max(Duration::from_millis(10))
        } else {
            Duration::from_secs(2)
        });
    }
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let p = Palette::new(self.settings.light_mode);
        self.probes.clear();
        self.scroll_probe = None;
        if self.editor.is_none()
            && self.rename_editor.is_none()
            && self.exclusion_editor.is_none()
            && self.pending_archive.is_none()
            && self.archive_error.is_none()
            && self.database.selected.is_none()
            && ctx.input(|input| input.key_pressed(egui::Key::Escape))
        {
            self.dismiss_details(&ctx);
        }
        egui::Panel::left("sidebar")
            .exact_size(153.)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.rail).inner_margin(14))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(28.), Sense::hover());
                    draw_logo(ui.painter(), mark.min, p.accent, 28.);
                    let (word, _) = ui.allocate_exact_size(Vec2::new(91., 28.), Sense::hover());
                    ui.painter().text(
                        word.left_center(),
                        Align2::LEFT_CENTER,
                        "Daymark",
                        heading_font(19.),
                        p.ink,
                    );
                    self.probes.insert("wordmark".into(), word);
                });
                ui.add_space(19.);
                ui.label(RichText::new("Reports").size(11.).color(p.muted));
                let mut selected_rect = None;
                for (page, label) in PAGES {
                    if page == Page::Categories {
                        ui.add_space(9.);
                        ui.separator();
                        ui.add_space(5.);
                        ui.label(RichText::new("Workspace").size(11.).color(p.muted));
                    }
                    let (rect, response) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 34.), Sense::click());
                    response
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
                    if response.clicked() && self.page != page {
                        self.dismiss_details(&ctx);
                        self.leaving_detail = None;
                        self.page = page;
                        self.preview = Preview::default();
                        if self.proof {
                            self.recompute_proof();
                        } else {
                            self.request(false);
                        }
                    }
                    let selected = self.page == page;
                    if selected {
                        selected_rect = Some(rect);
                    }
                    if selected || response.hovered() || response.is_pointer_button_down_on() {
                        ui.painter().rect_filled(
                            rect,
                            7.,
                            if selected || response.is_pointer_button_down_on() {
                                p.selected
                            } else {
                                p.raised
                            },
                        );
                    }
                    if response.has_focus() {
                        ui.painter().rect_stroke(
                            rect,
                            7.,
                            Stroke::new(1., p.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    workspace::nav_icon(
                        ui.painter(),
                        rect.left_center() + Vec2::new(20., 0.),
                        page,
                        if selected { p.accent } else { p.muted },
                    );
                    ui.painter().text(
                        rect.left_center() + Vec2::new(36., 0.),
                        Align2::LEFT_CENTER,
                        label,
                        if selected {
                            heading_font(14.)
                        } else {
                            FontId::proportional(14.)
                        },
                        p.ink,
                    );
                    response.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if self.proof {
                        self.probes.insert(format!("nav-{label}"), rect);
                    }
                }
                if let Some(rect) = selected_rect {
                    let y = if self.motion {
                        ctx.animate_value_with_time(
                            egui::Id::unique("navigation-marker"),
                            rect.center().y,
                            0.16,
                        )
                    } else {
                        rect.center().y
                    };
                    ui.painter().rect_filled(
                        Rect::from_center_size(Pos2::new(rect.left() + 3., y), Vec2::new(3., 17.)),
                        2.,
                        p.accent,
                    );
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    let paused = self.paused;
                    if (native::TRACKING_AVAILABLE || self.proof)
                        && ui
                            .add_sized(
                                [ui.available_width(), 35.],
                                egui::Button::new(if paused {
                                    "Resume tracking"
                                } else {
                                    "Pause tracking"
                                }),
                            )
                            .clicked()
                        && !self.proof
                    {
                        if let Err(e) = collector::set_tracking_control(
                            &self.root,
                            &collector::Control {
                                paused: !paused,
                                until_ms: None,
                            },
                        ) {
                            self.notice = format!("{e:#}")
                        } else {
                            self.paused = !paused;
                        }
                    }
                    ui.label(
                        RichText::new(format!(
                            "{:.1} MB · no expiry",
                            self.bytes as f64 / 1048576.
                        ))
                        .size(11.)
                        .color(p.muted),
                    );
                    ui.label(RichText::new("Local storage").strong());
                    ui.separator();
                });
            });
        let mut inspector_bounds = Rect::NOTHING;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.back).inner_margin(22))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let title = PAGES.iter().find(|(page, _)| *page == self.page).unwrap().1;
                    ui.label(RichText::new(title).font(heading_font(22.)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(if self.proof {
                                "Read-only review"
                            } else if self.health.status.is_empty() {
                                "Connecting"
                            } else {
                                &self.health.status
                            })
                            .size(12.)
                            .color(if self.health.error.is_empty() {
                                p.muted
                            } else {
                                color("Games", self.settings.light_mode)
                            }),
                        );
                    });
                });
                ui.add_space(7.);
                ui.separator();
                ui.add_space(4.);
                if matches!(
                    self.page,
                    Page::Overview | Page::Activity | Page::Usage | Page::Charts
                ) {
                    self.date_bar(ui);
                    ui.add_space(9.);
                }
                let footer_height = 27.;
                let height = (ui.available_height() - footer_height).max(100.);
                let body = ui.available_rect_before_wrap();
                let wide = ctx.input(|input| input.content_rect().width() >= 1120.);
                let inspector_width = if wide {
                    INSPECTOR_WIDTH
                } else {
                    (body.width() * 0.49).clamp(280., 356.)
                }
                .min(body.width());
                inspector_bounds = Rect::from_min_size(
                    Pos2::new(body.right() - inspector_width, body.top()),
                    Vec2::new(inspector_width, height),
                );
                let reserved = if wide
                    && self.page != Page::Overview
                    && (self.details.is_some() || self.leaving_detail.is_some())
                {
                    inspector_width + 12.
                } else {
                    0.
                };
                ui.allocate_ui_with_layout(
                    Vec2::new(body.width() - reserved, height),
                    Layout::top_down(Align::LEFT),
                    |ui| match self.page {
                        Page::Overview => self.overview(ui),
                        Page::Activity => self.activity(ui),
                        Page::Usage => self.usage_view(ui),
                        Page::Charts => self.charts(ui),
                        Page::Categories => self.categories(ui),
                        Page::Renames => self.renames(ui),
                        Page::Archives => self.archives(ui),
                        Page::Data => self.database_view(ui),
                        Page::Settings => self.settings_view(ui),
                    },
                );
                ui.add_space(7.);
                let message = if !self.health.error.is_empty() {
                    &self.health.error
                } else if !self.warnings.is_empty() {
                    &self.warnings[0]
                } else if let Some((message, deadline)) = &self.feedback
                    && *deadline > Instant::now()
                {
                    ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
                    message
                } else if !self.notice.is_empty() {
                    &self.notice
                } else if self.job.is_some() {
                    "Loading…"
                } else {
                    "Saved on this PC"
                };
                ui.add(
                    egui::Label::new(RichText::new(message).size(11.).color(p.muted)).truncate(),
                );
            });
        if inspector_bounds.is_positive() {
            self.details_inspector(&ctx, inspector_bounds);
        }
        self.edit_dialog(&ctx);
        self.rename_dialog(&ctx);
        self.exclusion_dialog(&ctx);
        self.record_dialog(&ctx);
        self.confirm_archive(&ctx);
    }
    fn dismiss_details(&mut self, ctx: &egui::Context) {
        if let Some(panel) = self.details.take() {
            self.leaving_detail = self.motion.then_some(panel);
            self.pending_detail = None;
            self.detail_generation += 1;
            // The close button is processed after drawing the inspector. Paint the
            // first closing frame even if the pointer comes to rest on the button.
            ctx.request_repaint();
        }
    }

    fn details_inspector(&mut self, ctx: &egui::Context, bounds: Rect) {
        let open = self.details.is_some();
        let progress = if self.motion {
            let position = ctx.animate_bool_with_time(
                egui::Id::unique("activity-inspector-motion"),
                open,
                0.20,
            );
            // Apply one curve in either direction so a reversal starts at the
            // current position. Keep velocity at the endpoints to avoid a stall.
            position * (1.35 - 0.35 * position)
        } else if open {
            1.
        } else {
            0.
        };
        if !open && progress <= 0. {
            self.leaving_detail = None;
            return;
        }
        let Some(panel) = self.details.as_mut().or(self.leaving_detail.as_mut()) else {
            return;
        };
        let pointer = ctx.input(|input| input.pointer.hover_pos());
        if !panel.presented {
            panel.presented = true;
            panel.hover_origin = pointer;
        } else if panel.hover_origin != pointer {
            panel.hover_origin = None;
        }
        let allow_hover = panel.hover_origin.is_none();
        let light = self.settings.light_mode;
        let p = Palette::new(light);
        let position = bounds.min + Vec2::new(bounds.width() * (1. - progress), 0.);
        let mut close = false;
        let mut inspect = None;
        egui::Area::new(egui::Id::unique("activity-inspector"))
            .order(egui::Order::Foreground)
            .fixed_pos(position)
            .constrain(false)
            .fade_in(false)
            .interactable(open)
            .show(ctx, |ui| {
                ui.set_clip_rect(bounds);
                ui.set_max_size(bounds.size());
                ui.set_min_size(bounds.size());
                ui.painter().rect_filled(
                    Rect::from_min_size(position, bounds.size()),
                    0.,
                    p.surface,
                );
                ui.painter().line_segment(
                    [position, position + Vec2::new(0., bounds.height())],
                    Stroke::new(1., p.line),
                );
                egui::Frame::new().inner_margin(15).show(ui, |ui| {
                    ui.set_width(bounds.width() - 30.);
                    ui.set_height((bounds.height() - 30.).max(1.));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Activity details")
                                .font(heading_font(13.))
                                .color(p.muted),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let button = ui
                                .button("Close")
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if self.proof {
                                self.probes.insert("inspector-close".into(), button.rect);
                            }
                            close = button.clicked();
                        });
                    });
                    ui.add_space(5.);
                    ui.add(
                        egui::Label::new(RichText::new(&panel.title).font(heading_font(24.)))
                            .truncate(),
                    )
                    .on_hover_text(&panel.title);
                    if let Some(category) = &panel.category
                        && category.as_ref() != panel.title
                    {
                        ui.label(
                            RichText::new(category.as_ref()).color(category_text(category, light)),
                        );
                    }
                    let Some(data) = &mut panel.data else {
                        ui.label("Loading activity…");
                        return;
                    };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(model::duration(data.snapshot.total()))
                                .font(heading_font(18.)),
                        );
                        ui.label(RichText::new(app_count(data.snapshot.apps_used)).color(p.muted));
                    });
                    ui.label(
                        RichText::new(data.snapshot.period())
                            .size(12.)
                            .color(p.muted),
                    );
                    ui.add_space(6.);
                    ui.separator();
                    if data.snapshot.rows.is_empty() {
                        ui.label("No recorded activity in this selection.");
                        return;
                    }
                    let mut toggle = None;
                    egui::ScrollArea::vertical()
                        .id_salt(("detail-rows", panel.generation))
                        .show_rows(ui, DETAIL_ROW_HEIGHT, data.flat.len(), |ui, range| {
                            for row in range {
                                let index = data.flat[row];
                                let node = &data.tree.nodes[index];
                                let expanded = !data.collapsed.contains(&node.key)
                                    && (node.depth < 2 || data.expanded.contains(&node.key));
                                match paint_usage_row(
                                    ui,
                                    node,
                                    expanded,
                                    data.snapshot.total(),
                                    light,
                                    RowLayout::Inspector { allow_hover },
                                ) {
                                    Some(RowAction::Toggle) => toggle = Some((node.key, expanded)),
                                    Some(RowAction::Inspect(category)) => {
                                        inspect = Some((
                                            data.snapshot.clone(),
                                            data.tree.selection(index, "Details", "", category),
                                        ))
                                    }
                                    None => {}
                                }
                            }
                        });
                    if let Some((key, expanded)) = toggle {
                        if expanded {
                            data.expanded.remove(&key);
                            data.collapsed.insert(key);
                        } else {
                            data.collapsed.remove(&key);
                            data.expanded.insert(key);
                        }
                        data.flat = data.tree.visible(2, &data.expanded, &data.collapsed, 0.);
                    }
                });
            });
        if self.proof {
            self.probes.insert(
                "inspector-visible".into(),
                bounds.intersect(Rect::from_min_size(position, bounds.size())),
            );
        }
        if open && close {
            self.dismiss_details(ctx);
        } else if open && let Some((snapshot, request)) = inspect {
            self.open_details(snapshot, request);
        }
    }
    fn date_bar(&mut self, ui: &mut egui::Ui) {
        let mut dates_changed = false;
        let mut filter_changed = false;
        let today = Local::now().date_naive();
        ui.horizontal_wrapped(|ui| {
            let mut marked = false;
            for (label, days) in [
                ("Today", 0),
                ("7 days", 6),
                ("30 days", 29),
                ("This month", -1),
            ] {
                let start = if days < 0 {
                    today.with_day(1).unwrap()
                } else {
                    today - chrono::Duration::days(days)
                };
                let selected = !marked && self.to == today && self.from == start;
                marked |= selected;
                let response = ui.add(egui::Button::new(label).selected(selected));
                if self.proof {
                    self.probes.insert(format!("date-{label}"), response.rect);
                }
                if response.clicked() {
                    self.to = today;
                    self.from = start;
                    dates_changed = true;
                }
            }
            ui.add_space(7.);
            let mut from = jiff::civil::date(
                self.from.year() as i16,
                self.from.month() as i8,
                self.from.day() as i8,
            );
            let response = ui
                .add(
                    egui_extras::DatePickerButton::new(&mut from)
                        .id_salt("from")
                        .format("%d/%m/%Y")
                        .calendar_week(false)
                        .show_icon(false),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            self.probes.insert("date-from".into(), response.rect);
            if response.changed() {
                self.from = NaiveDate::from_ymd_opt(
                    from.year() as i32,
                    from.month() as u32,
                    from.day() as u32,
                )
                .unwrap();
                dates_changed = true
            }
            ui.label("to");
            let mut to = jiff::civil::date(
                self.to.year() as i16,
                self.to.month() as i8,
                self.to.day() as i8,
            );
            let response = ui
                .add(
                    egui_extras::DatePickerButton::new(&mut to)
                        .id_salt("to")
                        .format("%d/%m/%Y")
                        .calendar_week(false)
                        .show_icon(false),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            self.probes.insert("date-to".into(), response.rect);
            if response.changed() {
                self.to =
                    NaiveDate::from_ymd_opt(to.year() as i32, to.month() as u32, to.day() as u32)
                        .unwrap();
                dates_changed = true
            }
            filter_changed |= check(ui, &mut self.idle, "Show idle").changed();
            ui.add_space(3.);
            filter_changed |= self.category_combo(ui);
            if self.category != "All categories" {
                let response = ui.button("Clear category filter");
                if self.proof {
                    self.probes.insert("clear-category".into(), response.rect);
                }
                if response.clicked() {
                    self.category = "All categories".into();
                    filter_changed = true;
                }
            }
            if !self.proof
                && (self.generation != self.applied_generation
                    || self.snapshot_source_revision.is_none())
                && (self.pending_reload || self.job.is_some())
            {
                ui.weak("Updating report…");
            }
        });
        if dates_changed || filter_changed {
            if self.proof {
                self.recompute_proof()
            } else {
                self.request(dates_changed)
            }
        }
    }
    fn category_combo(&mut self, ui: &mut egui::Ui) -> bool {
        let before = self.category.clone();
        egui::ComboBox::from_id_salt("report-category")
            .selected_text(&self.category)
            .width(165.)
            .show_ui(ui, |ui| {
                point_select(
                    ui,
                    &mut self.category,
                    "All categories".into(),
                    "All categories",
                );
                for category in CATEGORIES {
                    point_select(
                        ui,
                        &mut self.category,
                        category.into(),
                        RichText::new(category)
                            .color(category_text(category, self.settings.light_mode)),
                    );
                }
                if self.idle || self.category == "Idle" {
                    point_select(ui, &mut self.category, "Idle".into(), "Idle");
                }
                let custom: BTreeSet<_> = self
                    .settings
                    .rules
                    .iter()
                    .filter(|rule| !rule.exclude)
                    .map(|rule| &rule.category)
                    .collect();
                for c in custom {
                    if !CATEGORIES.contains(&c.as_str()) && c != "Idle" && c != "All categories" {
                        point_select(ui, &mut self.category, c.clone(), c);
                    }
                }
            })
            .response
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        before != self.category
    }
    fn overview(&mut self, ui: &mut egui::Ui) {
        let p = Palette::new(self.settings.light_mode);
        let mut totals: Vec<_> = self
            .snapshot
            .totals()
            .iter()
            .map(|(category, seconds)| (category.clone(), *seconds))
            .collect();
        totals.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut selection = OverviewSelection::default();
        let mut chart_hit = None;
        let width = ui.ctx().input(|input| input.content_rect().width());
        let wide = width >= 960.;
        if wide {
            egui::Panel::right("overview-breakdown")
                .exact_size(if width >= 1120. {
                    INSPECTOR_WIDTH
                } else {
                    232.
                })
                .resizable(false)
                .frame(egui::Frame::new().fill(p.rail).inner_margin(15))
                .show(ui, |ui| {
                    ui.label(RichText::new("Breakdown").font(heading_font(18.)));
                    ui.add_space(4.);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("overview-breakdown-scroll")
                        .show(ui, |ui| {
                            self.overview_categories(ui, &totals, &mut selection);
                            ui.add_space(9.);
                            ui.separator();
                            self.overview_apps(ui, &mut selection);
                        });
                });
        }
        let scroll = egui::ScrollArea::vertical()
            .id_salt("overview-scroll")
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Active time")
                        .font(heading_font(14.))
                        .color(p.muted),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(model::duration(self.snapshot.active_seconds))
                            .font(heading_font(49.)),
                    );
                    ui.add_space(7.);
                    ui.label(
                        RichText::new(app_count(self.snapshot.apps_used))
                            .font(heading_font(14.))
                            .color(p.muted),
                    );
                });
                ui.label(
                    RichText::new(self.snapshot.period())
                        .size(13.)
                        .color(p.muted),
                );
                if self.settings.background_playback || self.background.is_some() {
                    let playback = self
                        .background
                        .filter(|seconds| *seconds > 0.)
                        .map(|seconds| format!("Spotify · {}", model::duration(seconds)))
                        .unwrap_or_else(|| "No Spotify playback recorded".into());
                    ui.label(
                        RichText::new(format!("Background playback · {playback}"))
                            .size(12.)
                            .color(p.muted),
                    );
                }
                ui.add_space(12.);
                ui.separator();
                ui.horizontal(|ui| {
                    point_select(ui, &mut self.overview_chart, ChartKind::Hours, "By hour");
                    point_select(
                        ui,
                        &mut self.overview_chart,
                        ChartKind::OverTime,
                        "Over time",
                    );
                });
                chart_hit = paint_chart(
                    ui,
                    &self.snapshot,
                    self.overview_chart,
                    self.settings.light_mode,
                    if width >= 1120. {
                        320.
                    } else if wide {
                        275.
                    } else {
                        225.
                    },
                    ChartSurface::Overview,
                );
                if !wide {
                    ui.add_space(10.);
                    ui.separator();
                    ui.columns(2, |columns| {
                        self.overview_categories(&mut columns[0], &totals, &mut selection);
                        self.overview_apps(&mut columns[1], &mut selection);
                    });
                }
            });
        self.observe_scroll(&scroll);
        if let Some(hit) = chart_hit {
            self.open_chart_details(self.overview_chart, hit);
        }
        if let Some(request) = selection.request {
            self.open_details(self.snapshot.clone(), request);
        }
        let mut card = selection.card;
        if self.details.is_some() || ui.input(|input| input.pointer.any_down()) {
            card = None;
        }
        if let Some(rect) = self.preview.show(ui.ctx(), p, self.motion, card)
            && self.proof
        {
            self.probes.insert("overview-preview".into(), rect);
        }
    }

    fn overview_categories(
        &mut self,
        ui: &mut egui::Ui,
        totals: &[(Arc<str>, f64)],
        selection: &mut OverviewSelection,
    ) {
        ui.label(RichText::new("Categories").font(heading_font(14.)));
        if totals.is_empty() {
            ui.weak("No categories in this range");
        }
        let light = self.settings.light_mode;
        let total = self.snapshot.total().max(1.);
        for (category, seconds) in totals {
            let share = *seconds / total;
            let duration = model::duration(*seconds);
            let tint = color(category, light);
            let row = overview_row(
                ui,
                Palette::new(light),
                category,
                &duration,
                tint,
                Some(share as f32),
            );
            if self.proof {
                self.probes
                    .insert(format!("overview-category:{category}"), row.rect);
            }
            selection.observe(&row, category, "Category", duration, share, tint);
            if row.clicked() {
                selection.request = Some(DetailRequest {
                    label: category.to_string(),
                    scope: DetailScope::Category(category.clone()),
                    category: None,
                });
            }
        }
    }

    fn overview_apps(&mut self, ui: &mut egui::Ui, selection: &mut OverviewSelection) {
        ui.label(RichText::new("Top apps").font(heading_font(14.)));
        let light = self.settings.light_mode;
        let total = self.snapshot.total().max(1.);
        let apps = self.snapshot.buckets(ChartKind::Apps);
        if apps.is_empty() {
            ui.weak("No apps in this range");
        }
        for bucket in apps.iter().take(8) {
            let category = bucket
                .parts
                .iter()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|part| part.0.as_ref())
                .unwrap_or("Uncategorized");
            let duration = model::duration(bucket.seconds());
            let tint = color(category, light);
            let row = overview_row(
                ui,
                Palette::new(light),
                &bucket.label,
                &duration,
                tint,
                None,
            );
            if self.proof {
                self.probes
                    .insert(format!("overview-app:{}", bucket.label), row.rect);
            }
            selection.observe(
                &row,
                &bucket.label,
                category,
                duration,
                bucket.seconds() / total,
                tint,
            );
            if row.clicked() {
                selection.request = Some(DetailRequest {
                    label: bucket.label.clone(),
                    scope: bucket.scope.clone(),
                    category: None,
                });
            }
        }
    }
    fn activity(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (i, label) in ["Apps", "Websites", "Timeline"].iter().enumerate() {
                if point_select(ui, &mut self.activity_mode, i, *label).changed() {
                    if self.proof {
                        self.recompute_proof()
                    } else {
                        self.request(false)
                    }
                }
            }
            ui.label("Filter");
            if ui
                .add(egui::TextEdit::singleline(&mut self.activity_search).desired_width(180.))
                .changed()
            {
                if self.proof {
                    self.recompute_proof()
                } else {
                    self.request(false)
                }
            }
        });
        ui.add_space(8.);
        let p = Palette::new(self.settings.light_mode);
        let (widths, headings) = if self.activity_mode == 2 {
            (
                [0.19, 0.16, 0.12, 0.50],
                ["Started", "Category", "Active time", "Detail"],
            )
        } else {
            (
                [0.25, 0.19, 0.13, 0.34],
                ["App / website", "Category", "Time", "Detail"],
            )
        };
        ui.horizontal(|ui| {
            let w = ui.available_width();
            for (label, fraction) in headings.into_iter().zip(widths) {
                ui.add_sized(
                    [w * fraction - 10., 24.],
                    egui::Label::new(RichText::new(label).size(12.).color(p.muted)),
                );
            }
        });
        ui.separator();
        let table = &self.table;
        let mut edit = None;
        let scroll = egui::ScrollArea::vertical()
            .id_salt("activity-rows")
            .show_rows(ui, ACTIVITY_ROW_HEIGHT, table.len(), |ui, range| {
                for i in range {
                    let row = &table[i];
                    table_row(ui, ACTIVITY_ROW_HEIGHT, |ui| {
                        let w = ui.available_width();
                        ui.add_sized(
                            [w * widths[0] - 10., 34.],
                            egui::Label::new(&row.label).truncate(),
                        );
                        ui.add_sized(
                            [w * widths[1] - 10., 34.],
                            egui::Label::new(
                                RichText::new(&row.category)
                                    .color(category_text(&row.category, self.settings.light_mode)),
                            )
                            .truncate(),
                        );
                        ui.add_sized(
                            [w * widths[2] - 10., 34.],
                            egui::Label::new(model::duration(row.seconds)),
                        );
                        let response = ui
                            .add_sized(
                                [w * widths[3] - 40., 34.],
                                egui::Label::new(&row.detail).truncate().sense(
                                    if !row.pattern.is_empty() || row.video.is_some() {
                                        Sense::click()
                                    } else {
                                        Sense::hover()
                                    },
                                ),
                            )
                            .on_hover_text(&row.detail);
                        if self.proof && i == 0 {
                            self.probes
                                .insert("activity-detail-cell".into(), response.rect);
                        }
                        if !row.pattern.is_empty() || row.video.is_some() {
                            response
                                .clone()
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                        }
                        egui::Popup::menu(&response)
                            .open_memory(
                                (response.clicked() || response.secondary_clicked())
                                    .then_some(egui::SetOpenCommand::Bool(true)),
                            )
                            .show(|ui| {
                                let keep = row.kind == "Domain"
                                    && DEFAULTS.iter().any(|rule| {
                                        rule.kind == "Domain"
                                            && rule.keep_active
                                            && model::domain_matches(&row.pattern, &rule.pattern)
                                    });
                                let label = if row.kind == "Domain" {
                                    "Categorize website…"
                                } else {
                                    "Categorize app…"
                                };
                                if !row.pattern.is_empty() && ui.button(label).clicked() {
                                    edit = Some(Editor {
                                        original: None,
                                        kind: row.kind.clone(),
                                        pattern: row.pattern.clone(),
                                        title_domain: String::new(),
                                        category: row.category.clone(),
                                        keep,
                                        exclude: false,
                                    });
                                    ui.close();
                                }
                                if let Some(title) = &row.title
                                    && ui.button("Categorize title on this website…").clicked()
                                {
                                    edit = Some(Editor {
                                        original: None,
                                        kind: "Title contains".into(),
                                        pattern: title.to_string(),
                                        title_domain: row.pattern.clone(),
                                        category: row.category.clone(),
                                        keep,
                                        exclude: false,
                                    });
                                    ui.close();
                                }
                                if let Some(video) = &row.video
                                    && ui.button("Categorize YouTube channel…").clicked()
                                {
                                    edit = Some(Editor {
                                        original: None,
                                        kind: "YouTube channel".into(),
                                        pattern: video.channel_id.to_string(),
                                        title_domain: String::new(),
                                        category: row.category.clone(),
                                        keep: true,
                                        exclude: false,
                                    });
                                    ui.close();
                                }
                            });
                    });
                }
            });
        self.observe_scroll(&scroll);
        if let Some(editor) = edit {
            self.editor = Some(editor)
        }
        if self.table.is_empty() {
            ui.label(RichText::new("No activity matches this view.").color(p.muted));
        }
    }
    fn usage_view(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            let old = self.group.clone();
            egui::ComboBox::from_id_salt("usage-group")
                .selected_text(&self.group)
                .show_ui(ui, |ui| {
                    for group in ["Apps", "Categories", "Websites"] {
                        point_select(ui, &mut self.group, group.into(), group);
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            changed |= old != self.group;
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search usage")
                        .desired_width(180.),
                )
                .changed();
            if ui.button("Refresh").clicked() {
                self.request(true)
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Expanded levels");
            let old = self.levels;
            egui::ComboBox::from_id_salt("levels")
                .selected_text(if self.levels >= 16 {
                    "All".into()
                } else {
                    self.levels.to_string()
                })
                .width(60.)
                .show_ui(ui, |ui| {
                    for level in [1, 2, 3, 16] {
                        point_select(
                            ui,
                            &mut self.levels,
                            level,
                            if level == 16 {
                                "All".into()
                            } else {
                                level.to_string()
                            },
                        );
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if old != self.levels {
                self.expanded.clear();
                self.collapsed.clear();
                self.flat =
                    self.usage
                        .visible(self.levels, &self.expanded, &self.collapsed, self.minimum)
            }
            ui.label("Min seconds");
            let old = self.minimum;
            egui::ComboBox::from_id_salt("minimum")
                .selected_text(format!("{}", self.minimum as u32))
                .width(70.)
                .show_ui(ui, |ui| {
                    for value in [0., 5., 30., 60., 300., 600.] {
                        point_select(ui, &mut self.minimum, value, format!("{}", value as u32));
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if old != self.minimum {
                self.flat =
                    self.usage
                        .visible(self.levels, &self.expanded, &self.collapsed, self.minimum)
            }
            if ui.button("Collapse all").clicked() {
                self.levels = 1;
                self.expanded.clear();
                self.collapsed.clear();
                self.flat = self
                    .usage
                    .visible(1, &self.expanded, &self.collapsed, self.minimum)
            }
        });
        if changed {
            if self.proof {
                self.recompute_proof()
            } else {
                self.request(false)
            }
        }
        ui.add_space(8.);
        let p = Palette::new(self.settings.light_mode);
        let (header, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 23.), Sense::hover());
        ui.painter().text(
            header.left_center(),
            Align2::LEFT_CENTER,
            "Activity",
            FontId::proportional(12.),
            p.muted,
        );
        ui.painter().text(
            Pos2::new(header.left() + header.width() * 0.50, header.center().y),
            Align2::LEFT_CENTER,
            "Category share",
            FontId::proportional(11.),
            p.muted,
        );
        ui.painter().text(
            Pos2::new(header.right() - 63., header.center().y),
            Align2::RIGHT_CENTER,
            "Duration",
            FontId::proportional(11.),
            p.muted,
        );
        ui.painter().text(
            header.right_center(),
            Align2::RIGHT_CENTER,
            "Share",
            FontId::proportional(11.),
            p.muted,
        );
        ui.separator();
        let mut toggle = None;
        let mut inspect = None;
        let total = self.usage.nodes[0].seconds.max(1.);
        let scroll = egui::ScrollArea::vertical()
            .id_salt("usage-tree")
            .show_rows(ui, USAGE_ROW_HEIGHT, self.flat.len(), |ui, range| {
                for row in range {
                    let index = self.flat[row];
                    let node = &self.usage.nodes[index];
                    let expanded = !self.collapsed.contains(&node.key)
                        && (node.depth < self.levels || self.expanded.contains(&node.key));
                    match paint_usage_row(
                        ui,
                        node,
                        expanded,
                        total,
                        self.settings.light_mode,
                        RowLayout::Report,
                    ) {
                        Some(RowAction::Toggle) => toggle = Some((node.key, expanded)),
                        Some(RowAction::Inspect(category)) => inspect = Some((index, category)),
                        None => {}
                    }
                }
            });
        self.observe_scroll(&scroll);
        if let Some((key, expanded)) = toggle {
            if expanded {
                self.expanded.remove(&key);
                self.collapsed.insert(key);
            } else {
                self.collapsed.remove(&key);
                self.expanded.insert(key);
            }
            self.flat =
                self.usage
                    .visible(self.levels, &self.expanded, &self.collapsed, self.minimum);
        }
        if let Some((index, category)) = inspect {
            self.open_details(
                self.snapshot.clone(),
                self.usage
                    .selection(index, &self.group, &self.search, category),
            );
        }
    }
    fn charts(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (kind, label) in CHARTS {
                let response = point_select(ui, &mut self.chart, kind, label);
                self.probes.insert(format!("chart-{label}"), response.rect);
            }
            ui.add_space(8.);
            if ui.button("Save image…").clicked()
                && !self.proof
                && let Some(file) = rfd::FileDialog::new()
                    .set_title("Save chart image")
                    .set_directory(native::downloads())
                    .set_file_name(format!(
                        "Daymark-{:?}-{}-{}.png",
                        self.chart, self.from, self.to
                    ))
                    .add_filter("PNG image", &["png"])
                    .save_file()
            {
                let snapshot = self.snapshot.clone();
                let kind = self.chart;
                let light = self.settings.light_mode;
                self.spawn_job(move || {
                    crate::render::export_chart(&file, &snapshot, kind, light)?;
                    Ok(Job::Done(format!("Image saved: {}", file.display())))
                })
            }
        });
        ui.add_space(10.);
        let height = if matches!(
            self.chart,
            ChartKind::Categories | ChartKind::Apps | ChartKind::Websites
        ) {
            (self.snapshot.buckets(self.chart).len() as f32 * 35. + 180.).max(450.)
        } else {
            470.
        };
        let mut picked = None;
        let scroll = egui::ScrollArea::vertical()
            .id_salt("chart-scroll")
            .show(ui, |ui| {
                picked = paint_chart(
                    ui,
                    &self.snapshot,
                    self.chart,
                    self.settings.light_mode,
                    height,
                    ChartSurface::Report,
                );
            });
        self.observe_scroll(&scroll);
        if let Some(hit) = picked {
            self.open_chart_details(self.chart, hit);
        }
    }
    fn categories(&mut self, ui: &mut egui::Ui) {
        if ui.button("Add rule").clicked() {
            self.editor = Some(Editor {
                original: None,
                kind: "App".into(),
                pattern: String::new(),
                title_domain: String::new(),
                category: "Uncategorized".into(),
                keep: false,
                exclude: false,
            })
        }
        ui.add_space(8.);
        let custom_rule_count = self.settings.rules.len();
        let rule_count = custom_rule_count + DEFAULTS.len();
        let mut edit = None;
        let mut remove = None;
        let scroll = egui::ScrollArea::vertical().id_salt("rules").show_rows(
            ui,
            RULE_ROW_HEIGHT,
            rule_count,
            |ui, range| {
                for i in range {
                    let (index, r) = if i < custom_rule_count {
                        (Some(i), &self.settings.rules[i])
                    } else {
                        (None, &DEFAULTS[i - custom_rule_count])
                    };
                    table_row(ui, RULE_ROW_HEIGHT, |ui| {
                        ui.add_sized([70., 34.], egui::Label::new(&r.kind));
                        let pattern = if r.title_domain.is_empty() {
                            r.pattern.clone()
                        } else {
                            format!("{} · {}", r.title_domain, r.pattern)
                        };
                        ui.add_sized([210., 34.], egui::Label::new(&pattern).truncate())
                            .on_hover_text(pattern);
                        ui.add_sized(
                            [160., 34.],
                            egui::Label::new(
                                RichText::new(if r.exclude { "Excluded" } else { &r.category })
                                    .color(category_text(&r.category, self.settings.light_mode)),
                            )
                            .truncate(),
                        );
                        ui.add_sized(
                            [95., 34.],
                            egui::Label::new(if r.keep_active {
                                "Stay active"
                            } else {
                                "Idle limit"
                            }),
                        );
                        if ui.small_button("Edit").clicked() {
                            edit = Some(Editor {
                                original: index,
                                kind: r.kind.clone(),
                                pattern: r.pattern.clone(),
                                title_domain: r.title_domain.clone(),
                                category: r.category.clone(),
                                keep: r.keep_active,
                                exclude: r.exclude,
                            })
                        }
                        if let Some(index) = index {
                            if ui.small_button("Remove").clicked() {
                                remove = Some(index)
                            }
                        } else {
                            ui.label(RichText::new("Built-in").size(10.).weak());
                        }
                    });
                }
            },
        );
        self.observe_scroll(&scroll);
        if let Some(index) = remove {
            self.settings.rules.remove(index);
            self.save_settings();
            self.request(false)
        }
        if let Some(editor) = edit {
            self.editor = Some(editor)
        }
    }
    fn renames(&mut self, ui: &mut egui::Ui) {
        let p = Palette::new(self.settings.light_mode);
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            let add = ui.button("Add rename");
            self.probes.insert("add-rename".into(), add.rect);
            if add.clicked() {
                self.rename_editor = Some(RenameDraft::default());
            }
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.rename_search)
                    .id_salt("rename-search")
                    .hint_text("Find process or display name")
                    .desired_width(230.),
            );
            if self.rename_editor.is_none()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
            {
                search.request_focus();
            }
            self.probes.insert("rename-search".into(), search.rect);
        });
        changed |= check(
            ui,
            &mut self.settings.friendly_apps,
            "Use readable app names in reports",
        )
        .changed();
        ui.add_space(6.);
        let mut names: BTreeMap<&str, (&str, bool)> = model::built_in_app_names()
            .iter()
            .map(|(&source, &name)| (source, (name, false)))
            .collect();
        names.extend(
            self.settings
                .app_names
                .iter()
                .map(|(source, name)| (source.as_str(), (name.as_str(), true))),
        );
        let search = self.rename_search.trim().to_lowercase();
        let rows: Vec<_> = names
            .into_iter()
            .filter(|(source, (name, _))| {
                search.is_empty()
                    || source.to_lowercase().contains(&search)
                    || name.to_lowercase().contains(&search)
            })
            .collect();
        let widths = |width: f32| {
            let available = (width - 155.).max(140.);
            [available * 0.46, available * 0.54]
        };
        let columns = widths(ui.available_width());
        ui.horizontal(|ui| {
            for (size, name) in [
                (columns[0], "Original process"),
                (columns[1], "Display name"),
                (69., "Source"),
            ] {
                left_cell(ui, size, 24., RichText::new(name).color(p.muted).size(12.));
            }
        });
        ui.separator();
        if rows.is_empty() {
            ui.label("No matching rename rules.");
        }
        let mut edit = None;
        let scroll = egui::ScrollArea::vertical().id_salt("renames").show_rows(
            ui,
            RULE_ROW_HEIGHT,
            rows.len(),
            |ui, range| {
                for i in range {
                    let (source, (name, custom)) = rows[i];
                    let columns = widths(ui.available_width());
                    table_row(ui, RULE_ROW_HEIGHT, |ui| {
                        ui.set_min_width(ui.available_width());
                        left_cell(ui, columns[0], 34., RichText::new(source).monospace());
                        left_cell(ui, columns[1], 34., RichText::new(name));
                        left_cell(
                            ui,
                            69.,
                            34.,
                            RichText::new(if custom { "Custom" } else { "Built-in" })
                                .color(p.muted),
                        );
                        let button = ui.small_button("Edit");
                        if i == 0 {
                            self.probes.insert("rename-edit".into(), button.rect);
                        }
                        if button.clicked() {
                            edit = Some(RenameDraft {
                                source: source.into(),
                                name: name.into(),
                                editing: true,
                                error: String::new(),
                            });
                        }
                    });
                }
            },
        );
        self.observe_scroll(&scroll);
        if let Some(edit) = edit {
            self.rename_editor = Some(edit);
        }
        if changed {
            self.apply_rule_change();
        }
    }

    fn apply_rule_change(&mut self) {
        self.save_settings();
        if self.proof {
            self.recompute_proof();
        } else {
            self.request(false);
        }
    }

    fn rename_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.rename_editor.take() else {
            return;
        };
        let p = Palette::new(self.settings.light_mode);
        let custom = self
            .settings
            .app_names
            .contains_key(&model::app_key(&draft.source));
        let modal = dialog(
            ctx,
            p,
            "rename-editor",
            if draft.editing {
                "Edit app rename"
            } else {
                "Add app rename"
            },
            |ui| {
                ui.label("Original process");
                let source = ui.add_enabled(
                    !draft.editing,
                    egui::TextEdit::singleline(&mut draft.source)
                        .hint_text("player.exe")
                        .desired_width(f32::INFINITY),
                );
                self.probes.insert("rename-source".into(), source.rect);
                ui.label("Display name");
                let name = ui.add(
                    egui::TextEdit::singleline(&mut draft.name)
                        .hint_text("Media player")
                        .desired_width(f32::INFINITY),
                );
                self.probes.insert("rename-name".into(), name.rect);
                if !draft.error.is_empty() {
                    ui.label(RichText::new(&draft.error).color(ui.visuals().error_fg_color));
                }
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    let cancel = ui.button("Cancel").clicked();
                    let save = ui.add_enabled(
                        !draft.source.trim().is_empty() && !draft.name.trim().is_empty(),
                        egui::Button::new(RichText::new("Save rename").strong().color(p.back))
                            .fill(p.accent),
                    );
                    self.probes.insert("rename-save".into(), save.rect);
                    let reset = custom && ui.button("Remove override").clicked();
                    (cancel, save.clicked(), reset)
                })
                .inner
            },
        );
        self.probes
            .insert("rename-dialog".into(), modal.response.rect);
        let (cancel, save, reset) = modal.inner;
        if save || reset {
            match self
                .settings
                .set_app_name(&draft.source, if reset { "" } else { &draft.name })
            {
                Ok(()) => {
                    self.apply_rule_change();
                    return;
                }
                Err(error) => draft.error = error.to_string(),
            }
        }
        if !cancel && !modal.should_close() {
            self.rename_editor = Some(draft);
        }
    }

    fn exclusion_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.exclusion_editor.take() else {
            return;
        };
        let p = Palette::new(self.settings.light_mode);
        let mut removed = None;
        let modal = dialog(ctx, p, "website-exclusions", "Website exclusions", |ui| {
            ui.label("Add a domain to skip it and its subdomains. Changes apply when Daymark can detect the domain.");
            ui.horizontal(|ui| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut draft.domain)
                        .hint_text("example.com")
                        .desired_width(205.),
                );
                self.probes.insert("exclusion-domain".into(), field.rect);
                let add = ui.button("Exclude website");
                self.probes.insert("exclusion-add".into(), add.rect);
                if add.clicked()
                    || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    match self.settings.set_website_exclusion(&draft.domain, true) {
                        Ok(_) => {
                            self.apply_rule_change();
                            draft.domain.clear();
                            draft.error.clear();
                        }
                        Err(error) => draft.error = error.to_string(),
                    }
                }
            });
            if !draft.error.is_empty() {
                ui.label(RichText::new(&draft.error).color(ui.visuals().error_fg_color));
            }
            ui.add_space(6.);
            if self.settings.website_exclusions.is_empty() {
                ui.label(RichText::new("No custom website exclusions.").color(p.muted));
            }
            egui::ScrollArea::vertical()
                .max_height(160.)
                .show(ui, |ui| {
                    for domain in &self.settings.website_exclusions {
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(domain).truncate());
                            if ui.small_button("Remove").clicked() {
                                removed = Some(domain.clone());
                            }
                        });
                    }
                });
            ui.add_space(6.);
            ui.button("Done").clicked()
        });
        self.probes
            .insert("exclusion-dialog".into(), modal.response.rect);
        if let Some(domain) = removed {
            self.settings.website_exclusions.remove(&domain);
            self.apply_rule_change();
        }
        if !modal.inner && !modal.should_close() {
            self.exclusion_editor = Some(draft);
        }
    }

    fn save_settings(&mut self) {
        if !self.proof
            && let Err(e) = self.settings.save()
        {
            self.notice = format!("Could not save settings: {e}")
        }
    }
    fn edit_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.editor.take() else {
            return;
        };
        let p = Palette::new(self.settings.light_mode);
        let mut save = false;
        let mut cancel = false;
        let modal = dialog(ctx, p, "category-editor", "Category rule", |ui| {
            ui.label("Match type");
            egui::ComboBox::from_id_salt("rule-kind")
                .selected_text(&editor.kind)
                .show_ui(ui, |ui| {
                    for kind in ["App", "Domain", "Title contains", "YouTube channel"] {
                        point_select(ui, &mut editor.kind, kind.into(), kind);
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.label(match editor.kind.as_str() {
                "Domain" => "Website domain",
                "Title contains" => "Text in the recorded title",
                "YouTube channel" => "YouTube channel ID",
                _ => "Process name",
            });
            ui.text_edit_singleline(&mut editor.pattern);
            if editor.kind == "Title contains" {
                ui.label("Website domain (optional)");
                ui.add(
                    egui::TextEdit::singleline(&mut editor.title_domain).hint_text("example.com"),
                );
            }
            ui.label("Category");
            egui::ComboBox::from_id_salt("rule-category")
                .selected_text(&editor.category)
                .show_ui(ui, |ui| {
                    for category in CATEGORIES {
                        point_select(
                            ui,
                            &mut editor.category,
                            category.into(),
                            RichText::new(category)
                                .color(category_text(category, self.settings.light_mode)),
                        );
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.text_edit_singleline(&mut editor.category);
            check(
                ui,
                &mut editor.keep,
                "Stay active while in front, even without input",
            );
            check(ui, &mut editor.exclude, "Exclude from recording");
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel").clicked();
                save = ui.button("Save rule").clicked();
            });
        });
        self.probes
            .insert("category-dialog".into(), modal.response.rect);
        let open = !cancel && !modal.should_close();
        if save {
            let pattern = if editor.kind == "Domain" {
                native::parse_domain(editor.pattern.trim())
            } else {
                editor.pattern.trim().to_owned()
            };
            let scoped = editor.kind == "Title contains" && !editor.title_domain.trim().is_empty();
            let title_domain = if scoped {
                native::parse_domain(editor.title_domain.trim())
            } else {
                String::new()
            };
            if pattern.is_empty()
                || editor.category.trim().is_empty()
                || (scoped && title_domain.is_empty())
                || (editor.kind == "YouTube channel"
                    && !(pattern.starts_with("UC") && crate::youtube::token(&pattern, 24)))
            {
                self.notice = "Enter a valid match and category.".into();
                self.editor = Some(editor);
            } else {
                if let Some(index) = editor.original {
                    self.settings.rules.remove(index);
                }
                self.settings.rules.insert(
                    0,
                    Rule {
                        kind: editor.kind,
                        pattern,
                        title_domain,
                        category: editor.category.trim().into(),
                        keep_active: editor.keep,
                        exclude: editor.exclude,
                    },
                );
                self.save_settings();
                self.request(false)
            }
        } else if open {
            self.editor = Some(editor)
        }
    }
    fn spawn_job(&mut self, job: impl FnOnce() -> Result<Job> + Send + 'static) {
        if self.job.is_some() {
            self.notice = "Another operation is still running.".into();
            return;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        self.job = Some(receiver);
        std::thread::spawn(move || {
            let result = job().unwrap_or_else(|e| Job::Error(format!("{e:#}")));
            let _ = sender.send(result);
        });
    }
    fn archives(&mut self, ui: &mut egui::Ui) {
        let p = Palette::new(self.settings.light_mode);
        let scroll = egui::ScrollArea::vertical()
            .id_salt("archive-scroll")
            .show(ui, |ui| {
                ui.label(RichText::new("Copy or move activity").size(19.).strong());
                ui.label(
                    RichText::new(self.root.join("data").display().to_string())
                        .size(12.)
                        .color(p.muted),
                );
                ui.add_space(14.);
                ui.label("Select dates and choose where to save the archive.");
                self.date_bar(ui);
                ui.label(
                    RichText::new(
                        "Includes the end date and idle records. Privacy exclusions apply.",
                    )
                    .size(12.)
                    .color(p.muted),
                );
                ui.add_space(10.);
                ui.horizontal_wrapped(|ui| {
                    for (label, remove) in [
                        ("Copy dates to archive…", false),
                        ("Move dates to archive…", true),
                    ] {
                        if ui
                            .add_enabled(
                                self.job.is_none() && self.pending_archive.is_none(),
                                egui::Button::new(label),
                            )
                            .clicked()
                            && !self.proof
                            && let Some(dest) = rfd::FileDialog::new()
                                .set_title("Choose archive destination")
                                .pick_folder()
                            && let Ok((from, to)) = self.range()
                        {
                            let root = self.root.clone();
                            let settings = self.settings.clone();
                            self.spawn_job(move || {
                                let (folder, release) = collector::with_pause(&root, || {
                                    store::export(&root.join("data"), &settings, from, to, &dest)
                                })?;
                                release.with_context(|| {
                                    format!("Archive saved at {}", folder.display())
                                })?;
                                Ok(Job::Exported {
                                    folder,
                                    from,
                                    to,
                                    remove,
                                })
                            });
                        }
                    }
                });
                ui.add_space(25.);
                ui.label(RichText::new("Archive folders").size(18.).strong());
                ui.horizontal(|ui| {
                    if ui.button("Add archive folder…").clicked()
                        && !self.proof
                        && let Some(folder) = rfd::FileDialog::new()
                            .set_title("Choose the folder containing activity.sqlite")
                            .pick_folder()
                    {
                        let path = folder.display().to_string();
                        if !self.settings.archive_folders.contains(&path) {
                            self.settings.archive_folders.push(path);
                            self.save_settings();
                            self.request(true)
                        }
                    }
                    if ui.button("Open local data").clicked() && !self.proof {
                        native::open_folder(&self.root.join("data"));
                    }
                });
                let mut disconnect = None;
                for (i, folder) in self.settings.archive_folders.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(if std::path::Path::new(folder).exists() {
                            "Connected"
                        } else {
                            "Offline"
                        });
                        ui.add(egui::Label::new(folder).truncate());
                        if ui.small_button("Disconnect").clicked() {
                            disconnect = Some(i)
                        }
                    });
                }
                if let Some(i) = disconnect {
                    self.settings.archive_folders.remove(i);
                    self.save_settings();
                    self.request(true)
                }
                if self.settings.archive_folders.is_empty() {
                    ui.label(RichText::new("No archive folders connected.").color(p.muted));
                }
            });
        self.observe_scroll(&scroll);
    }
    fn confirm_archive(&mut self, ctx: &egui::Context) {
        let p = Palette::new(self.settings.light_mode);
        if let Some(error) = &self.archive_error {
            let modal = dialog(
                ctx,
                p,
                "archive-error",
                "Archive move needs attention",
                |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(ctx.content_rect().height() * 0.6)
                        .show(ui, |ui| ui.label(error));
                    ui.button("Close").clicked()
                },
            );
            if modal.inner || modal.should_close() {
                self.archive_error = None;
            }
            return;
        }
        let Some(pending) = self.pending_archive.as_ref() else {
            return;
        };
        let modal = dialog(ctx, p, "archive-confirm", "Move dates to archive?", |ui| {
            ui.label("The verified archive is saved here:");
            ui.label(
                RichText::new(pending.folder.display().to_string())
                    .monospace()
                    .color(p.muted),
            );
            ui.add_space(9.);
            ui.label("Remove the backed-up activity from the working database? You can reconnect this archive to include its activity in reports.");
            ui.add_space(9.);
            ui.horizontal(|ui| {
                let cancel = ui.button("Keep local data").clicked();
                let remove = ui.button("Remove archived activity").clicked();
                (cancel, remove)
            })
            .inner
        });
        self.probes
            .insert("archive-dialog".into(), modal.response.rect);
        let (cancel, remove) = modal.inner;
        let cancel = cancel || modal.should_close();
        if cancel {
            self.pending_archive = None;
            self.feedback = Some((
                "Archive saved. Local data preserved.".into(),
                Instant::now() + Duration::from_secs(6),
            ))
        }
        if remove && !self.proof {
            let pending = self.pending_archive.take().unwrap();
            let root = self.root.clone();
            let settings = self.settings.clone();
            self.spawn_job(move || {
                let result = collector::remove_with_pause(
                    &root,
                    &settings,
                    pending.from,
                    pending.to,
                    &pending.folder,
                );
                Ok(Job::Removal(pending.folder, result))
            })
        }
    }
    fn load_database(&mut self, month: String, filter: String, offset: usize) {
        let root = self.root.clone();
        let limit = self.database_limit;
        self.spawn_job(move || {
            Ok(Job::Database(Self::read_database(
                &root, month, filter, offset, limit,
            )?))
        });
    }

    fn read_database(
        root: &std::path::Path,
        mut month: String,
        filter: String,
        offset: usize,
        limit: usize,
    ) -> Result<DatabaseView> {
        let months = database::months(root)?;
        if month.is_empty() {
            month = months.first().cloned().unwrap_or_default();
        }
        let (page, schema) = if month.is_empty() {
            (database::Page::default(), vec![])
        } else {
            (
                database::rows(root, &month, &filter, offset, limit)?,
                database::schema(root, &month)?,
            )
        };
        Ok(DatabaseView {
            months,
            month,
            applied_filter: filter,
            offset,
            page,
            schema,
            selected: None,
            initialized: true,
            limit,
        })
    }

    pub(crate) fn load_database_fixture(&mut self) -> Result<()> {
        self.database = Self::read_database(
            &self.root,
            String::new(),
            String::new(),
            0,
            self.database_limit,
        )?;
        Ok(())
    }

    pub(crate) fn prepare_archive_fixture(&mut self) {
        self.pending_archive = Some(PendingArchive {
            folder: PathBuf::from(r"D:\Daymark Archives\example"),
            from: 0,
            to: 1000,
        });
    }

    fn database_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let activity = point_select(ui, &mut self.sql_tab, false, "Activity records");
            self.probes.insert("db-activity".into(), activity.rect);
            let sql = point_select(ui, &mut self.sql_tab, true, "SQL workspace");
            self.probes.insert("db-sql".into(), sql.rect);
            if !self.sql_tab && ui.button("Copy or move dates").clicked() {
                self.page = Page::Archives;
            }
        });
        ui.add_space(7.);
        if self.sql_tab {
            self.sql_workspace(ui);
        } else {
            self.activity_database(ui);
        }
    }

    fn activity_database(&mut self, ui: &mut egui::Ui) {
        let p = Palette::new(self.settings.light_mode);
        if !self.database.initialized && self.job.is_none() && !self.proof {
            self.database.initialized = true;
            self.load_database(
                self.database.month.clone(),
                self.database.applied_filter.clone(),
                0,
            );
        }
        let busy = self.job.is_some();
        let mut load = None;
        let mut month = self.database.month.clone();
        egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(1., p.line))
            .corner_radius(9)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        egui::ComboBox::from_id_salt("db-month")
                            .selected_text(if month.is_empty() {
                                "Select month"
                            } else {
                                &month
                            })
                            .show_ui(ui, |ui| {
                                for name in &self.database.months {
                                    if point_select(ui, &mut month, name.clone(), name).changed() {
                                        load = Some(0);
                                    }
                                }
                            })
                            .response
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                    });
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.database_query)
                            .id_salt("db-find")
                            .hint_text("Find app, title, or domain")
                            .desired_width(251.)
                            .char_limit(64),
                    );
                    if self.database.selected.is_none()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
                    {
                        field.request_focus();
                    }
                    if field.changed() {
                        let delay = Duration::from_millis(225);
                        self.database_find_at = Some(Instant::now() + delay);
                        ui.ctx().request_repaint_after(delay);
                    }
                    self.probes.insert("db-filter".into(), field.rect);
                    let clear =
                        ui.add_enabled(!self.database_query.is_empty(), egui::Button::new("Clear"));
                    if clear.clicked() {
                        self.database_query.clear();
                        self.database_find_at = Some(Instant::now());
                        field.request_focus();
                    }
                    let refresh = ui.add_enabled(!busy, egui::Button::new("Refresh"));
                    self.probes.insert("db-load".into(), refresh.rect);
                    if refresh.clicked()
                        || field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        self.database_find_at = Some(Instant::now());
                        field.request_focus();
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        egui::ComboBox::from_id_salt("db-page-size")
                            .selected_text(format!("{} per page", self.database_limit))
                            .show_ui(ui, |ui| {
                                for size in [100, 250, 500, 1000, 2500, database::MAX_PAGE_SIZE] {
                                    if point_select(
                                        ui,
                                        &mut self.database_limit,
                                        size,
                                        format!("{size} per page"),
                                    )
                                    .changed()
                                    {
                                        load = Some(0);
                                    }
                                }
                            })
                            .response
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    let count = self.database.page.rows.len();
                    let offset = self.database.offset;
                    let next = self.database.page.next_offset;
                    let updating = busy || self.database_find_at.is_some();
                    if ui
                        .add_enabled(!updating && offset > 0, egui::Button::new("Newer"))
                        .clicked()
                    {
                        load = Some(offset.saturating_sub(self.database.limit));
                    }
                    if ui
                        .add_enabled(!updating && next.is_some(), egui::Button::new("Older"))
                        .clicked()
                    {
                        load = next;
                    }
                    let status = if updating {
                        "Updating records…".into()
                    } else if count > 0 {
                        format!("Rows {}–{}", offset + 1, offset + count)
                    } else {
                        "0 records".into()
                    };
                    ui.label(RichText::new(status).color(p.muted));
                });
            });
        ui.add_space(5.);
        if self.database_find_at.is_some_and(|at| Instant::now() >= at) && !busy {
            load = Some(0);
        }
        if let Some(offset) = load {
            self.database_find_at = None;
            if !self.proof {
                let filter = if offset == 0 {
                    &self.database_query
                } else {
                    &self.database.applied_filter
                };
                self.load_database(month, filter.clone(), offset);
            }
        }
        if !self.database.schema.is_empty() {
            ui.collapsing("SQLite schema", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(110.)
                    .show(ui, |ui| {
                        for statement in &self.database.schema {
                            ui.label(RichText::new(statement).monospace());
                        }
                    });
            })
            .header_response
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        if self.database.page.rows.is_empty() {
            ui.label(if busy {
                "Loading records…"
            } else if self.database.months.is_empty() {
                "No monthly databases are available yet."
            } else {
                "No records match this search."
            });
        } else {
            ui.horizontal(|ui| {
                for (width, label) in [
                    (110., "Started"),
                    (72., "Duration"),
                    (180., "Original app and record"),
                ] {
                    left_cell(
                        ui,
                        width,
                        22.,
                        RichText::new(label).size(11.).color(p.muted),
                    );
                }
            });
            ui.separator();
        }
        let scroll = egui::ScrollArea::vertical()
            .id_salt((
                &self.database.month,
                self.database.offset,
                &self.database.applied_filter,
                self.database.limit,
            ))
            .auto_shrink([false, false])
            .show_rows(
                ui,
                RULE_ROW_HEIGHT,
                self.database.page.rows.len(),
                |ui, range| {
                    for i in range {
                        let row = &self.database.page.rows[i];
                        let start = Local
                            .timestamp_millis_opt(row.start)
                            .single()
                            .map(|stamp| stamp.format("%b %d, %H:%M:%S").to_string())
                            .unwrap_or_default();
                        let summary = if !row.title.is_empty() {
                            row.title.as_ref()
                        } else {
                            row.domain.as_ref()
                        };
                        let label = if summary.is_empty() {
                            row.app.to_string()
                        } else {
                            format!("{}  ·  {summary}", row.app)
                        };
                        let response =
                            database_row(ui, p, &start, &model::duration(row.seconds()), &label);
                        if i == 0 {
                            self.probes.insert("db-first-row".into(), response.rect);
                        }
                        if response.clicked() {
                            self.database.selected = Some(i);
                        }
                    }
                },
            );
        self.observe_scroll(&scroll);
    }

    fn record_dialog(&mut self, ctx: &egui::Context) {
        let Some(row) = self
            .database
            .selected
            .and_then(|i| self.database.page.rows.get(i))
        else {
            return;
        };
        let p = Palette::new(self.settings.light_mode);
        let modal = dialog(ctx, p, "db-record", "Saved record", |ui| {
            ui.label(
                RichText::new(format!(
                    "{} · {} · {}",
                    row.app,
                    row.state,
                    model::duration(row.seconds())
                ))
                .strong(),
            );
            egui::ScrollArea::vertical()
                .max_height(210.)
                .show(ui, |ui| {
                    for field in [&row.title, &row.domain, &row.path] {
                        if !field.is_empty() {
                            ui.label(field.as_ref());
                        }
                    }
                    let timestamp = |stamp| {
                        Local
                            .timestamp_millis_opt(stamp)
                            .single()
                            .map(|time| time.format("%Y-%m-%d %H:%M:%S %:z").to_string())
                            .unwrap_or_default()
                    };
                    ui.label(format!(
                        "{} to {}",
                        timestamp(row.start),
                        timestamp(row.end)
                    ));
                    if let Some(video) = &row.youtube {
                        ui.label(format!(
                            "Channel {} ({})",
                            video.channel_name, video.channel_id
                        ));
                        if let Some(details) = video_summary(
                            video.duration_seconds,
                            video.loop_enabled,
                            video.restart_observed,
                        ) {
                            ui.label(details);
                        }
                    }
                    ui.label(RichText::new(format!("ID {}", row.id)).color(p.muted));
                });
            ui.add_space(6.);
            ui.horizontal(|ui| {
                let copy = ui.button("Copy JSON");
                self.probes.insert("db-copy-json".into(), copy.rect);
                if copy.clicked()
                    && let Ok(json) = serde_json::to_string_pretty(row)
                {
                    ui.ctx().copy_text(json);
                }
                ui.button("Close").clicked()
            })
            .inner
        });
        self.probes
            .insert("record-dialog".into(), modal.response.rect);
        if modal.inner || modal.should_close() {
            self.database.selected = None;
        }
    }

    fn sql_workspace(&mut self, ui: &mut egui::Ui) {
        let p = Palette::new(self.settings.light_mode);
        ui.label(RichText::new("Write schemas and run SQL against workspace.sqlite. Daymark activity lives in separate files.").color(p.muted));
        let field = ui.add(
            egui::TextEdit::multiline(&mut self.sql)
                .font(egui::TextStyle::Monospace)
                .hint_text("CREATE TABLE …")
                .desired_rows(7)
                .desired_width(f32::INFINITY)
                .char_limit(database::SQL_LIMIT)
                .code_editor(),
        );
        self.probes.insert("sql-input".into(), field.rect);
        let button = ui.add_enabled(
            self.job.is_none() && !self.sql.trim().is_empty(),
            egui::Button::new("Run SQL"),
        );
        self.probes.insert("sql-run".into(), button.rect);
        let shortcut = field.has_focus()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        if (button.clicked() || shortcut) && self.job.is_none() && !self.proof {
            let root = self.root.clone();
            let sql = self.sql.clone();
            self.spawn_job(move || {
                Ok(Job::Sql(
                    database::workspace_sql(&root, &sql).map_err(|e| format!("{e:#}")),
                ))
            });
        }
        if let Some(result) = &self.sql_result {
            match result {
                Err(error) => {
                    ui.label(RichText::new(error).color(ui.visuals().error_fg_color));
                }
                Ok(result) => {
                    ui.label(format!(
                        "{} statements · {} rows returned{}",
                        result.statements,
                        result.rows.len(),
                        if result.truncated {
                            " · result capped at 200"
                        } else {
                            ""
                        }
                    ));
                    if !result.columns.is_empty() {
                        egui::ScrollArea::both()
                            .id_salt("sql-results")
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for name in &result.columns {
                                        ui.add_sized(
                                            [180., 25.],
                                            egui::Label::new(RichText::new(name).strong())
                                                .truncate(),
                                        );
                                    }
                                });
                                ui.separator();
                                for row in &result.rows {
                                    ui.horizontal(|ui| {
                                        for cell in row {
                                            let value = cell
                                                .as_str()
                                                .map_or_else(|| cell.to_string(), str::to_owned);
                                            ui.add_sized(
                                                [180., 25.],
                                                egui::Label::new(RichText::new(&value).monospace())
                                                    .truncate(),
                                            )
                                            .on_hover_text(value);
                                        }
                                    });
                                }
                            });
                    }
                }
            }
        }
    }

    fn settings_view(&mut self, ui: &mut egui::Ui) {
        let p = Palette::new(self.settings.light_mode);
        let scroll = egui::ScrollArea::vertical()
            .id_salt("settings-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut changed = false;
                if ui.available_width() >= 760. {
                    ui.columns(2, |columns| {
                        changed |= settings_surface(&mut columns[0], p, |ui| {
                            self.tracking_settings(ui, p)
                        });
                        changed |= settings_surface(&mut columns[1], p, |ui| {
                            self.presentation_settings(ui, p)
                        });
                    });
                } else {
                    changed |= settings_surface(ui, p, |ui| self.tracking_settings(ui, p));
                    ui.add_space(14.);
                    changed |= settings_surface(ui, p, |ui| self.presentation_settings(ui, p));
                }
                if changed {
                    self.save_settings();
                    if self.proof {
                        self.recompute_proof();
                    } else {
                        self.request(false);
                    }
                }
                ui.add_space(12.);
            });
        self.observe_scroll(&scroll);
    }

    fn tracking_settings(&mut self, ui: &mut egui::Ui, p: Palette) -> bool {
        let mut changed = false;
        ui.label(RichText::new("Tracking").font(heading_font(18.)));
        if !native::TRACKING_AVAILABLE && !self.proof {
            ui.label("Live activity capture is currently available on Windows. Saved reports can be opened here.");
            return false;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Idle after");
            changed |= ui
                .add(egui::DragValue::new(&mut self.settings.idle_minutes).range(1..=60))
                .changed();
            ui.label("minutes without input");
        });
        let before = self.startup;
        if setting_check(ui, &mut self.startup, "Start in the tray when I sign in").changed()
            && !self.proof
            && let Err(error) = native::set_startup(self.startup)
        {
            self.startup = before;
            self.notice = error.to_string();
        }
        changed |=
            setting_check(ui, &mut self.settings.store_titles, "Save window titles").changed();
        changed |= setting_check(
            ui,
            &mut self.settings.read_domains,
            "Read domains from the browser address bar",
        )
        .changed();
        if !self.health.browser_status.is_empty() {
            ui.label(
                RichText::new(&self.health.browser_status)
                    .size(12.)
                    .color(p.muted),
            );
        }
        changed |= setting_check(
            ui,
            &mut self.settings.background_playback,
            "Track Spotify playback in the background",
        )
        .changed();

        ui.add_space(14.);
        ui.separator();
        ui.add_space(6.);
        ui.label(RichText::new("Privacy").font(heading_font(18.)));
        let response = setting_check(
            ui,
            &mut self.settings.skip_known_websites,
            "Skip known websites",
        );
        self.probes.insert("privacy-check".into(), response.rect);
        changed |= response.changed();
        let manage = ui
            .horizontal(|ui| ui.button("Manage website exclusions…"))
            .inner;
        self.probes.insert("privacy-manage".into(), manage.rect);
        if manage.clicked() {
            self.exclusion_editor = Some(ExclusionDraft::default());
        }
        changed |= setting_check(
            ui,
            &mut self.settings.skip_sensitive_apps,
            "Skip password managers and security prompts",
        )
        .changed();
        ui.label(
            RichText::new(
                "Website exclusions require a detected domain. Saved records are preserved.",
            )
            .size(12.)
            .color(p.muted),
        );
        changed
    }

    fn presentation_settings(&mut self, ui: &mut egui::Ui, p: Palette) -> bool {
        ui.label(RichText::new("Appearance").font(heading_font(18.)));
        let response = setting_check(ui, &mut self.settings.light_mode, "Light mode");
        self.probes.insert("light-mode".into(), response.rect);
        let mut changed = response.changed();
        if changed {
            configure(ui.ctx(), self.settings.light_mode);
        }
        ui.add_space(14.);
        ui.separator();
        ui.add_space(6.);
        ui.label(RichText::new("Browser companion").font(heading_font(18.)));
        changed |= ui
            .add_enabled_ui(
                (native::TRACKING_AVAILABLE || self.proof) && self.settings.read_domains,
                |ui| {
                    setting_check(
                        ui,
                        &mut self.settings.youtube_metadata,
                        "Track YouTube video details",
                    )
                },
            )
            .inner
            .changed();
        ui.label(
            RichText::new("Daymark for YouTube adds channel, video length, and repeat details.")
                .size(12.)
                .color(p.muted),
        );
        ui.horizontal_wrapped(|ui| {
            ui.hyperlink_to(
                "Install the optional extension",
                format!("{PROJECT_URL}/tree/main/browser-extension"),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
            if !self.settings.read_domains {
                ui.label(
                    RichText::new("Turn on browser domain reading first.")
                        .size(12.)
                        .color(p.muted),
                );
            }
        });
        ui.add_space(12.);
        if ui
            .horizontal(|ui| ui.button("Open data folder"))
            .inner
            .clicked()
            && !self.proof
        {
            native::open_folder(&self.root);
        }
        changed
    }
}

fn database_row(
    ui: &mut egui::Ui,
    p: Palette,
    start: &str,
    duration: &str,
    label: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), RULE_ROW_HEIGHT),
        Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            format!("{label}, {start}, {duration}"),
        )
    });
    let paint = ui.painter();
    if response.hovered() || response.is_pointer_button_down_on() {
        paint.rect_filled(rect, 5., p.raised);
    }
    if response.has_focus() {
        paint.rect_stroke(
            rect,
            5.,
            Stroke::new(1., p.accent),
            egui::StrokeKind::Inside,
        );
    }
    let y = rect.center().y;
    let font = FontId::proportional(13.);
    paint.text(
        egui::pos2(rect.left(), y),
        Align2::LEFT_CENTER,
        start,
        font.clone(),
        p.muted,
    );
    paint.text(
        egui::pos2(rect.left() + 120., y),
        Align2::LEFT_CENTER,
        duration,
        font.clone(),
        p.ink,
    );
    paint.text(
        egui::pos2(rect.right() - 9., y),
        Align2::RIGHT_CENTER,
        "›",
        font.clone(),
        p.muted,
    );
    let mut job =
        egui::text::LayoutJob::simple(label.into(), font, p.ink, (rect.width() - 230.).max(1.));
    job.wrap.max_rows = 1;
    let name = paint.layout_job(job);
    paint.galley(
        egui::pos2(rect.left() + 202., y - name.size().y / 2.),
        name,
        p.ink,
    );
    paint.hline(rect.x_range(), rect.bottom(), Stroke::new(1., p.line));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn settings_surface<T>(
    ui: &mut egui::Ui,
    p: Palette,
    content: impl FnOnce(&mut egui::Ui) -> T,
) -> T {
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1., p.line))
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

impl eframe::App for DaymarkUi {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // UI painting is suspended when hidden/minimized; shutdown must still run.
        if self.quit.as_ref().is_some_and(native::signalled) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui)
    }
}
pub fn native_smoke(output: &std::path::Path) -> Result<()> {
    let lifecycle = std::env::args().any(|arg| arg == "--native-lifecycle");
    let _single = if lifecycle {
        Some(
            native::named_mutex("Local\\Daymark-Rust-UI")
                .context("Close the reporting window before the hidden lifecycle probe")?,
        )
    } else {
        None
    };
    struct Smoke {
        app: DaymarkUi,
        path: PathBuf,
        frames: usize,
        renderer: String,
        started: Instant,
        lifecycle: bool,
    }
    impl eframe::App for Smoke {
        fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
            if self.lifecycle {
                if self.started.elapsed() >= Duration::from_millis(200) {
                    native::signal_ui_quit();
                    let report = serde_json::json!({"kind":"Production UI shutdown logic while hidden; collector left running", "ui_draws":self.frames,"elapsed_seconds":self.started.elapsed().as_secs_f64(),"visible":false});
                    let _ = std::fs::write(&self.path, serde_json::to_vec_pretty(&report).unwrap());
                }
                self.app.logic(ctx, frame);
                ctx.request_repaint_after(Duration::from_millis(20));
                return;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            if self.lifecycle {
                return;
            }
            self.app.draw(ui);
            self.frames += 1;
            let elapsed = self.started.elapsed();
            let ready = self.app.snapshot_source_revision == Some(self.app.source_revision);
            if (self.frames >= 5 && ready) || elapsed >= Duration::from_secs(10) {
                let report = serde_json::json!({
                    "kind":"Actual native OpenGL UI, hidden and never activated",
                    "frames":self.frames,
                    "renderer":self.renderer,
                    "elapsed_seconds":elapsed.as_secs_f64(),
                    "visible":false,
                    "month_report_ready":ready,
                    "month_report_records":self.app.rows.len(),
                    "warnings":self.app.warnings,
                });
                let _ = std::fs::write(&self.path, serde_json::to_vec_pretty(&report).unwrap());
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
    let path = output.to_owned();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240., 800.])
            .with_visible(false)
            .with_active(false),
        renderer: eframe::Renderer::Glow,
        run_and_return: false,
        ..Default::default()
    };
    eframe::run_native(
        "Daymark hidden validation",
        options,
        Box::new(move |cc| {
            use eframe::glow::HasContext;
            install_fonts(&cc.egui_ctx);
            configure(&cc.egui_ctx, false);
            let renderer = cc
                .gl
                .as_ref()
                .map(|gl| unsafe { gl.get_parameter_string(eframe::glow::RENDERER) })
                .unwrap_or_default();
            let mut app = DaymarkUi::new(lifecycle)?;
            if lifecycle {
                app.quit = Some(native::ui_quit_event());
                cc.egui_ctx.request_repaint();
            } else {
                // Use the real report worker while leaving the user's window and collector alone.
                app.quit = None;
                app.from = app.to - chrono::Duration::days(29);
                app.last_refresh = Instant::now() - Duration::from_secs(60);
            }
            Ok(Box::new(Smoke {
                app,
                path,
                frames: 0,
                renderer,
                started: Instant::now(),
                lifecycle,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))
}
pub fn run() -> Result<()> {
    let Some(_single) = native::named_mutex("Local\\Daymark-Rust-UI") else {
        native::show_existing_ui();
        return Ok(());
    };
    native::ensure_collector()?;
    let settings = Settings::load()?;
    let icon = image::load_from_memory(include_bytes!("../assets/daymark.png"))?.into_rgba8();
    let (width, height) = icon.dimensions();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240., 800.])
            .with_maximized(true)
            .with_min_inner_size([800., 500.])
            .with_icon(egui::IconData {
                rgba: icon.into_raw(),
                width,
                height,
            }),
        renderer: eframe::Renderer::Glow,
        run_and_return: false,
        ..Default::default()
    };
    eframe::run_native(
        "Daymark",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            configure(&cc.egui_ctx, settings.light_mode);
            let mut app = DaymarkUi::new(false)?;
            let args: Vec<_> = std::env::args().collect();
            if let Some(i) = args.iter().position(|a| a == "--page") {
                if args
                    .get(i + 1)
                    .is_some_and(|a| a.eq_ignore_ascii_case("Charts"))
                {
                    app.page = Page::Charts
                } else if args
                    .get(i + 1)
                    .is_some_and(|a| a.eq_ignore_ascii_case("Usage"))
                {
                    app.page = Page::Usage
                }
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))
}
pub use model::date_range;
fn table_rows(snapshot: &Snapshot, mode: usize, search: &str) -> Vec<TableRow> {
    let search = search.to_lowercase();
    let matches = |r: &&crate::analysis::Row| crate::analysis::matches_search(r, &search);
    if mode == 2 {
        return snapshot
            .rows
            .iter()
            .rev()
            .filter(matches)
            .take(3000)
            .map(|r| {
                let a = &r.activity;
                TableRow {
                    label: chrono::DateTime::from_timestamp_millis(a.start)
                        .unwrap()
                        .with_timezone(&Local)
                        .format("%-d %b %H:%M:%S")
                        .to_string(),
                    category: r.category.to_string(),
                    seconds: a.seconds(),
                    detail: if let Some(video) = &a.youtube {
                        format!(
                            "{}  ·  {}  ·  {}  {}  {}",
                            video_summary(
                                video.duration_seconds,
                                video.loop_enabled,
                                video.restart_observed
                            )
                            .unwrap_or_else(|| "YouTube".into()),
                            video.channel_name,
                            r.app_name,
                            a.domain,
                            a.title
                        )
                    } else {
                        format!("{}  {}  {}", r.app_name, a.domain, a.title)
                    },
                    kind: if a.domain.is_empty() { "App" } else { "Domain" }.into(),
                    pattern: if a.domain.is_empty() {
                        a.app.to_string()
                    } else {
                        a.domain.to_string()
                    },
                    title: (!a.domain.is_empty() && !a.title.is_empty()).then(|| a.title.clone()),
                    video: a.youtube.clone(),
                }
            })
            .collect();
    }
    let mut groups = BTreeMap::new();
    for r in snapshot.rows.iter().filter(matches) {
        let a = &r.activity;
        if mode == 1 && a.domain.is_empty() {
            continue;
        }
        let label = if a.state.as_ref() != "active" {
            "Idle"
        } else if mode == 1 {
            a.domain.as_ref()
        } else {
            r.app_name.as_ref()
        };
        let browser = if mode == 1 { r.app_name.as_ref() } else { "" };
        let entry = groups
            .entry((label, r.category.as_ref(), browser))
            .or_insert_with(|| TableRow {
                label: label.into(),
                category: r.category.to_string(),
                seconds: 0.,
                detail: if mode == 1 {
                    browser.into()
                } else {
                    String::new()
                },
                kind: if mode == 1 { "Domain" } else { "App" }.into(),
                pattern: if mode == 1 {
                    label.into()
                } else {
                    a.app.to_string()
                },
                title: None,
                video: None,
            });
        if mode == 0 && !entry.pattern.eq_ignore_ascii_case(&a.app) {
            entry.pattern.clear();
        }
        entry.seconds += a.seconds();
    }
    let mut rows: Vec<_> = groups.into_values().collect();
    rows.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    rows
}
pub fn draw_logo(painter: &egui::Painter, at: Pos2, c: Color32, size: f32) {
    let point = |x: f32, y: f32| at + Vec2::new(x, y) * size;
    let badge = Rect::from_min_size(at, Vec2::splat(size));
    painter.rect_filled(badge, size * 0.25, rgb(18, 28, 43));
    painter.rect_stroke(
        badge,
        size * 0.25,
        Stroke::new(1., c),
        egui::StrokeKind::Inside,
    );
    let edge = rgb(184, 214, 255);
    let line = size * 0.075;
    painter.add(egui::Shape::line(
        vec![
            point(0.27, 0.24),
            point(0.73, 0.24),
            point(0.72, 0.34),
            point(0.54, 0.49),
            point(0.72, 0.65),
            point(0.73, 0.77),
            point(0.27, 0.77),
            point(0.28, 0.65),
            point(0.46, 0.49),
            point(0.28, 0.34),
            point(0.27, 0.24),
        ],
        Stroke::new(line, edge),
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![point(0.37, 0.70), point(0.63, 0.70), point(0.50, 0.57)],
        rgb(255, 201, 113),
        Stroke::NONE,
    ));
}
#[derive(Clone, Debug, PartialEq)]
pub struct ChartHover {
    pub label: String,
    pub category: Option<String>,
    pub seconds: f64,
    pub bucket_index: usize,
    pub clicked: bool,
}
enum RowAction {
    Toggle,
    Inspect(Option<String>),
}
fn video_summary(duration: Option<u32>, looping: bool, repeat: bool) -> Option<String> {
    let mut descriptions = Vec::new();
    if let Some(seconds) = duration {
        descriptions.push(format!("Length {}", model::duration(f64::from(seconds))));
    }
    if looping {
        descriptions.push("Loop enabled".into());
    }
    if repeat {
        descriptions.push("Restart observed".into());
    }
    (!descriptions.is_empty()).then(|| descriptions.join(" · "))
}

#[derive(Clone, Copy)]
enum RowLayout {
    Report,
    Inspector { allow_hover: bool },
}

fn paint_usage_row(
    ui: &mut egui::Ui,
    node: &Node,
    expanded: bool,
    total: f64,
    light: bool,
    layout: RowLayout,
) -> Option<RowAction> {
    let compact = matches!(layout, RowLayout::Inspector { .. });
    let allow_hover = !matches!(layout, RowLayout::Inspector { allow_hover: false });
    let p = Palette::new(light);
    let total = total.max(1.);
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(
            ui.available_width(),
            if compact {
                DETAIL_ROW_HEIGHT
            } else {
                USAGE_ROW_HEIGHT
            },
        ),
        Sense::click(),
    );
    if allow_hover && response.hovered() {
        ui.painter().rect_filled(rect, 3., p.raised);
    }
    let x = rect.left() + node.depth as f32 * if compact { 12. } else { 17. };
    let text_y = if compact {
        rect.top() + 13.
    } else {
        rect.center().y
    };
    if !node.children.is_empty() {
        let center = Pos2::new(x + 5., text_y);
        let points = if expanded {
            vec![
                center + Vec2::new(-4., -2.),
                center + Vec2::new(4., -2.),
                center + Vec2::new(0., 3.),
            ]
        } else {
            vec![
                center + Vec2::new(-2., -4.),
                center + Vec2::new(-2., 4.),
                center + Vec2::new(3., 0.),
            ]
        };
        ui.painter()
            .add(egui::Shape::convex_polygon(points, p.muted, Stroke::NONE));
    }
    let label_rect = Rect::from_min_max(
        Pos2::new(x + 18., rect.top()),
        Pos2::new(
            if compact {
                rect.right() - 70.
            } else {
                rect.left() + rect.width() * 0.48
            },
            rect.bottom(),
        ),
    );
    ui.painter().with_clip_rect(label_rect).text(
        Pos2::new(label_rect.left(), text_y),
        Align2::LEFT_CENTER,
        node.name.as_ref(),
        FontId::proportional(13.),
        p.ink,
    );
    let bar = if compact {
        Rect::from_min_size(
            Pos2::new(x + 18., rect.top() + 27.),
            Vec2::new((rect.right() - x - 24.).max(12.), 4.),
        )
    } else {
        Rect::from_min_size(
            Pos2::new(rect.left() + rect.width() * 0.50, rect.top() + 10.),
            Vec2::new((rect.width() * 0.31).max(20.), 12.),
        )
    };
    ui.painter().rect_filled(bar, 0., p.raised);
    let pointer = if allow_hover || response.clicked() {
        response.hover_pos()
    } else {
        None
    };
    let mut cursor = bar.left();
    let mut category = None;
    for (name, seconds) in &node.parts {
        let width = bar.width() * (*seconds / total) as f32;
        if chart_segment(
            ui.painter(),
            Rect::from_min_size(Pos2::new(cursor, bar.top()), Vec2::new(width, bar.height())),
            pointer,
            name,
            light,
        ) {
            category = Some(name.to_string());
        }
        cursor += width;
    }
    ui.painter().text(
        Pos2::new(rect.right() - if compact { 6. } else { 63. }, text_y),
        Align2::RIGHT_CENTER,
        model::duration(node.seconds),
        FontId::proportional(12.),
        p.ink,
    );
    if !compact {
        ui.painter().text(
            Pos2::new(rect.right() - 2., rect.center().y),
            Align2::RIGHT_CENTER,
            format!("{:.1}%", node.seconds / total * 100.),
            FontId::proportional(11.),
            p.muted,
        );
    }
    let action = if response.clicked() {
        if response.interact_pointer_pos().is_some_and(|pos| {
            if compact {
                pos.y >= bar.top() - 4. || pos.x >= label_rect.right()
            } else {
                pos.x >= bar.left()
            }
        }) || node.children.is_empty()
        {
            Some(RowAction::Inspect(category.clone()))
        } else {
            Some(RowAction::Toggle)
        }
    } else {
        None
    };
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !allow_hover || !response.hovered() {
        return action;
    }
    let tip = if let Some(category) = &category {
        format!(
            "{}\n{}: {}",
            node.name,
            category,
            model::duration(node.parts.get(category.as_str()).copied().unwrap_or(0.))
        )
    } else {
        let description = node.video.as_ref().and_then(|video| {
            video_summary(
                video.duration_seconds,
                video.loop_enabled,
                video.restart_observed,
            )
        });
        format!(
            "{}{}\n{}",
            node.channel
                .as_ref()
                .map_or(node.detail.as_ref(), |id| id.as_ref()),
            description.map(|d| format!("\n{d}")).unwrap_or_default(),
            node.parts
                .iter()
                .map(|(category, seconds)| format!("{category}: {}", model::duration(*seconds)))
                .collect::<Vec<_>>()
                .join("\n")
        )
    };
    response.on_hover_text(tip);
    action
}
fn chart_segment(
    painter: &egui::Painter,
    rect: Rect,
    pointer: Option<Pos2>,
    category: &str,
    light: bool,
) -> bool {
    let hovered = pointer.is_some_and(|pos| rect.contains(pos));
    let fill = color(category, light);
    painter.rect_filled(
        rect,
        0.,
        if hovered {
            fill.lerp_to_gamma(Color32::WHITE, 0.24)
        } else {
            fill
        },
    );
    if hovered {
        painter.rect_stroke(
            rect,
            0.,
            Stroke::new(1., Palette::new(light).ink),
            egui::StrokeKind::Inside,
        );
    }
    hovered
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChartSurface {
    Overview,
    Report,
    Export,
}

pub fn paint_chart(
    ui: &mut egui::Ui,
    snapshot: &Snapshot,
    kind: ChartKind,
    light: bool,
    height: f32,
    surface: ChartSurface,
) -> Option<ChartHover> {
    let branding = surface == ChartSurface::Export;
    let detailed = surface != ChartSurface::Overview;
    let p = Palette::new(light);
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(300.), height),
        Sense::click(),
    );
    let painter = ui.painter_at(rect);
    let pointer = response
        .hover_pos()
        .filter(|pos| ui.clip_rect().contains(*pos));
    let mut hovered = None;
    if branding {
        painter.rect_filled(rect, 9., p.surface);
        painter.rect_stroke(rect, 9., Stroke::new(1., p.line), egui::StrokeKind::Inside);
    }
    let left = rect.left() + 22.;
    let top = rect.top() + 20.;
    painter.text(
        Pos2::new(left, top),
        Align2::LEFT_TOP,
        snapshot.title(kind),
        FontId::proportional(if detailed { 21. } else { 16. }),
        p.ink,
    );
    if branding {
        painter.text(
            Pos2::new(left, top + 32.),
            Align2::LEFT_TOP,
            format!(
                "{} · {}{}",
                snapshot.period(),
                if snapshot.include_idle {
                    "Active + idle"
                } else {
                    "Active time"
                },
                if snapshot.filter == "All categories" {
                    String::new()
                } else {
                    format!(" · {}", snapshot.filter)
                }
            ),
            FontId::proportional(12.),
            p.muted,
        );
        let brand = painter.layout_no_wrap("Daymark".into(), heading_font(16.), p.ink);
        let brand_left = rect.right() - 22. - brand.size().x;
        draw_logo(
            &painter,
            Pos2::new(brand_left - 29., top - 2.),
            p.accent,
            21.,
        );
        painter.galley(Pos2::new(brand_left, top), brand, p.ink);
        painter.text(
            Pos2::new(rect.right() - 22., top + 29.),
            Align2::RIGHT_TOP,
            PROJECT_URL,
            FontId::proportional(10.),
            p.muted,
        );
    }
    let buckets = snapshot.buckets(kind);
    let mut parts: BTreeMap<Arc<str>, f64> = BTreeMap::new();
    for bucket in buckets.iter() {
        for (c, s) in &bucket.parts {
            *parts.entry(c.clone()).or_default() += s
        }
    }
    let mut legend: Vec<_> = parts.into_iter().collect();
    legend.sort_by(|a, b| b.1.total_cmp(&a.1));
    let footer = if detailed {
        (legend.len().div_ceil(4) as f32 * 24. + 26.).max(35.)
            + if snapshot.coverage.is_empty() {
                0.
            } else {
                22.
            }
    } else {
        18.
    };
    let bottom = rect.bottom() - footer;
    let chart_top = top + if branding { 79. } else { 49. };
    if buckets.iter().all(|b| b.seconds() <= 0.) {
        painter.text(
            Pos2::new(left, chart_top + 30.),
            Align2::LEFT_TOP,
            if kind == ChartKind::Websites {
                "No website domains recorded in this range."
            } else {
                "No activity in this date range."
            },
            FontId::proportional(15.),
            p.muted,
        );
    } else if matches!(
        kind,
        ChartKind::Categories | ChartKind::Apps | ChartKind::Websites
    ) {
        let label_width = (rect.width() * 0.24).clamp(140., 225.);
        let plot_left = left + label_width;
        let plot_width = (rect.right() - 111. - plot_left).max(30.);
        let max = buckets.iter().map(Bucket::seconds).fold(1., f64::max);
        let step = if buckets.is_empty() {
            34.
        } else {
            ((bottom - chart_top - 10.) / buckets.len() as f32).min(35.)
        };
        for (i, bucket) in buckets.iter().enumerate() {
            let y = chart_top + i as f32 * step;
            if pointer.is_some_and(|pos| pos.y >= y && pos.y < y + step) {
                hovered = Some(ChartHover {
                    label: bucket.label.clone(),
                    category: None,
                    seconds: bucket.seconds(),
                    bucket_index: i,
                    clicked: response.clicked(),
                });
            }
            painter
                .with_clip_rect(Rect::from_min_max(
                    Pos2::new(left, y),
                    Pos2::new(plot_left - 10., y + 28.),
                ))
                .text(
                    Pos2::new(left, y + 9.),
                    Align2::LEFT_CENTER,
                    &bucket.label,
                    FontId::proportional(13.),
                    p.ink,
                );
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(plot_left, y + 2.), Vec2::new(plot_width, 15.)),
                0.,
                p.raised,
            );
            let mut x = plot_left;
            for (c, s) in &bucket.parts {
                let width = plot_width * (*s / max) as f32;
                if chart_segment(
                    &painter,
                    Rect::from_min_size(Pos2::new(x, y + 2.), Vec2::new(width, 15.)),
                    pointer,
                    c,
                    light,
                ) {
                    hovered = Some(ChartHover {
                        label: bucket.label.clone(),
                        category: Some(c.to_string()),
                        seconds: *s,
                        bucket_index: i,
                        clicked: response.clicked(),
                    });
                }
                x += width;
            }
            painter.text(
                Pos2::new(rect.right() - 95., y + 9.),
                Align2::LEFT_CENTER,
                model::duration(bucket.seconds()),
                FontId::proportional(12.),
                p.ink,
            );
        }
    } else {
        let plot_left = left + 47.;
        let plot_right = rect.right() - 23.;
        let base = bottom - 24.;
        let plot_height = (base - chart_top).max(60.);
        let max = buckets.iter().map(Bucket::seconds).fold(1., f64::max);
        let scale = if max <= 3600. {
            (max / 300.).ceil() * 300.
        } else {
            (max / 3600.).ceil() * 3600.
        }
        .max(60.);
        for i in 0..=4 {
            let y = base - i as f32 / 4. * plot_height;
            painter.line_segment(
                [Pos2::new(plot_left, y), Pos2::new(plot_right, y)],
                Stroke::new(1., p.line),
            );
            painter.text(
                Pos2::new(plot_left - 9., y),
                Align2::RIGHT_CENTER,
                model::duration(scale * i as f64 / 4.),
                FontId::proportional(10.),
                p.muted,
            );
        }
        let slot = (plot_right - plot_left) / buckets.len().max(1) as f32;
        let width = slot * 0.72;
        for (i, bucket) in buckets.iter().enumerate() {
            let x = plot_left + i as f32 * slot + (slot - width) / 2.;
            if pointer.is_some_and(|pos| {
                pos.x >= plot_left + i as f32 * slot
                    && pos.x < plot_left + (i + 1) as f32 * slot
                    && pos.y >= chart_top
                    && pos.y <= base + 24.
            }) {
                hovered = Some(ChartHover {
                    label: bucket.label.clone(),
                    category: None,
                    seconds: bucket.seconds(),
                    bucket_index: i,
                    clicked: response.clicked(),
                });
            }
            let mut y = base;
            for (c, s) in &bucket.parts {
                let h = plot_height * (*s / scale) as f32;
                y -= h;
                if h > 0.
                    && chart_segment(
                        &painter,
                        Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, h)),
                        pointer,
                        c,
                        light,
                    )
                {
                    hovered = Some(ChartHover {
                        label: bucket.label.clone(),
                        category: Some(c.to_string()),
                        seconds: *s,
                        bucket_index: i,
                        clicked: response.clicked(),
                    });
                }
            }
            if i % buckets.len().div_ceil(8).max(1) == 0 {
                painter.text(
                    Pos2::new(x + width / 2., base + 12.),
                    Align2::CENTER_TOP,
                    &bucket.label,
                    FontId::proportional(10.),
                    p.muted,
                );
            }
        }
    }
    if let Some(hit) = &hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        egui::Tooltip::for_widget(&response)
            .at_pointer()
            .show(|ui| {
                ui.strong(&hit.label);
                if let Some(category) = &hit.category {
                    ui.colored_label(category_text(category, light), category);
                    ui.label(model::duration(hit.seconds));
                } else {
                    ui.label(model::duration(hit.seconds));
                    if let Some(bucket) = buckets.iter().find(|bucket| bucket.label == hit.label) {
                        for (category, seconds) in &bucket.parts {
                            ui.horizontal(|ui| {
                                ui.colored_label(category_text(category, light), category.as_ref());
                                ui.label(model::duration(*seconds));
                            });
                        }
                    }
                }
            });
    }
    if detailed {
        for (i, (category, _)) in legend.iter().enumerate() {
            let x = left + (i % 4) as f32 * (rect.width() - 44.) / 4.;
            let y = bottom + 14. + (i / 4) as f32 * 24.;
            painter.circle_filled(Pos2::new(x + 4., y + 7.), 4., color(category, light));
            painter.text(
                Pos2::new(x + 15., y + 7.),
                Align2::LEFT_CENTER,
                category.as_ref(),
                FontId::proportional(11.),
                p.muted,
            );
        }
        if !snapshot.coverage.is_empty() {
            painter.text(
                Pos2::new(left, rect.bottom() - 18.),
                Align2::LEFT_CENTER,
                &snapshot.coverage,
                FontId::proportional(11.),
                p.muted,
            );
        }
    }
    hovered
}

#[cfg(test)]
mod report_tests {
    use super::*;

    #[test]
    fn database_search_keeps_focus_and_draft_during_load() {
        let mut app = DaymarkUi::fixture(PathBuf::from("daymark-test-fixture"));
        app.proof = false;
        app.last_health = Instant::now();
        app.page = Page::Data;
        app.database.initialized = true;
        app.database_query = "current".into();
        let (worker, receiver) = mpsc::channel();
        app.job = Some(receiver);
        let ctx = egui::Context::default();
        let frame = |events| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1240., 800.))),
            focused: true,
            events,
            ..Default::default()
        };
        let step = |app: &mut DaymarkUi, events| {
            let mut output = ctx.run_ui(frame(events), |ui| app.draw(ui));
            output.textures_delta.clear();
        };
        step(&mut app, vec![]);
        step(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::F,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
        );
        assert!(ctx.memory(|m| m.focused().is_some()));
        step(&mut app, vec![egui::Event::Text(" new".into())]);
        assert_eq!(app.database_query, "current new");
        worker
            .send(Job::Database(DatabaseView {
                applied_filter: "current".into(),
                initialized: true,
                ..Default::default()
            }))
            .unwrap_or_else(|_| panic!("Could not send synthetic database result"));
        app.poll(&ctx);
        assert_eq!(app.database.applied_filter, "current");
        assert_eq!(app.database_query, "current new");
        assert!(app.database_find_at.is_some());
    }

    #[test]
    fn live_refresh_does_not_invalidate_a_month_load_in_progress() {
        let mut app = DaymarkUi::new(true).unwrap();
        app.proof = false;
        app.last_health = Instant::now();
        app.last_refresh = Instant::now() - Duration::from_secs(60);
        app.from = app.to - chrono::Duration::days(29);
        let (_worker, receiver) = mpsc::sync_channel(1);
        app.job = Some(receiver);
        let ctx = egui::Context::default();
        app.poll(&ctx);
        assert!(!app.pending_reload);
        assert_eq!(app.generation, 0);
        assert_eq!(app.source_revision, 0);

        // Historical periods stay cached once their worker finishes.
        app.job = None;
        app.to = app.to.pred_opt().unwrap();
        app.poll(&ctx);
        assert!(!app.pending_reload);
        assert!(app.job.is_none());
    }
}
