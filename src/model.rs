use anyhow::{Context, Result};
use chrono::{Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, LazyLock},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    pub id: String,
    pub start: i64,
    pub end: i64,
    pub app: Arc<str>,
    pub title: Arc<str>,
    pub domain: Arc<str>,
    pub path: Arc<str>,
    pub state: Arc<str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youtube: Option<Arc<crate::youtube::Video>>,
}
impl Activity {
    pub fn seconds(&self) -> f64 {
        (self.end - self.start) as f64 / 1000.0
    }
    pub fn new(
        start: i64,
        end: i64,
        app: &str,
        title: &str,
        domain: &str,
        path: &str,
        state: &str,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            start,
            end,
            app: app.into(),
            title: title.into(),
            domain: domain.into(),
            path: path.into(),
            state: state.into(),
            youtube: None,
        }
    }
    pub fn same_identity(&self, other: &Self) -> bool {
        self.app == other.app
            && self.title == other.title
            && self.domain == other.domain
            && self.path == other.path
            && self.state == other.state
            && self.youtube == other.youtube
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Rule {
    pub kind: String,
    #[serde(rename = "Match")]
    pub pattern: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title_domain: String,
    pub category: String,
    #[serde(default)]
    pub keep_active: bool,
    #[serde(default)]
    pub exclude: bool,
}
impl Rule {
    pub fn matches(&self, a: &Activity) -> bool {
        match self.kind.as_str() {
            "App" => a.app.eq_ignore_ascii_case(&self.pattern),
            "Domain" => domain_matches(&a.domain, &self.pattern),
            "YouTube channel" => a
                .youtube
                .as_ref()
                .is_some_and(|video| video.channel_id.as_ref() == self.pattern),
            "Title contains" => {
                (self.title_domain.is_empty() || domain_matches(&a.domain, &self.title_domain))
                    && a.title
                        .to_lowercase()
                        .contains(&self.pattern.to_lowercase())
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub idle_minutes: u32,
    pub store_titles: bool,
    pub read_domains: bool,
    pub background_playback: bool,
    pub youtube_metadata: bool,
    pub light_mode: bool,
    pub friendly_apps: bool,
    pub app_names: std::collections::BTreeMap<String, String>,
    #[serde(rename = "SkipAdultSites", alias = "SkipKnownWebsites")]
    pub skip_known_websites: bool,
    pub website_exclusions: std::collections::BTreeSet<String>,
    pub skip_sensitive_apps: bool,
    pub archive_folders: Vec<String>,
    pub rules: Vec<Rule>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            idle_minutes: 5,
            store_titles: true,
            read_domains: true,
            background_playback: false,
            youtube_metadata: false,
            light_mode: false,
            friendly_apps: true,
            app_names: Default::default(),
            skip_known_websites: true,
            website_exclusions: Default::default(),
            skip_sensitive_apps: true,
            archive_folders: vec![],
            rules: vec![],
        }
    }
}
pub struct Classification<'a> {
    pub category: &'a str,
    pub keep_active: bool,
    pub exclude: bool,
}
impl Settings {
    pub fn root() -> PathBuf {
        if let Some(path) = std::env::var_os("DAYMARK_DATA_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return path;
        }
        #[cfg(windows)]
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        #[cfg(target_os = "macos")]
        let base = std::env::home_dir().map(|home| home.join("Library/Application Support"));
        #[cfg(not(any(windows, target_os = "macos")))]
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")));
        base.unwrap_or_else(std::env::temp_dir).join("Daymark")
    }
    pub fn load() -> Result<Self> {
        Self::load_from(&Self::root())
    }
    pub fn load_from(root: &std::path::Path) -> Result<Self> {
        let p = root.join("settings.json");
        if !p.exists() {
            return Ok(Self::default());
        }
        serde_json::from_slice(&std::fs::read(&p)?)
            .context("Cannot read Daymark settings; existing settings were preserved")
    }
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::root())
    }
    pub fn save_to(&self, root: &std::path::Path) -> Result<()> {
        std::fs::create_dir_all(root)?;
        let new = root.join(format!("settings-{}.new", uuid::Uuid::new_v4()));
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(new, root.join("settings.json"))?;
        Ok(())
    }
    pub fn classify<'a>(&'a self, a: &Activity) -> Classification<'a> {
        if a.state.as_ref() != "active" {
            return Classification {
                category: "Idle",
                keep_active: false,
                exclude: false,
            };
        }
        if self.is_excluded(a) {
            return Classification {
                category: "Excluded",
                keep_active: false,
                exclude: true,
            };
        }
        let custom = self.rules.iter().find(|r| r.matches(a));
        let site = domain_lookup(&a.domain, &BUILTIN.domains).map(|i| &DEFAULTS[*i]);
        let terminal = [
            "WindowsTerminal",
            "powershell",
            "pwsh",
            "cmd",
            "mintty",
            "wezterm",
        ]
        .iter()
        .any(|v| a.app.eq_ignore_ascii_case(v));
        let title = if terminal {
            DEFAULTS
                .iter()
                .find(|r| r.kind == "Title contains" && r.matches(a))
        } else {
            None
        };
        let app = || {
            BUILTIN
                .apps
                .get(&a.app.to_ascii_lowercase())
                .map(|i| &DEFAULTS[*i])
        };
        if let Some(r) = custom.or(site).or(title).or_else(app) {
            return Classification {
                category: &r.category,
                keep_active: r.keep_active,
                exclude: r.exclude,
            };
        }
        let path = a.path.to_ascii_lowercase();
        Classification {
            category: if path.contains("\\steamapps\\common\\")
                || path.contains("\\roblox\\versions\\")
            {
                "Games"
            } else {
                "Uncategorized"
            },
            keep_active: false,
            exclude: false,
        }
    }
    pub fn is_excluded(&self, a: &Activity) -> bool {
        a.state.as_ref() == "active"
            && (self.excludes_website(&a.domain)
                || (self.skip_sensitive_apps
                    && PRIVATE_APPS.contains(a.app.to_ascii_lowercase().as_str()))
                || self.rules.iter().any(|r| r.exclude && r.matches(a)))
    }

    pub fn excludes_website(&self, domain: &str) -> bool {
        self.website_exclusions
            .iter()
            .any(|pattern| domain_matches(domain, pattern))
            || (self.skip_known_websites && domain_lookup(domain, &PRIVATE_DOMAINS).is_some())
    }

    pub fn set_website_exclusion(&mut self, input: &str, exclude: bool) -> Result<String> {
        let input = input.trim();
        let domain = crate::native::parse_domain(input)
            .trim_end_matches('.')
            .to_ascii_lowercase();
        anyhow::ensure!(
            domain.contains('.')
                && domain.len() <= 253
                && domain.split('.').all(|label| !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')),
            "Enter a valid website domain"
        );
        if exclude {
            self.website_exclusions.insert(domain.clone());
        } else {
            self.website_exclusions.remove(&domain);
        }
        Ok(domain)
    }

    pub fn display_app<'a>(&'a self, source: &'a str) -> std::borrow::Cow<'a, str> {
        use std::borrow::Cow;
        if !self.friendly_apps || source.is_empty() {
            return Cow::Borrowed(source);
        }
        let key = app_key(source);
        if let Some(name) = self.app_names.get(&key) {
            return Cow::Borrowed(name);
        }
        if let Some(name) = APP_NAMES.get(key.as_str()) {
            return Cow::Borrowed(name);
        }
        if ["python", "pythonw"].iter().any(|prefix| {
            key.strip_prefix(prefix).is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            })
        }) {
            return Cow::Borrowed("Python");
        }
        if key.starts_with("_unins") || key.starts_with("unins00") {
            return Cow::Borrowed("Uninstaller");
        }
        if key.len() >= 32 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Cow::Borrowed("Unidentified app");
        }
        let mut chars = source.chars();
        let Some(first) = chars.next() else {
            return Cow::Borrowed(source);
        };
        if first.is_lowercase() {
            Cow::Owned(first.to_uppercase().collect::<String>() + chars.as_str())
        } else {
            Cow::Borrowed(source)
        }
    }

    pub fn set_app_name(&mut self, source: &str, name: &str) -> Result<()> {
        let key = app_key(source);
        let name = name.trim();
        anyhow::ensure!(
            !key.is_empty() && key.len() <= 260 && !key.chars().any(char::is_control),
            "Enter an executable name"
        );
        anyhow::ensure!(
            name.len() <= 160 && !name.chars().any(char::is_control),
            "Enter a display name up to 160 bytes"
        );
        if name.is_empty() {
            self.app_names.remove(&key);
        } else {
            self.app_names.insert(key, name.into());
        }
        Ok(())
    }
}

