//! Console entry point. Commands return one JSON value to stdout and errors to stderr.
#![allow(dead_code)] // Backend modules are also used by the reporting window and collector.
#[path = "../analysis.rs"]
mod analysis;
#[cfg(windows)]
#[path = "../background.rs"]
mod background;
#[path = "../collector.rs"]
mod collector;
#[path = "../database.rs"]
mod database;
#[path = "../model.rs"]
mod model;
#[path = "../native.rs"]
mod native;
#[path = "../store.rs"]
mod store;
#[path = "../youtube.rs"]
mod youtube;

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use model::Settings;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const HELP: &str = "Daymark CLI\nUsage: daymark-cli [--root DIRECTORY] COMMAND [OPTIONS]\nCommands: months | schema --month YYYY-MM | rows --month YYYY-MM [--search TEXT] [--offset N] [--limit N]\nusage --from DATE --to DATE [--group Apps|Websites|Categories] [--search TEXT] [--idle] [--archives]\nreport --from YYYY-MM-DD --to YYYY-MM-DD [--category NAME] [--chart categories|hours|days|apps|websites] [--idle] [--archives]\nexport --from DATE --to DATE --dest DIRECTORY\nremove --from DATE --to DATE --archive DIRECTORY [--confirm]\nsettings | configure --setting NAME --value VALUE | rename --app NAME --name NAME\nrules | rule-add --kind KIND --match TEXT --category NAME [--keep-active] [--exclude] | rule-remove --index N\nsql --statement SQL | sql --file PATH\nwebsite-exclude --domain HOST | website-restore --domain HOST\narchive-add --archive DIRECTORY | archive-remove --archive DIRECTORY | status | pause [--minutes N] | resume\nDates are inclusive local calendar days. Commands must be run locally.";
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() || args == ["--help"] || args == ["help"] {
        println!("{HELP}");
        return;
    }
    match run(args).and_then(|value| Ok(serde_json::to_string(&value)?)) {
        Ok(value) => println!("{value}"),
        Err(error) => {
            if let Some(report) = error.downcast_ref::<store::RemovalReport>() {
                eprintln!("{}", json!({"removal":report,"error":format!("{error:#}")}));
            } else {
                eprintln!("Daymark: {error:#}");
            }
            std::process::exit(1);
        }
    }
}

struct Options(BTreeMap<String, Option<String>>);
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut out = BTreeMap::new();
        let mut args = args.iter().peekable();
        while let Some(key) = args.next() {
            ensure!(key.starts_with("--"), "Unexpected argument {key}");
            let value = args.next_if(|value| !value.starts_with("--")).cloned();
            ensure!(
                out.insert(key.clone(), value).is_none(),
                "Duplicate option {key}"
            );
        }
        Ok(Self(out))
    }
    fn take(&mut self, key: &str) -> Result<Option<String>> {
        self.0
            .remove(key)
            .map(|v| v.with_context(|| format!("{key} needs a value")))
            .transpose()
    }
    fn require(&mut self, key: &str) -> Result<String> {
        self.take(key)?
            .with_context(|| format!("{key} is required"))
    }
    fn flag(&mut self, key: &str) -> Result<bool> {
        match self.0.remove(key) {
            None => Ok(false),
            Some(None) => Ok(true),
            Some(Some(_)) => bail!("{key} does not take a value"),
        }
    }
    fn finish(&self) -> Result<()> {
        ensure!(self.0.is_empty(), "Unexpected options: {:?}", self.0.keys());
        Ok(())
    }
}

fn date_range(from: &str, to: &str) -> Result<(NaiveDate, NaiveDate, i64, i64)> {
    let from = NaiveDate::parse_from_str(from, "%Y-%m-%d")?;
    let to = NaiveDate::parse_from_str(to, "%Y-%m-%d")?;
    ensure!(
        from <= to && to.signed_duration_since(from).num_days() <= 3660,
        "Choose an ordered date range of at most ten years"
    );
    let (start, end) = model::date_range(from, to)?;
    Ok((from, to, start, end))
}

