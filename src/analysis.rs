use crate::model::{Activity, Settings, domain_matches, is_browser};
use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, Timelike, Utc};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, OnceLock},
};

pub type Parts = BTreeMap<Arc<str>, f64>;
#[derive(Clone)]
pub struct Row {
    pub activity: Arc<Activity>,
    pub category: Arc<str>,
    pub app_name: Arc<str>,
}
#[derive(Clone)]
pub struct Snapshot {
    pub rows: Arc<Vec<Row>>,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub include_idle: bool,
    pub filter: String,
    pub coverage: String,
    pub active_seconds: f64,
    pub apps_used: usize,
    total: f64,
    totals_cache: Arc<OnceLock<Arc<Parts>>>,
    buckets_cache: Arc<[OnceLock<Arc<Vec<Bucket>>>; 5]>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChartKind {
    Categories,
    OverTime,
    Hours,
    Apps,
    Websites,
}
pub const CHARTS: [(ChartKind, &str); 5] = [
    (ChartKind::Categories, "Categories"),
    (ChartKind::OverTime, "Over time"),
    (ChartKind::Hours, "Hours"),
    (ChartKind::Apps, "Apps"),
    (ChartKind::Websites, "Websites"),
];
#[derive(Clone)]
pub struct Bucket {
    pub label: String,
    pub parts: Parts,
    pub scope: DetailScope,
}
#[derive(Clone, Debug, PartialEq)]
pub enum DetailScope {
    Category(Arc<str>),
    App(Arc<str>),
    Domain(Arc<str>),
    Day(NaiveDate),
    Month(NaiveDate),
    Hour(u32),
    Usage {
        group: String,
        path: Vec<UsageKey>,
        direct: bool,
        search: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum UsageKey {
    Text(Arc<str>),
    Channel(Arc<str>),
}
#[derive(Clone)]
pub struct DetailRequest {
    pub label: String,
    pub scope: DetailScope,
    pub category: Option<Arc<str>>,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum TimeBucket {
    Hour(u32),
    Day(NaiveDate),
    Month(NaiveDate),
}

#[derive(Default)]
struct LocalMinute(Option<(i64, NaiveDate, u32)>);

fn system_local(utc: DateTime<Utc>) -> DateTime<FixedOffset> {
    utc.with_timezone(&Local).fixed_offset()
}

impl LocalMinute {
    // Store records arrive in chronological order. Use the same local-time
    // conversion for every interval in a UTC minute, including repeated DST hours.
    fn at(
        &mut self,
        timestamp: i64,
        localize: &impl Fn(DateTime<Utc>) -> DateTime<FixedOffset>,
    ) -> (NaiveDate, u32, i64) {
        let minute = timestamp.div_euclid(60_000);
        let boundary = (minute + 1) * 60_000;
        if let Some((cached, day, hour)) = self.0
            && cached == minute
        {
            return (day, hour, boundary);
        }
        let local = localize(DateTime::from_timestamp_millis(timestamp).unwrap());
        let (day, hour) = (local.date_naive(), local.hour());
        if local.offset().local_minus_utc() % 60 == 0 {
            self.0 = Some((minute, day, hour));
        }
        (day, hour, boundary)
    }
}
impl Bucket {
    pub fn seconds(&self) -> f64 {
        self.parts.values().sum()
    }
}
impl Snapshot {
    pub fn select(&self, request: &DetailRequest) -> Self {
        let mut rows = Vec::new();
        let mut clock = LocalMinute::default();
        for row in self.rows.iter() {
            if request
                .category
                .as_ref()
                .is_some_and(|category| category != &row.category)
            {
                continue;
            }
            let a = &row.activity;
            let matches = match &request.scope {
                DetailScope::Category(category) => category == &row.category,
                DetailScope::App(app) => a.state.as_ref() == "active" && &row.app_name == app,
                DetailScope::Domain(domain) => a.state.as_ref() == "active" && &a.domain == domain,
                DetailScope::Usage {
                    group,
                    path,
                    direct,
                    search,
                } => {
                    let actual = activity_path(row, group);
                    actual.len() >= path.len()
                        && actual.iter().zip(path).all(|(part, key)| match key {
                            UsageKey::Text(text) => {
                                part.channel.is_none() && part.label == text.as_ref()
                            }
                            UsageKey::Channel(id) => part.channel == Some(id),
                        })
                        && (!direct || actual.len() == path.len())
                        && matches_search(row, search)
                }
                _ => true,
            };
            if !matches {
                continue;
            }
            if !matches!(
                request.scope,
                DetailScope::Day(_) | DetailScope::Month(_) | DetailScope::Hour(_)
            ) {
                rows.push(row.clone());
                continue;
            }
            let mut cursor = a.start;
            let mut run: Option<(i64, i64)> = None;
            while cursor < a.end {
                let (day, hour, boundary) = clock.at(cursor, &system_local);
                let matches = match request.scope {
                    DetailScope::Day(wanted) => day == wanted,
                    DetailScope::Month(wanted) => {
                        day.year() == wanted.year() && day.month() == wanted.month()
                    }
                    DetailScope::Hour(wanted) => hour == wanted,
                    _ => unreachable!(),
                };
                let end = a.end.min(boundary);
                if matches {
                    if let Some((_, previous)) = &mut run {
                        *previous = end;
                    } else {
                        run = Some((cursor, end));
                    }
                } else if let Some((start, end)) = run.take() {
                    rows.push(clipped_row(row, start, end));
                }
                cursor = end;
            }
            if let Some((start, end)) = run {
                rows.push(clipped_row(row, start, end));
            }
        }
        let mut selected = self.clone();
        selected.total = rows.iter().map(|row| row.activity.seconds()).sum();
        selected.active_seconds = rows
            .iter()
            .filter(|row| row.activity.state.as_ref() == "active")
            .map(|row| row.activity.seconds())
            .sum();
        selected.apps_used = rows
            .iter()
            .filter(|row| row.activity.state.as_ref() == "active")
            .map(|row| row.app_name.clone())
            .collect::<HashSet<_>>()
            .len();
        selected.rows = Arc::new(rows);
        selected.totals_cache = Arc::new(OnceLock::new());
        selected.buckets_cache = Arc::new(std::array::from_fn(|_| OnceLock::new()));
        selected
    }
    pub fn new(
        data: &[Arc<Activity>],
        settings: &Settings,
        from: NaiveDate,
        to: NaiveDate,
        idle: bool,
        category: &str,
        coverage: &str,
    ) -> Self {
        let mut names: HashMap<&str, Arc<str>> = HashMap::new();
        let mut classifications = HashMap::new();
        let mut app_names: HashMap<&str, Arc<str>> = HashMap::new();
        let mut total = 0.;
        let mut active_seconds = 0.;
        let mut apps = HashSet::new();
        let rows: Vec<Row> = data
            .iter()
            .filter_map(|a| {
                let active = a.state.as_ref() == "active";
                if !idle && !active {
                    return None;
                }
                let c = if active {
                    classifications
                        .entry((
                            a.app.as_ref(),
                            a.title.as_ref(),
                            a.domain.as_ref(),
                            a.path.as_ref(),
                            a.youtube.as_ref().map(|video| video.channel_id.as_ref()),
                        ))
                        .or_insert_with(|| settings.classify(a))
                } else {
                    &settings.classify(a)
                };
                if c.exclude || (category != "All categories" && c.category != category) {
                    return None;
                }
                let app_name = app_names
                    .entry(&a.app)
                    .or_insert_with(|| settings.display_app(&a.app).as_ref().into())
                    .clone();
                let seconds = a.seconds();
                total += seconds;
                if active {
                    active_seconds += seconds;
                    apps.insert(app_name.clone());
                }
                Some(Row {
                    activity: a.clone(),
                    app_name,
                    category: names
                        .entry(c.category)
                        .or_insert_with(|| c.category.into())
                        .clone(),
                })
            })
            .collect();
        Self {
            rows: Arc::new(rows),
            from,
            to,
            include_idle: idle,
            filter: category.into(),
            coverage: coverage.into(),
            active_seconds,
            apps_used: apps.len(),
            total,
            totals_cache: Arc::new(OnceLock::new()),
            buckets_cache: Arc::new(std::array::from_fn(|_| OnceLock::new())),
        }
    }
    pub fn total(&self) -> f64 {
        self.total
    }
    pub fn period(&self) -> String {
        if self.from == self.to {
            self.from.format("%-d %B %Y").to_string()
        } else {
            format!(
                "{} to {}",
                self.from.format("%-d %b %Y"),
                self.to.format("%-d %b %Y")
            )
        }
    }
    pub fn totals(&self) -> Arc<Parts> {
        self.totals_cache
            .get_or_init(|| {
                let mut out = Parts::new();
                for row in self.rows.iter() {
                    *out.entry(row.category.clone()).or_default() += row.activity.seconds()
                }
                Arc::new(out)
            })
            .clone()
    }
    pub fn title(&self, kind: ChartKind) -> &str {
        match kind {
            ChartKind::Categories => "Time by category",
            ChartKind::OverTime => {
                if (self.to - self.from).num_days() > 60 {
                    "Activity by month"
                } else {
                    "Activity by day"
                }
            }
            ChartKind::Hours => "Activity by hour of day",
            ChartKind::Apps => "Most used apps",
            ChartKind::Websites => "Most used websites",
        }
    }
    pub fn buckets(&self, kind: ChartKind) -> Arc<Vec<Bucket>> {
        self.buckets_cache[kind as usize]
            .get_or_init(|| Arc::new(self.compute_buckets(kind, system_local)))
            .clone()
    }
    fn compute_buckets(
        &self,
        kind: ChartKind,
        localize: impl Fn(DateTime<Utc>) -> DateTime<FixedOffset>,
    ) -> Vec<Bucket> {
        if kind == ChartKind::Categories {
            let mut values: Vec<_> = self
                .totals()
                .iter()
                .map(|(label, seconds)| Bucket {
                    label: label.to_string(),
                    scope: DetailScope::Category(label.clone()),
                    parts: BTreeMap::from([(label.clone(), *seconds)]),
                })
                .collect();
            values.sort_by(|a, b| b.seconds().total_cmp(&a.seconds()));
            return values;
        }
        if matches!(kind, ChartKind::Apps | ChartKind::Websites) {
            let mut groups: BTreeMap<String, Parts> = BTreeMap::new();
            for row in self.rows.iter() {
                let a = &row.activity;
                if a.state.as_ref() != "active"
                    || (kind == ChartKind::Websites && a.domain.is_empty())
                {
                    continue;
                }
                let name = if kind == ChartKind::Apps {
                    row.app_name.as_ref()
                } else {
                    a.domain.as_ref()
                };
                *groups
                    .entry(name.into())
                    .or_default()
                    .entry(row.category.clone())
                    .or_default() += a.seconds()
            }
            let mut values: Vec<_> = groups
                .into_iter()
                .map(|(label, parts)| Bucket {
                    scope: if kind == ChartKind::Apps {
                        DetailScope::App(label.as_str().into())
                    } else {
                        DetailScope::Domain(label.as_str().into())
                    },
                    label,
                    parts,
                })
                .collect();
            values.sort_by(|a, b| b.seconds().total_cmp(&a.seconds()));
            values.truncate(12);
            return values;
        }
        let monthly = (self.to - self.from).num_days() > 60;
        let mut groups = BTreeMap::<TimeBucket, Parts>::new();
        if kind == ChartKind::Hours {
            for hour in 0..24 {
                groups.insert(TimeBucket::Hour(hour), Parts::new());
            }
        } else {
            let mut date = if monthly {
                self.from.with_day(1).unwrap()
            } else {
                self.from
            };
            for _ in 0..20000 {
                if date > self.to {
                    break;
                }
                let key = if monthly {
                    TimeBucket::Month(date)
                } else {
                    TimeBucket::Day(date)
                };
                groups.insert(key, Parts::new());
                date = if monthly {
                    date.checked_add_months(chrono::Months::new(1)).unwrap()
                } else {
                    date.succ_opt().unwrap()
                };
            }
        }
        let mut clock = LocalMinute::default();
        for row in self.rows.iter() {
            let mut cursor = row.activity.start;
            while cursor < row.activity.end {
                let (day, hour, boundary) = clock.at(cursor, &localize);
                let key = if kind == ChartKind::Hours {
                    TimeBucket::Hour(hour)
                } else if monthly {
                    TimeBucket::Month(day.with_day(1).unwrap())
                } else {
                    TimeBucket::Day(day)
                };
                let end = row.activity.end.min(boundary);
                *groups
                    .entry(key)
                    .or_default()
                    .entry(row.category.clone())
                    .or_default() += (end - cursor) as f64 / 1000.;
                cursor = end;
            }
        }
        groups
            .into_iter()
            .map(|(key, parts)| {
                let (scope, label) = match key {
                    TimeBucket::Hour(hour) => (DetailScope::Hour(hour), format!("{hour:02}:00")),
                    TimeBucket::Day(day) => {
                        (DetailScope::Day(day), day.format("%-d %b").to_string())
                    }
                    TimeBucket::Month(day) => {
                        (DetailScope::Month(day), day.format("%b %Y").to_string())
                    }
                };
                Bucket {
                    label,
                    scope,
                    parts,
                }
            })
            .collect()
    }
}
#[derive(Clone)]
pub struct Node {
    pub key: u64,
    pub name: Arc<str>,
    pub depth: usize,
    pub seconds: f64,
    pub parts: Parts,
    pub children: Vec<usize>,
    pub detail: Arc<str>,
    pub parent: Option<usize>,
    pub direct: bool,
    pub channel: Option<Arc<str>>,
    pub video: Option<VideoSummary>,
}

#[derive(Clone)]
pub struct VideoSummary {
    pub duration_seconds: Option<u32>,
    pub loop_enabled: bool,
    pub restart_observed: bool,
}

pub fn matches_search(row: &Row, search: &str) -> bool {
    let a = &row.activity;
    search.is_empty()
        || format!(
            "{} {} {} {} {}",
            a.app, row.app_name, a.domain, a.title, row.category
        )
        .to_lowercase()
        .contains(search)
        || a.youtube
            .as_ref()
            .is_some_and(|video| video.channel_name.to_lowercase().contains(search))
}
fn clipped_row(row: &Row, start: i64, end: i64) -> Row {
    if start == row.activity.start && end == row.activity.end {
        return row.clone();
    }
    let mut activity = (*row.activity).clone();
    activity.start = start;
    activity.end = end;
    Row {
        activity: Arc::new(activity),
        category: row.category.clone(),
        app_name: row.app_name.clone(),
    }
}
pub struct UsageTree {
    pub nodes: Vec<Node>,
}
fn hash(parent: u64, name: &str) -> u64 {
    name.bytes()
        .fold(parent.wrapping_add(0x9e3779b97f4a7c15), |h, b| {
            (h ^ b as u64).wrapping_mul(1099511628211)
        })
}
fn is_generic_youtube(title: &str) -> bool {
    fn counter(text: &str) -> bool {
        !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
    }
    title.eq_ignore_ascii_case("YouTube")
        || title
            .strip_prefix('(')
            .and_then(|text| text.split_once(") "))
            .is_some_and(|(count, name)| counter(count) && name.eq_ignore_ascii_case("YouTube"))
        || title
            .strip_suffix(')')
            .and_then(|text| text.rsplit_once(" ("))
            .is_some_and(|(name, count)| counter(count) && name.eq_ignore_ascii_case("YouTube"))
}

fn title_path<'a>(a: &'a Activity) -> Vec<Cow<'a, str>> {
    let title = a.title.as_ref();
    let app = a.app.as_ref();
    if title.is_empty() || title.eq_ignore_ascii_case(app) {
        return vec![];
    }
    let suffix = |text: &str| {
        text.eq_ignore_ascii_case(app)
            || [
                "Brave Browser",
                "Google Chrome",
                "Microsoft Edge",
                "Mozilla Firefox",
            ]
            .iter()
            .any(|name| text.eq_ignore_ascii_case(name))
    };
    let youtube = domain_matches(&a.domain, "youtube.com");
    if (youtube || a.domain.is_empty()) && is_browser(app) {
        let page = title
            .rsplit_once(" - ")
            .filter(|(_, browser)| suffix(browser))
            .map(|(page, _)| page);
        if page.is_some_and(is_generic_youtube) || (youtube && is_generic_youtube(title)) {
            return vec!["YouTube".into()];
        }
        if youtube
            && let Some(video) = page.and_then(|page| page.strip_suffix(" - YouTube"))
            && !video.is_empty()
        {
            return vec![video.into()];
        }
    }
    let mut parts: Vec<&str> = title.split(" - ").collect();
    for separator in [" | ", " : ", " > "] {
        if title.contains(separator) {
            parts = parts.into_iter().flat_map(|s| s.split(separator)).collect();
        }
    }
    if parts.len() > 1
        && parts.last().is_some_and(|p| {
            p.to_lowercase().contains(&app.to_lowercase())
                || [
                    "Visual Studio Code",
                    "Brave",
                    "Google Chrome",
                    "Mozilla Firefox",
                ]
                .contains(p)
        })
    {
        parts.pop();
    }
    parts.reverse();
    let mut parts: Vec<Cow<'a, str>> = parts.into_iter().map(Cow::Borrowed).collect();
    if parts.len() > 8 {
        let rest = parts.split_off(7).join(" / ");
        parts.push(rest.into());
    }
    parts
}

struct PathPart<'a> {
    label: Cow<'a, str>,
    channel: Option<&'a Arc<str>>,
}
impl<'a> From<Cow<'a, str>> for PathPart<'a> {
    fn from(label: Cow<'a, str>) -> Self {
        Self {
            label,
            channel: None,
        }
    }
}
fn activity_path<'a>(row: &'a Row, group: &str) -> Vec<PathPart<'a>> {
    let a = &row.activity;
    if a.state.as_ref() != "active" {
        return vec![Cow::Borrowed("Idle / locked").into()];
    }
    let mut path = Vec::with_capacity(5);
    if group == "Categories" {
        path.push(Cow::Borrowed(row.category.as_ref()).into());
    }
    if group == "Websites" {
        path.push(
            Cow::Borrowed(if a.domain.is_empty() {
                "Other apps"
            } else {
                a.domain.as_ref()
            })
            .into(),
        );
        path.push(Cow::Borrowed(row.app_name.as_ref()).into());
    } else {
        path.push(Cow::Borrowed(row.app_name.as_ref()).into());
        if !a.domain.is_empty() {
            path.push(Cow::Borrowed(a.domain.as_ref()).into());
        }
    }
    if let Some(video) = &a.youtube {
        path.push(PathPart {
            label: Cow::Borrowed(&video.channel_name),
            channel: Some(&video.channel_id),
        });
    }
    if group == "Details" {
        if !a.title.is_empty() && !a.title.eq_ignore_ascii_case(&a.app) {
            path.push(Cow::Borrowed(a.title.as_ref()).into());
        }
    } else {
        path.extend(title_path(a).into_iter().map(PathPart::from));
    }
    path
}