pub fn date_range(from: NaiveDate, to: NaiveDate) -> Result<(i64, i64)> {
    if from > to {
        anyhow::bail!("Choose an end date on or after the start date")
    };
    let first = Local
        .from_local_datetime(&from.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .context("Invalid start date")?
        .timestamp_millis();
    let end = Local
        .from_local_datetime(
            &to.succ_opt()
                .context("End date out of range")?
                .and_hms_opt(0, 0, 0)
                .unwrap(),
        )
        .earliest()
        .context("Invalid end date")?
        .timestamp_millis();
    Ok((first, end))
}
pub fn domain_matches(domain: &str, pattern: &str) -> bool {
    if domain.is_empty() || pattern.is_empty() {
        return false;
    }
    domain.eq_ignore_ascii_case(pattern)
        || (domain.len() > pattern.len() + 1
            && domain.as_bytes()[domain.len() - pattern.len() - 1] == b'.'
            && domain
                .get(domain.len() - pattern.len()..)
                .is_some_and(|s| s.eq_ignore_ascii_case(pattern)))
}
pub fn is_browser(app: &str) -> bool {
    BROWSERS
        .split('|')
        .any(|browser| app.eq_ignore_ascii_case(browser))
}

const BROWSERS: &str = "brave|chrome|msedge|firefox|zen|opera|min|chromium|vivaldi|waterfox|librewolf|floorp|cromite|ungoogled-chromium|opera_gx|arc";

pub fn app_key(app: &str) -> String {
    let key = app.trim().to_ascii_lowercase();
    key.strip_suffix(".exe").unwrap_or(&key).to_owned()
}

type Index = std::collections::HashMap<String, usize>;
struct RuleIndex {
    apps: Index,
    domains: Index,
}
static BUILTIN: LazyLock<RuleIndex> = LazyLock::new(|| {
    let mut index = RuleIndex {
        apps: Index::new(),
        domains: Index::new(),
    };
    for (i, rule) in DEFAULTS.iter().enumerate() {
        let target = match rule.kind.as_str() {
            "App" => &mut index.apps,
            "Domain" => &mut index.domains,
            _ => continue,
        };
        target.entry(rule.pattern.to_ascii_lowercase()).or_insert(i);
    }
    index
});

fn domain_lookup<'a, T>(
    domain: &str,
    domain_map: &'a std::collections::HashMap<String, T>,
) -> Option<&'a T> {
    if domain.is_empty() {
        return None;
    }
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    let mut suffix = domain.as_str();
    loop {
        if let Some(found) = domain_map.get(suffix) {
            return Some(found);
        }
        suffix = suffix.split_once('.')?.1;
    }
}