fn run(mut args: Vec<String>) -> Result<Value> {
    let root = if args.first().is_some_and(|s| s == "--root") {
        ensure!(args.len() >= 3, "--root needs a directory and a command");
        let root = PathBuf::from(args.remove(1));
        args.remove(0);
        root
    } else {
        Settings::root()
    };
    let command = args.first().context("Command required")?;
    let mut options = Options::parse(&args[1..])?;
    let mut settings = Settings::load_from(&root)?;
    let data = root.join("data");
    let response = match command.as_str() {
        "months" => json!({"months": database::months(&root)?}),
        "schema" => json!({"schema": database::schema(&root, &options.require("--month")?)?}),
        "rows" => {
            let month = options.require("--month")?;
            let search = options.take("--search")?.unwrap_or_default();
            let offset = options
                .take("--offset")?
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(0);
            let limit = options
                .take("--limit")?
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or(database::PAGE_SIZE);
            let page = database::rows(&root, &month, &search, offset, limit)?;
            let rows: Vec<_> = page.rows.iter().map(|row| json!({"raw": row, "display_app":settings.display_app(&row.app),"category":settings.classify(row).category})).collect();
            json!({"month": month, "offset":offset, "next_offset":page.next_offset, "rows":rows})
        }
        "report" | "usage" | "export" | "remove" => {
            let (from, to, start, end) =
                date_range(&options.require("--from")?, &options.require("--to")?)?;
            match command.as_str() {
                "report" | "usage" => {
                    use analysis::ChartKind;
                    let category = options
                        .take("--category")?
                        .unwrap_or_else(|| "All categories".into());
                    let kind = match options.take("--chart")?.as_deref() {
                        None | Some("categories") => ChartKind::Categories,
                        Some("hours") => ChartKind::Hours,
                        Some("days") => ChartKind::OverTime,
                        Some("apps") => ChartKind::Apps,
                        Some("websites") => ChartKind::Websites,
                        Some(other) => bail!("Unknown chart {other}"),
                    };
                    let archived = options.flag("--archives")?;
                    let idle = options.flag("--idle")?;
                    let result = store::read(&data, &settings, start, end, archived);
                    let report = analysis::Snapshot::new(
                        &result
                            .rows
                            .into_iter()
                            .map(std::sync::Arc::new)
                            .collect::<Vec<_>>(),
                        &settings,
                        from,
                        to,
                        idle,
                        &category,
                        "",
                    );
                    if command == "usage" {
                        let group = options.take("--group")?.unwrap_or_else(|| "Apps".into());
                        ensure!(
                            ["Apps", "Websites", "Categories"].contains(&group.as_str()),
                            "Unknown usage group"
                        );
                        let search = options.take("--search")?.unwrap_or_default();
                        options.finish()?;
                        let tree = analysis::UsageTree::build(&report, &group, &search);
                        let nodes: Vec<_> = tree.nodes.iter().map(|node| {
                            let video = node.video.as_ref().map(|v| json!({
                                "duration_seconds":v.duration_seconds, "loop_enabled":v.loop_enabled,
                                "restart_observed":v.restart_observed
                            }));
                            json!({"name":node.name,"seconds":node.seconds,"categories":node.parts,
                                "depth":node.depth,"parent":node.parent,"children":node.children,
                                "detail":node.detail,"channel_id":node.channel,"video":video})
                        }).collect();
                        return Ok(
                            json!({"from":from.to_string(),"to":to.to_string(),"group":group,"warnings":result.warnings,"nodes":nodes}),
                        );
                    }
                    let buckets: Vec<_> = report
                        .buckets(kind)
                        .iter()
                        .map(
                            |b| json!({"label":b.label,"seconds":b.seconds(),"categories":b.parts}),
                        )
                        .collect();
                    json!({"from":from.to_string(),"to":to.to_string(),"active_seconds":report.active_seconds,"apps_used":report.apps_used,"included_seconds":report.total(),"warnings":result.warnings,"buckets":buckets})
                }
                "export" => {
                    let dest = options.require("--dest")?;
                    options.finish()?;
                    let path = store::export(&data, &settings, start, end, Path::new(&dest))?;
                    json!({"archive":path})
                }
                _ => {
                    let archive = options.require("--archive")?;
                    let confirm = options.flag("--confirm")?;
                    options.finish()?;
                    let archive = Path::new(&archive);
                    store::verify_archive(archive, start, end)?;
                    let mut response = json!({"removed":confirm,"archive":archive,"from":from.to_string(),"to":to.to_string()});
                    if confirm {
                        response["removal"] = json!(collector::remove_with_pause(
                            &root, &settings, start, end, archive
                        )?);
                    }
                    response
                }
            }
        }
        "settings" => json!(settings),
        "sql" => {
            let command = options.take("--statement")?;
            let file = options.take("--file")?;
            options.finish()?;
            let sql = match (command, file) {
                (Some(sql), None) => sql,
                (None, Some(path)) => {
                    ensure!(
                        std::fs::metadata(&path)?.len() <= database::SQL_LIMIT as u64,
                        "SQL file exceeds 64 KiB"
                    );
                    std::fs::read_to_string(path)?
                }
                _ => bail!("Use exactly one of --statement or --file"),
            };
            json!(database::workspace_sql(&root, &sql)?)
        }
        "website-exclude" | "website-restore" => {
            let domain = options.require("--domain")?;
            options.finish()?;
            let excluded = command == "website-exclude";
            let domain = settings.set_website_exclusion(&domain, excluded)?;
            settings.save_to(&root)?;
            json!({"domain":domain,"custom_exclusion":excluded})
        }
        "status" => {
            let (health, pause) = collector::status(&root);
            json!({"health":health,"tracking_paused":pause.active(),"display_app":settings.display_app(&health.app)})
        }
        "pause" | "resume" => {
            let paused = command == "pause";
            let until_ms = if paused {
                let minutes = options
                    .take("--minutes")?
                    .map(|s| s.parse::<i64>())
                    .transpose()?;
                ensure!(
                    minutes.is_none_or(|n| (1..=1440).contains(&n)),
                    "Use 1 to 1440 minutes"
                );
                minutes.map(|n| chrono::Utc::now().timestamp_millis() + n * 60_000)
            } else {
                None
            };
            options.finish()?;
            collector::set_tracking_control(&root, &collector::Control { paused, until_ms })?;
            json!({"paused":paused,"until_ms":until_ms})
        }
        "rules" => {
            json!({"custom":settings.rules,"built_in":*model::DEFAULTS,"app_name_overrides":settings.app_names,"built_in_app_names":model::built_in_app_names()})
        }
        "configure" => {
            let name = options.require("--setting")?;
            let value = options.require("--value")?;
            let val = || value.parse::<bool>().context("Use true or false");
            match name.as_str() {
                "StoreTitles" => settings.store_titles = val()?,
                "ReadDomains" => settings.read_domains = val()?,
                "BackgroundPlayback" => settings.background_playback = val()?,
                "YouTubeMetadata" => settings.youtube_metadata = val()?,
                "LightMode" => settings.light_mode = val()?,
                "FriendlyApps" => settings.friendly_apps = val()?,
                "SkipAdultSites" | "SkipKnownWebsites" => settings.skip_known_websites = val()?,
                "SkipSensitiveApps" => settings.skip_sensitive_apps = val()?,
                "IdleMinutes" => {
                    settings.idle_minutes = value.parse()?;
                    ensure!(
                        (1..=60).contains(&settings.idle_minutes),
                        "Use 1 to 60 minutes"
                    );
                }
                _ => bail!("Unknown setting {name}"),
            }
            options.finish()?;
            settings.save_to(&root)?;
            json!({"updated":name})
        }
        "rename" => {
            let source = options.require("--app")?;
            let name = options.require("--name")?;
            options.finish()?;
            settings.set_app_name(&source, &name)?;
            settings.save_to(&root)?;
            json!({"app":source, "display_app":settings.display_app(&source)})
        }
        "rule-add" => {
            let kind = options.require("--kind")?;
            let pattern = options.require("--match")?;
            let category = options.require("--category")?;
            let title_domain = options.take("--title-domain")?.unwrap_or_default();
            let exclude = options.flag("--exclude")?;
            let keep_active = options.flag("--keep-active")?;
            options.finish()?;
            ensure!(
                ["App", "Domain", "Title contains", "YouTube channel"].contains(&kind.as_str())
                    && !pattern.trim().is_empty()
                    && !category.trim().is_empty(),
                "Invalid rule kind, match, or category"
            );
            settings.rules.insert(
                0,
                model::Rule {
                    kind,
                    pattern,
                    category,
                    title_domain,
                    exclude,
                    keep_active,
                },
            );
            settings.save_to(&root)?;
            json!({"index":0})
        }
        "rule-remove" => {
            let index: usize = options.require("--index")?.parse()?;
            options.finish()?;
            ensure!(index < settings.rules.len(), "No custom rule at this index");
            settings.rules.remove(index);
            settings.save_to(&root)?;
            json!({"removed_index":index})
        }
        "archive-add" | "archive-remove" => {
            let path = options.require("--archive")?;
            options.finish()?;
            if command == "archive-add" {
                let canonical = Path::new(&path).canonicalize()?;
                ensure!(
                    Path::new(&path).join("activity.sqlite").is_file(),
                    "Choose a Daymark archive directory"
                );
                let path = canonical.to_string_lossy().into_owned();
                if !settings.archive_folders.contains(&path) {
                    settings.archive_folders.push(path);
                }
            } else {
                let canonical = Path::new(&path).canonicalize().ok();
                settings.archive_folders.retain(|value| {
                    value != &path
                        && canonical
                            .as_ref()
                            .is_none_or(|p| p.to_string_lossy() != value.as_str())
                });
            }
            settings.save_to(&root)?;
            json!({"archive_folders":settings.archive_folders})
        }
        _ => bail!("Unknown command {command}. See daymark-cli --help"),
    };
    options.finish()?;
    Ok(response)
}