impl UsageTree {
    pub fn selection(
        &self,
        index: usize,
        group: &str,
        search: &str,
        category: Option<String>,
    ) -> DetailRequest {
        let mut path = Vec::new();
        let mut cursor = index;
        while let Some(parent) = self.nodes[cursor].parent {
            let node = &self.nodes[cursor];
            path.push(match &node.channel {
                Some(id) => UsageKey::Channel(id.clone()),
                None => UsageKey::Text(node.name.clone()),
            });
            cursor = parent;
        }
        path.reverse();
        let direct = self.nodes[index].direct;
        if direct {
            path.pop();
        }
        DetailRequest {
            label: self.nodes[index].name.to_string(),
            category: category.map(Into::into),
            scope: DetailScope::Usage {
                group: group.into(),
                path,
                direct,
                search: search.to_lowercase(),
            },
        }
    }
    pub fn build(snapshot: &Snapshot, group: &str, search: &str) -> Self {
        let mut tree = Self {
            nodes: vec![Node {
                key: 1,
                name: "All recorded activity".into(),
                depth: 0,
                seconds: 0.,
                parts: Parts::new(),
                children: vec![],
                detail: "".into(),
                parent: None,
                direct: false,
                channel: None,
                video: None,
            }],
        };
        let mut index: HashMap<(usize, bool), HashMap<Arc<str>, usize>> = HashMap::new();
        let mut direct: HashMap<usize, Parts> = HashMap::new();
        let search = search.to_lowercase();
        for row in snapshot.rows.iter() {
            let a = &row.activity;
            if !matches_search(row, &search) {
                continue;
            }
            let path = activity_path(row, group);
            let mut parent = 0;
            tree.nodes[0].seconds += a.seconds();
            *tree.nodes[0].parts.entry(row.category.clone()).or_default() += a.seconds();
            for part in path {
                let siblings = index.entry((parent, part.channel.is_some())).or_default();
                let identity = part.channel.map_or(part.label.as_ref(), |id| id.as_ref());
                let child = if let Some(i) = siblings.get(identity) {
                    *i
                } else {
                    let name: Arc<str> = part.label.as_ref().into();
                    let i = tree.nodes.len();
                    let node = Node {
                        key: hash(
                            tree.nodes[parent].key ^ if part.channel.is_some() { 1 } else { 0 },
                            identity,
                        ),
                        name: name.clone(),
                        depth: tree.nodes[parent].depth + 1,
                        seconds: 0.,
                        parts: Parts::new(),
                        children: vec![],
                        detail: a.title.clone(),
                        parent: Some(parent),
                        direct: false,
                        channel: part.channel.cloned(),
                        video: None,
                    };
                    tree.nodes.push(node);
                    tree.nodes[parent].children.push(i);
                    siblings.insert(part.channel.cloned().unwrap_or(name), i);
                    i
                };
                tree.nodes[child].seconds += a.seconds();
                *tree.nodes[child]
                    .parts
                    .entry(row.category.clone())
                    .or_default() += a.seconds();
                parent = child;
            }
            if let Some(video) = &a.youtube
                && tree.nodes[parent].channel.is_none()
            {
                let summary = tree.nodes[parent].video.get_or_insert(VideoSummary {
                    duration_seconds: video.duration_seconds,
                    loop_enabled: false,
                    restart_observed: false,
                });
                if summary.duration_seconds != video.duration_seconds {
                    summary.duration_seconds = None;
                }
                summary.loop_enabled |= video.loop_enabled;
                summary.restart_observed |= video.restart_observed;
            }
            *direct
                .entry(parent)
                .or_default()
                .entry(row.category.clone())
                .or_default() += a.seconds();
        }
        // A parent can have its own window time as well as named documents underneath.
        // Expose that contribution so expanded child totals reconcile with their parent.
        for (parent, parts) in direct {
            if !tree.nodes[parent].children.is_empty() {
                let id = tree.nodes.len();
                let node = Node {
                    key: hash(tree.nodes[parent].key, "!direct"),
                    name: "Direct window activity".into(),
                    depth: tree.nodes[parent].depth + 1,
                    seconds: parts.values().sum(),
                    parts,
                    children: vec![],
                    detail: "Recorded on the parent window without a more specific title.".into(),
                    parent: Some(parent),
                    direct: true,
                    channel: None,
                    video: None,
                };
                tree.nodes.push(node);
                tree.nodes[parent].children.push(id);
            }
        }
        for i in 0..tree.nodes.len() {
            let mut children = std::mem::take(&mut tree.nodes[i].children);
            children.sort_by(|a, b| {
                tree.nodes[*b]
                    .seconds
                    .total_cmp(&tree.nodes[*a].seconds)
                    .then(tree.nodes[*a].name.cmp(&tree.nodes[*b].name))
            });
            tree.nodes[i].children = children;
        }
        tree
    }
    pub fn visible(
        &self,
        level: usize,
        expanded: &HashSet<u64>,
        collapsed: &HashSet<u64>,
        minimum: f64,
    ) -> Vec<usize> {
        let mut out = Vec::new();
        fn visit(
            tree: &UsageTree,
            index: usize,
            level: usize,
            expanded: &HashSet<u64>,
            collapsed: &HashSet<u64>,
            minimum: f64,
            out: &mut Vec<usize>,
        ) {
            let node = &tree.nodes[index];
            if index != 0 && node.seconds < minimum {
                return;
            }
            out.push(index);
            if !collapsed.contains(&node.key)
                && (node.depth < level || expanded.contains(&node.key))
            {
                for child in &node.children {
                    visit(tree, *child, level, expanded, collapsed, minimum, out)
                }
            }
        }
        visit(self, 0, level, expanded, collapsed, minimum, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channel_rules_and_details_match_id_even_when_names_match() {
        let mut settings = Settings::default();
        settings.rules.push(crate::model::Rule {
            kind: "YouTube channel".into(),
            pattern: "UCabcdefghijklmnopqrstuv".into(),
            title_domain: String::new(),
            category: "Creative work".into(),
            keep_active: true,
            exclude: false,
        });
        let day = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let rows: Vec<_> = [
            ("UCabcdefghijklmnopqrstuv", 2500),
            ("UCzyxwvutsrqponmlkjihgfe", 5000),
        ]
        .into_iter()
        .map(|(id, end)| {
            let mut a = Activity::new(
                0,
                end,
                "brave",
                "Fictional demo - YouTube - Brave",
                "youtube.com",
                "",
                "active",
            );
            a.youtube = Some(Arc::new(crate::youtube::Video {
                channel_id: id.into(),
                channel_name: "Same name".into(),
                duration_seconds: Some(360),
                loop_enabled: true,
                restart_observed: true,
            }));
            Arc::new(a)
        })
        .collect();
        let snapshot = Snapshot::new(&rows, &settings, day, day, false, "All categories", "");
        assert_eq!(snapshot.rows[0].category.as_ref(), "Creative work");
        assert_eq!(snapshot.rows[1].category.as_ref(), "Browsing");
        let tree = UsageTree::build(&snapshot, "Apps", "same name");
        let channels: Vec<_> = tree
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.channel.is_some())
            .collect();
        assert_eq!(channels.len(), 2);
        for (index, channel) in channels {
            let selected = snapshot.select(&tree.selection(index, "Apps", "same name", None));
            assert_eq!(selected.rows.len(), 1);
            assert_eq!(selected.total(), channel.seconds);
            assert_eq!(
                selected.rows[0]
                    .activity
                    .youtube
                    .as_ref()
                    .map(|v| &v.channel_id),
                channel.channel.as_ref()
            );
        }
        assert!(
            tree.nodes
                .iter()
                .any(|n| n.video.as_ref().is_some_and(|v| v.restart_observed))
        );
    }
    #[test]
    fn youtube_notification_counts_fold_in_usage_with_raw_titles_in_details() {
        let day = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let rows: Vec<_> = [
            ("YouTube - Brave", "youtube.com"),
            ("(5) YouTube - Brave", "youtube.com"),
            ("YouTube (2) - Brave", "youtube.com"),
            ("A Film - Part (2) - YouTube - Brave", "youtube.com"),
            ("(1) YouTube - Brave", ""),
            ("(1) YouTube - Brave", "example.com"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (title, domain))| {
            let t = i as i64 * 2000;
            Arc::new(Activity::new(
                t,
                t + 2000,
                "brave",
                title,
                domain,
                "",
                "active",
            ))
        })
        .collect();
        let snapshot = Snapshot::new(
            &rows,
            &Settings::default(),
            day,
            day,
            false,
            "All categories",
            "",
        );
        for group in ["Apps", "Websites", "Categories"] {
            let tree = UsageTree::build(&snapshot, group, "");
            let (index, generic) = tree
                .nodes
                .iter()
                .enumerate()
                .find(|(_, node)| node.name.as_ref() == "YouTube" && node.seconds == 6.)
                .unwrap();
            let selected = snapshot.select(&tree.selection(index, group, "", None));
            assert_eq!(selected.total(), generic.seconds);
            assert_eq!(selected.rows.len(), 3);
            assert_eq!(
                selected.rows[1].activity.title.as_ref(),
                "(5) YouTube - Brave"
            );
            assert!(
                tree.nodes
                    .iter()
                    .any(|n| n.name.as_ref() == "A Film - Part (2)" && n.seconds == 2.)
            );
            assert_eq!(tree.nodes[0].seconds, 12.);
        }
    }
    #[test]
    fn every_chart_selection_reconciles_with_its_bucket_and_category() {
        use chrono::TimeZone;
        let day = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let t = Local
            .with_ymd_and_hms(2026, 11, 9, 23, 59, 30)
            .earliest()
            .unwrap()
            .timestamp_millis();
        let rows = vec![
            Arc::new(Activity::new(
                t,
                t + 90_000,
                "vlc",
                "Film A",
                "",
                "",
                "active",
            )),
            Arc::new(Activity::new(
                t + 90_000,
                t + 180_000,
                "brave",
                "Film B",
                "youtube.com",
                "",
                "active",
            )),
            Arc::new(Activity::new(
                t + 180_000,
                t + 240_000,
                "brave",
                "Chat",
                "chatgpt.com",
                "",
                "active",
            )),
        ];
        for to in [
            day.succ_opt().unwrap(),
            day.checked_add_months(chrono::Months::new(3)).unwrap(),
        ] {
            let snapshot = Snapshot::new(
                &rows,
                &Settings::default(),
                day,
                to,
                false,
                "All categories",
                "",
            );
            for (kind, _) in CHARTS {
                for bucket in snapshot.buckets(kind).iter() {
                    let request = DetailRequest {
                        label: bucket.label.clone(),
                        scope: bucket.scope.clone(),
                        category: None,
                    };
                    assert!(
                        (snapshot.select(&request).total() - bucket.seconds()).abs() < 0.001,
                        "{kind:?} {}",
                        bucket.label
                    );
                    for (category, seconds) in &bucket.parts {
                        let mut request = request.clone();
                        request.category = Some(category.clone());
                        let selected = snapshot.select(&request);
                        assert!((selected.total() - seconds).abs() < 0.001);
                        assert!(selected.rows.iter().all(|row| &row.category == category));
                        assert_eq!(
                            UsageTree::build(&selected, "Details", "").nodes[0].seconds,
                            selected.total()
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn usage_selection_preserves_node_scope_search_and_direct_window_time() {
        let day = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let rows = vec![
            Arc::new(Activity::new(1000, 5000, "Code", "Code", "", "", "active")),
            Arc::new(Activity::new(
                5000,
                8000,
                "Code",
                "file.rs - Project - Visual Studio Code",
                "",
                "",
                "active",
            )),
            Arc::new(Activity::new(
                8000,
                10000,
                "brave",
                "Film - YouTube - Brave",
                "youtube.com",
                "",
                "active",
            )),
        ];
        let snapshot = Snapshot::new(
            &rows,
            &Settings::default(),
            day,
            day,
            false,
            "All categories",
            "",
        );
        for group in ["Apps", "Categories", "Websites", "Details"] {
            for search in ["", "file.rs"] {
                let tree = UsageTree::build(&snapshot, group, search);
                for (index, node) in tree.nodes.iter().enumerate() {
                    let request = tree.selection(index, group, search, None);
                    assert_eq!(
                        snapshot.select(&request).total(),
                        node.seconds,
                        "{group} {}",
                        node.name
                    );
                    for (category, seconds) in &node.parts {
                        let request =
                            tree.selection(index, group, search, Some(category.to_string()));
                        assert_eq!(snapshot.select(&request).total(), *seconds);
                    }
                }
            }
        }
    }
    fn sample() -> Snapshot {
        let d = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let t = chrono::Utc::now().timestamp_millis();
        let mut data = vec![];
        for (app, domain, title, seconds) in [
            ("brave", "youtube.com", "Film - YouTube - Brave", 120.),
            ("Code", "", "file.rs - Project - Visual Studio Code", 60.),
            ("Code", "", "lib.rs - Project - Visual Studio Code", 30.),
        ] {
            data.push(Arc::new(Activity::new(
                t,
                t + (seconds * 1000.) as i64,
                app,
                title,
                domain,
                "",
                "active",
            )))
        }
        Snapshot::new(
            &data,
            &Settings::default(),
            d,
            d,
            false,
            "All categories",
            "",
        )
    }
    #[test]
    fn categories_and_apps_reconcile() {
        let s = sample();
        assert_eq!(s.total(), 210.);
        for kind in [
            ChartKind::Categories,
            ChartKind::Apps,
            ChartKind::Hours,
            ChartKind::OverTime,
        ] {
            assert_eq!(
                s.buckets(kind).iter().map(Bucket::seconds).sum::<f64>(),
                210.
            )
        }
        assert_eq!(
            s.buckets(ChartKind::Websites)
                .iter()
                .map(Bucket::seconds)
                .sum::<f64>(),
            120.
        )
    }
    #[test]
    fn hierarchy_is_ranked_and_conserves_time() {
        let tree = UsageTree::build(&sample(), "Apps", "");
        assert_eq!(tree.nodes[0].seconds, 210.);
        assert_eq!(
            tree.nodes[tree.nodes[0].children[0]].name.as_ref(),
            "Brave Browser"
        );
        assert!(
            tree.nodes
                .iter()
                .any(|n| n.name.as_ref() == "Project" && n.seconds == 90.)
        );
        for node in &tree.nodes {
            if !node.children.is_empty() {
                assert!(
                    (node
                        .children
                        .iter()
                        .map(|i| tree.nodes[*i].seconds)
                        .sum::<f64>()
                        - node.seconds)
                        .abs()
                        < 0.001
                )
            }
        }
    }
    #[test]
    fn search_filters_without_rewriting_source() {
        let s = sample();
        let tree = UsageTree::build(&s, "Categories", "file.rs");
        assert_eq!(tree.nodes[0].seconds, 60.);
        assert_eq!(s.total(), 210.)
    }
    #[test]
    fn expansion_and_minimum_do_not_change_totals() {
        let tree = UsageTree::build(&sample(), "Apps", "");
        let short = tree.visible(1, &HashSet::new(), &HashSet::new(), 100.);
        assert_eq!(short.len(), 2);
        assert_eq!(tree.nodes[0].seconds, 210.);
        assert!(tree.visible(16, &HashSet::new(), &HashSet::new(), 0.).len() > short.len())
    }
    #[test]
    fn direct_window_time_reconciles_with_nested_titles() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let rows = vec![
            Arc::new(Activity::new(1000, 5000, "Code", "Code", "", "", "active")),
            Arc::new(Activity::new(
                5000,
                8000,
                "Code",
                "file - Project - Visual Studio Code",
                "",
                "",
                "active",
            )),
        ];
        let s = Snapshot::new(
            &rows,
            &Settings::default(),
            d,
            d,
            false,
            "All categories",
            "",
        );
        let tree = UsageTree::build(&s, "Apps", "");
        let app = &tree.nodes[tree.nodes[0].children[0]];
        assert_eq!(app.seconds, 7.);
        assert_eq!(
            app.children
                .iter()
                .map(|i| tree.nodes[*i].seconds)
                .sum::<f64>(),
            7.
        );
        assert!(
            tree.nodes
                .iter()
                .any(|n| n.name.as_ref() == "Direct window activity" && n.seconds == 4.)
        );
    }
    #[test]
    fn zagreb_dst_days_preserve_seconds_and_distinguish_skipped_and_repeated_hours() {
        let zone = jiff::tz::TimeZone::get("Europe/Zagreb").unwrap();
        let localize = |utc: DateTime<Utc>| {
            let instant = jiff::Timestamp::from_millisecond(utc.timestamp_millis()).unwrap();
            let offset = FixedOffset::east_opt(zone.to_offset(instant).seconds()).unwrap();
            utc.with_timezone(&offset)
        };
        for (start, end, hours, hour_two) in [
            ("2026-03-28T23:00:00Z", "2026-03-29T22:00:00Z", 23, 0),
            ("2026-10-24T22:00:00Z", "2026-10-25T23:00:00Z", 25, 2),
        ] {
            let start = DateTime::parse_from_rfc3339(start).unwrap().to_utc();
            let end = DateTime::parse_from_rfc3339(end).unwrap().to_utc();
            let day = localize(start).date_naive();
            let prev = day.pred_opt().unwrap();
            let next = day.succ_opt().unwrap();
            let activity = Arc::new(Activity::new(
                start.timestamp_millis() - 30_000,
                end.timestamp_millis() + 30_000,
                "Editor",
                "",
                "",
                "",
                "active",
            ));
            let snapshot = Snapshot::new(
                &[activity],
                &Settings::default(),
                prev,
                next,
                false,
                "All categories",
                "",
            );
            let days = snapshot.compute_buckets(ChartKind::OverTime, localize);
            assert_eq!(
                days.iter().map(Bucket::seconds).collect::<Vec<_>>(),
                [30.0, f64::from(hours * 3600), 30.0]
            );
            assert_eq!(days[1].scope, DetailScope::Day(day));
            let hours = snapshot.compute_buckets(ChartKind::Hours, localize);
            assert_eq!(
                hours.iter().map(Bucket::seconds).sum::<f64>(),
                snapshot.total()
            );
            assert_eq!(hours[2].scope, DetailScope::Hour(2));
            assert_eq!(hours[2].seconds(), f64::from(hour_two * 3600));
        }
    }

    #[test]
    fn chart_aggregates_are_cached_and_shared() {
        let s = sample();
        assert!(Arc::ptr_eq(
            &s.buckets(ChartKind::Hours),
            &s.buckets(ChartKind::Hours)
        ));
        assert!(Arc::ptr_eq(&s.totals(), &s.totals()));
        let clone = s.clone();
        assert!(Arc::ptr_eq(&s.rows, &clone.rows));
    }
}