pub fn built_in_app_names() -> &'static TextMap {
    &APP_NAMES
}

type TextMap = std::collections::HashMap<&'static str, &'static str>;
static APP_NAMES: LazyLock<TextMap> = LazyLock::new(|| {
    include_str!("../data/app-names.tsv")
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect()
});
static PRIVATE_DOMAINS: LazyLock<std::collections::HashMap<String, ()>> = LazyLock::new(|| {
    include_str!("../data/privacy-domains.txt")
        .lines()
        .map(|name| (name.into(), ()))
        .collect()
});
static PRIVATE_APPS: LazyLock<std::collections::HashSet<&'static str>> =
    LazyLock::new(|| include_str!("../data/privacy-apps.txt").lines().collect());

pub static DEFAULTS: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let mut r = Vec::new();
    for (kind, cat, list, keep) in [
        (
            "Domain",
            "AI agents",
            "chatgpt.com|chat.openai.com|claude.ai|gemini.google.com|aistudio.google.com|perplexity.ai|grok.com|devin.ai|copilot.microsoft.com|chat.deepseek.com|openrouter.ai|nousresearch.com",
            false,
        ),
        ("Domain", "Browsing", "youtube.com", true),
        (
            "Domain",
            "Social",
            "x.com|twitter.com|linkedin.com|facebook.com|instagram.com|reddit.com|threads.net|bsky.app",
            false,
        ),
        (
            "Domain",
            "Productivity",
            "docs.google.com|drive.google.com|calendar.google.com|tasks.google.com|notion.so",
            false,
        ),
        (
            "Domain",
            "Entertainment",
            "netflix.com|twitch.tv|spotify.com|disneyplus.com|primevideo.com",
            true,
        ),
        (
            "Domain",
            "Communication",
            "discord.com|web.whatsapp.com|web.telegram.org|mail.google.com|outlook.live.com|outlook.office.com",
            false,
        ),
        (
            "Domain",
            "Development",
            "github.com|gitlab.com|stackoverflow.com|learn.microsoft.com|developer.mozilla.org|npmjs.com|vercel.com|app.netlify.com|pythonanywhere.com|qt.io|atlassian.net|sourceforge.net|platform.openai.com",
            false,
        ),
        (
            "Domain",
            "Reading & research",
            "wikipedia.org|scholar.google.com|arxiv.org|researchgate.net|inaturalist.org|ucoin.net|goodreads.com",
            false,
        ),
        (
            "App",
            "AI agents",
            "T3 Code (Beta)|T3 Code|Hermes|ChatGPT|Codex|Devin|GPT4All|Claude|Copilot",
            false,
        ),
        (
            "App",
            "Development",
            "Code|Cursor|devenv|WindowsTerminal|wezterm|powershell|pwsh|cmd|mintty|Postman|GitHubDesktop|HeidiSQL|RStudio",
            false,
        ),
        (
            "App",
            "Entertainment",
            "vlc|mpc-hc|mpc-hc64|mpc-be|mpc-be64|Kodi",
            true,
        ),
        (
            "App",
            "Entertainment",
            "Spotify|YouTube Music|OpenAudible|Libation",
            false,
        ),
        (
            "App",
            "Games",
            "RobloxPlayerBeta|retroarch|Project64|SpaceEngine|eurotrucks2|NieRAutomata|dontstarve_steam|Ballance|PEAK|REPO|Asterix|steam|steamwebhelper|r2modman|CurseForge|smb|smb2|smb3|smw|sm64|sm64.us|melee|2ship|BanjoRecompiled|crispy-doom|Spaghettify|Paperboat|wl4|micropolis|CrashBandicoot|SCUS_94154_Recompiled|PCGames",
            false,
        ),
        (
            "App",
            "Communication",
            "Discord|Telegram|WhatsApp|WhatsApp.Root|Signal|ms-teams|Teams|Zoom",
            false,
        ),
        (
            "App",
            "Creative work",
            "blender|Photoshop|Lightroom|Illustrator|AfterFX|Adobe Premiere Pro|Audition|Resolve|obs64|Studio One|ProTools|MuseScore4|Cubase|music-tools",
            false,
        ),
        (
            "App",
            "Reading & research",
            "Obsidian|Acrobat|AcroRd32|SumatraPDF|PdfCraft",
            false,
        ),
        ("App", "Browsing", BROWSERS, false),
        (
            "App",
            "Utilities",
            "explorer|FPilot|Everything|DiskAtlas|Daymark|SystemSettings|Taskmgr|WinRAR|notepad|Photos|HandBrake|File Convert|Lightshot|PowerToys.PowerLauncher|procrastitracker",
            false,
        ),
        ("Domain", "Utilities", "wordcounter.net", false),
        ("App", "Development", "sm64-inspector|sm64-review", false),
        ("Title contains", "AI agents", "Hermes", false),
    ] {
        for pattern in list.split('|') {
            r.push(Rule {
                kind: kind.into(),
                pattern: pattern.into(),
                title_domain: String::new(),
                category: cat.into(),
                keep_active: keep,
                exclude: false,
            })
        }
    }
    for line in include_str!("../data/category-rules.tsv").lines() {
        let mut fields = line.splitn(3, '\t');
        if let (Some(kind), Some(category), Some(pattern)) =
            (fields.next(), fields.next(), fields.next())
        {
            r.push(Rule {
                kind: kind.into(),
                pattern: pattern.into(),
                category: category.into(),
                title_domain: String::new(),
                keep_active: false,
                exclude: false,
            });
        }
    }
    r
});
pub const CATEGORIES: [&str; 12] = [
    "AI agents",
    "Development",
    "Entertainment",
    "Games",
    "Communication",
    "Social",
    "Productivity",
    "Reading & research",
    "Creative work",
    "Browsing",
    "Utilities",
    "Uncategorized",
];
pub fn category_rgb(category: &str, light: bool) -> [u8; 3] {
    match (category, light) {
        ("AI agents", false) => [167, 139, 250],
        ("AI agents", true) => [109, 40, 217],
        ("Development", false) => [52, 211, 153],
        ("Development", true) => [4, 120, 87],
        ("Entertainment", false) => [244, 114, 182],
        ("Entertainment", true) => [190, 24, 93],
        ("Games", false) => [251, 146, 60],
        ("Games", true) => [194, 65, 12],
        ("Communication", false) => [34, 211, 238],
        ("Communication", true) => [14, 116, 144],
        ("Social", false) => [129, 140, 248],
        ("Social", true) => [67, 56, 202],
        ("Productivity", false) => [94, 234, 212],
        ("Productivity", true) => [15, 118, 110],
        ("Reading & research", false) => [163, 230, 53],
        ("Reading & research", true) => [77, 124, 15],
        ("Creative work", false) => [248, 113, 113],
        ("Creative work", true) => [185, 28, 28],
        ("Browsing", false) => [250, 204, 21],
        ("Browsing", true) => [161, 98, 7],
        ("Utilities", false) => [96, 165, 250],
        ("Utilities", true) => [29, 78, 216],
        ("Uncategorized", false) => [196, 164, 132],
        ("Uncategorized", true) => [129, 91, 55],
        ("Idle" | "Excluded", false) => [140, 135, 157],
        ("Idle" | "Excluded", true) => [119, 112, 128],
        _ => {
            let hash = category
                .bytes()
                .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
            let h = (hash % 360) as f64 / 60.;
            let v = if light { 0.66 } else { 0.95 };
            let c = v * 0.68;
            let x = c * (1. - (h % 2. - 1.).abs());
            let m = v - c;
            let (r, g, b) = match h as u32 {
                0 => (c, x, 0.),
                1 => (x, c, 0.),
                2 => (0., c, x),
                3 => (0., x, c),
                4 => (x, 0., c),
                _ => (c, 0., x),
            };
            [
                ((r + m) * 255.).round() as u8,
                ((g + m) * 255.).round() as u8,
                ((b + m) * 255.).round() as u8,
            ]
        }
    }
}
pub fn duration(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}
pub fn active_boundary(start: i64, end: i64, idle: f64, threshold: f64, keep: bool) -> i64 {
    if end <= start {
        return start;
    }
    if keep {
        return end;
    }
    let inactive = ((idle - threshold) * 1000.)
        .round()
        .clamp(0., (end - start) as f64) as i64;
    end - inactive
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn youtube_is_browsing_without_losing_watching_activity() {
        let settings = Settings::default();
        for domain in ["youtube.com", "www.youtube.com", "m.youtube.com"] {
            let activity = Activity::new(0, 2000, "brave", "A video", domain, "", "active");
            let category = settings.classify(&activity);
            assert_eq!(category.category, "Browsing");
            assert!(category.keep_active);
        }
        let unrelated = Activity::new(0, 2000, "brave", "", "notyoutube.com", "", "active");
        assert!(!settings.classify(&unrelated).keep_active);
    }
    #[test]
    fn website_categories_keep_app_identity_and_use_scoped_overrides() {
        let mut settings: Settings = serde_json::from_str(
            r#"{"Rules":[{"Kind":"Title contains","Match":"Fictional music series","TitleDomain":"youtube.com","Category":"Entertainment","KeepActive":true}]}"#,
        )
        .unwrap();
        for (domain, expected) in [
            ("www.youtube.com", "Entertainment"),
            ("", "Browsing"),
            ("notyoutube.com", "Browsing"),
            ("linkedin.com", "Social"),
            ("docs.google.com", "Productivity"),
            ("github.com", "Development"),
        ] {
            let row = Activity::new(
                0,
                2000,
                "brave",
                "Fictional music series",
                domain,
                "",
                "active",
            );
            assert_eq!(settings.classify(&row).category, expected);
            assert_eq!(row.app.as_ref(), "brave");
        }
        let video = Activity::new(
            0,
            2000,
            "brave",
            "A different video",
            "youtube.com",
            "",
            "active",
        );
        assert_eq!(settings.classify(&video).category, "Browsing");
        assert!(settings.classify(&video).keep_active);

        let mut exclude = settings.rules[0].clone();
        exclude.exclude = true;
        settings.rules.push(exclude);
        let mut matching = video;
        matching.title = "Fictional music series".into();
        assert!(settings.classify(&matching).exclude);
        let legacy: Rule = serde_json::from_str(
            r#"{"Kind":"Title contains","Match":"Fictional music series","Category":"Creative work"}"#,
        )
        .unwrap();
        assert!(legacy.title_domain.is_empty());
        assert!(legacy.matches(&matching));
    }
    #[test]
    fn games_cover_emulators_steam_and_the_local_port_catalog() {
        let settings = Settings::default();
        for app in [
            "Project64",
            "steam",
            "steamwebhelper",
            "smb",
            "smw",
            "sm64.us",
            "BanjoRecompiled",
            "crispy-doom",
            "Spaghettify",
            "Paperboat",
            "wl4",
            "micropolis",
            "CrashBandicoot",
            "SCUS_94154_Recompiled",
            "PCGames",
        ] {
            assert_eq!(
                settings
                    .classify(&Activity::new(0, 2000, app, "", "", "", "active"))
                    .category,
                "Games",
                "{app}"
            );
        }
        let steam_game = Activity::new(
            0,
            2000,
            "NewGame",
            "",
            "",
            r"D:\SteamLibrary\steamapps\common\NewGame\NewGame.exe",
            "active",
        );
        assert_eq!(settings.classify(&steam_game).category, "Games");
    }
    #[test]
    fn media_never_idles() {
        let s = Settings::default();
        for app in ["vlc", "mpc-hc", "mpc-hc64", "mpc-be64"] {
            let a = Activity::new(0, 2000, app, "", "", "", "active");
            assert_eq!(
                active_boundary(0, 2000, 10800., 300., s.classify(&a).keep_active),
                2000
            )
        }
    }
    #[test]
    fn domain_boundaries() {
        assert!(domain_matches("chat.devin.ai", "devin.ai"));
        assert!(!domain_matches("evilchatgpt.com", "chatgpt.com"));
        assert!(!domain_matches("", ""))
    }
    #[test]
    fn utc_boundaries() {
        for end in 1980..2021 {
            assert_eq!(active_boundary(0, end, 3., 300., false), end)
        }
        assert_eq!(active_boundary(1000, 3000, 301., 300., false), 2000)
    }
    #[test]
    fn readable_names_preserve_raw_keys_and_allow_overrides() {
        let mut settings = Settings::default();
        for (raw, friendly) in [
            ("vlc", "VLC media player"),
            ("Brave.exe", "Brave Browser"),
            ("explorer", "Windows Explorer"),
            ("SteamWebHelper", "Steam"),
            ("Microsoft.Photos", "Windows Photos"),
            ("pythonw3.12", "Python"),
            ("WhatsApp.Root", "WhatsApp Desktop"),
            ("éclair", "Éclair"),
        ] {
            assert_eq!(settings.display_app(raw), friendly);
        }
        settings.set_app_name("VLC.EXE", "Player").unwrap();
        assert_eq!(settings.display_app("vlc"), "Player");
        settings.set_app_name("vlc", "").unwrap();
        assert_eq!(settings.display_app("vlc"), "VLC media player");
        settings.friendly_apps = false;
        assert_eq!(settings.display_app("vlc"), "vlc");
    }

    #[test]
    fn default_catalog_is_indexed_and_privacy_exclusions_take_precedence() {
        let mut settings = Settings::default();
        let keys: std::collections::HashSet<_> = DEFAULTS
            .iter()
            .map(|r| (&r.kind, r.pattern.to_ascii_lowercase()))
            .collect();
        assert!(
            (950..=1100).contains(&keys.len()),
            "unexpected catalog size: {}",
            keys.len()
        );
        assert!(DEFAULTS.iter().all(|rule| rule.kind != "Domain"
            || domain_lookup(&rule.pattern, &PRIVATE_DOMAINS).is_none()));
        let host = include_str!("../data/privacy-domains.txt")
            .lines()
            .next()
            .unwrap();
        let sample = Activity::new(
            0,
            1000,
            "brave",
            "",
            &format!("nested.{host}"),
            "",
            "active",
        );
        settings.rules.push(Rule {
            kind: "App".into(),
            pattern: "brave".into(),
            category: "Browsing".into(),
            title_domain: String::new(),
            keep_active: false,
            exclude: false,
        });
        assert!(settings.classify(&sample).exclude);
        settings.skip_known_websites = false;
        assert_eq!(settings.classify(&sample).category, "Browsing");
        let manager = Activity::new(0, 1000, "KeePassXC", "", "", "", "active");
        assert!(settings.classify(&manager).exclude);
        settings.skip_sensitive_apps = false;
        assert!(!settings.classify(&manager).exclude);
    }

    #[test]
    fn website_exclusions_accept_legacy_preferences_and_subdomains() {
        let mut settings: Settings = serde_json::from_str(r#"{"SkipAdultSites":false}"#).unwrap();
        assert!(!settings.skip_known_websites);
        assert_eq!(
            settings
                .set_website_exclusion("https://www.example.com/fictional", true)
                .unwrap(),
            "example.com"
        );
        assert!(settings.excludes_website("sub.example.com"));
        assert!(!settings.excludes_website("notexample.com"));
        settings
            .set_website_exclusion("example.com", false)
            .unwrap();
        assert!(!settings.excludes_website("sub.example.com"));
    }

    #[test]
    fn compatible_settings() {
        let s:Settings=serde_json::from_str(r#"{"IdleMinutes":5,"StoreTitles":true,"ReadDomains":true,"LightMode":false,"ArchiveFolders":[],"Rules":[{"Kind":"App","Match":"private","Category":"Private","KeepActive":false,"Exclude":true}]}"#).unwrap();
        assert!(s.rules[0].exclude);
        assert_eq!(s.rules[0].pattern, "private")
    }
    #[test]
    fn distinctive_palette() {
        for light in [false, true] {
            let colors: std::collections::HashSet<_> =
                CATEGORIES.iter().map(|c| category_rgb(c, light)).collect();
            assert_eq!(colors.len(), CATEGORIES.len());
            assert_ne!(
                category_rgb("Browsing", light),
                category_rgb("Utilities", light)
            );
            assert_eq!(
                category_rgb("My category", light),
                category_rgb("My category", light)
            );
        }
    }
}
