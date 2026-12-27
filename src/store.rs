use crate::model::{Activity, Settings};
use anyhow::{Context, Result, bail};
use chrono::{Datelike, TimeZone, Utc};
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS activity(id TEXT PRIMARY KEY,start INTEGER NOT NULL,end INTEGER NOT NULL,app TEXT NOT NULL,title TEXT NOT NULL,domain TEXT NOT NULL,path TEXT NOT NULL,state TEXT NOT NULL);CREATE INDEX IF NOT EXISTS ix_activity_time ON activity(start,end);CREATE TABLE IF NOT EXISTS activity_youtube(id TEXT PRIMARY KEY REFERENCES activity(id) ON DELETE CASCADE, metadata TEXT NOT NULL);PRAGMA user_version=1;";
const MIN_UTC_MS: i64 = chrono::DateTime::<Utc>::MIN_UTC.timestamp_millis();
const MAX_UTC_MS: i64 = chrono::DateTime::<Utc>::MAX_UTC.timestamp_millis();
pub struct Store {
    pub root: PathBuf,
    month: String,
    writer: Option<Connection>,
    last: Option<Activity>,
}
#[derive(Default)]
pub struct ReadResult {
    pub rows: Vec<Activity>,
    pub warnings: Vec<String>,
}
fn open(path: &Path, readonly: bool) -> Result<Connection> {
    let c = Connection::open_with_flags(
        path,
        if readonly {
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
        },
    )?;
    c.busy_timeout(Duration::from_secs(3))?;
    c.execute_batch(if readonly {
        "PRAGMA cache_size=-1024"
    } else {
        "PRAGMA cache_size=-512"
    })?;
    if !readonly {
        c.execute_batch(
            "PRAGMA synchronous=FULL;PRAGMA journal_mode=DELETE;PRAGMA foreign_keys=ON;",
        )?;
        c.execute_batch(SCHEMA)?;
    }
    Ok(c)
}
fn put(c: &Connection, a: &Activity) -> Result<()> {
    put_interval(c, a)?;
    if let Some(video) = &a.youtube {
        c.prepare_cached("INSERT INTO activity_youtube VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET metadata=excluded.metadata")?
            .execute(params![a.id, serde_json::to_string(video)?])?;
    }
    Ok(())
}
fn put_interval(c: &Connection, a: &Activity) -> Result<()> {
    c.prepare_cached("INSERT INTO activity VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET end=excluded.end")?.execute(params![a.id,a.start,a.end,a.app.as_ref(),a.title.as_ref(),a.domain.as_ref(),a.path.as_ref(),a.state.as_ref()])?;
    Ok(())
}
impl Store {
    pub fn reset(&mut self) {
        self.last = None;
        self.writer = None;
        self.month.clear();
    }
    pub fn new(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            month: String::new(),
            writer: None,
            last: None,
        })
    }
    pub fn append(&mut self, mut a: Activity) -> Result<()> {
        if a.end <= a.start {
            return Ok(());
        }
        let dt = chrono::DateTime::from_timestamp_millis(a.start)
            .context("Invalid activity timestamp")?;
        let (year, month) = if dt.month() == 12 {
            (dt.year() + 1, 1)
        } else {
            (dt.year(), dt.month() + 1)
        };
        let boundary = Utc
            .with_ymd_and_hms(year, month, 1, 0, 0, 0)
            .single()
            .context("Invalid month boundary")?
            .timestamp_millis();
        if a.end > boundary {
            let end = a.end;
            a.end = boundary;
            self.append(a.clone())?;
            a.id = uuid::Uuid::new_v4().simple().to_string();
            a.start = boundary;
            a.end = end;
            return self.append(a);
        }
        let month = dt.format("%Y-%m").to_string();
        if month != self.month {
            self.writer = None;
            self.writer = Some(open(&self.root.join(format!("{month}.sqlite")), false)?);
            self.month = month;
            self.last = None;
        }
        let coalesced = if let Some(last) = &self.last
            && last.end == a.start
            && a.end - last.start <= 60_000
            && last.same_identity(&a)
        {
            a.id = last.id.clone();
            a.start = last.start;
            true
        } else {
            false
        };
        let writer = self.writer.as_mut().unwrap();
        if a.youtube.is_some() && !coalesced {
            let tx = writer.transaction()?;
            put(&tx, &a)?;
            tx.commit()?;
        } else {
            put_interval(writer, &a)?;
        }
        self.last = Some(a);
        Ok(())
    }
}
fn intern(pool: &mut HashSet<Arc<str>>, text: &str) -> Arc<str> {
    if let Some(s) = pool.get(text) {
        return s.clone();
    }
    let s: Arc<str> = text.into();
    pool.insert(s.clone());
    s
}
pub fn read_file(path: &Path, from: i64, to: i64) -> Result<Vec<Activity>> {
    let mut pool = HashSet::new();
    read_file_intern(path, from, to, &mut pool, ReadMode::Clipped)
}

enum ReadMode {
    Normalize,
    Clipped,
    Original,
}

fn read_file_intern(
    path: &Path,
    from: i64,
    to: i64,
    pool: &mut HashSet<Arc<str>>,
    mode: ReadMode,
) -> Result<Vec<Activity>> {
    let c = open(path, true)?;
    let tx = c.unchecked_transaction()?;
    let rows = read_connection(&tx, from, to, pool, mode)?;
    tx.commit()?;
    Ok(rows)
}
fn read_connection(
    c: &Connection,
    from: i64,
    to: i64,
    pool: &mut HashSet<Arc<str>>,
    mode: ReadMode,
) -> Result<Vec<Activity>> {
    let table: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='activity_youtube')",
        [],
        |r| r.get(0),
    )?;
    let metadata = table
        && c.query_row("SELECT EXISTS(SELECT 1 FROM activity_youtube)", [], |r| {
            r.get(0)
        })?;
    let sql = if metadata {
        "SELECT a.id,start,end,app,title,domain,path,state,y.metadata FROM activity a LEFT JOIN activity_youtube y ON y.id=a.id WHERE end>?1 AND start<?2"
    } else {
        "SELECT id,start,end,app,title,domain,path,state,NULL FROM activity WHERE end>?1 AND start<?2"
    };
    let order = match mode {
        // The range index already provides start order. Normalization applies the
        // end-descending tie break once across all files.
        ReadMode::Normalize => "start",
        ReadMode::Clipped | ReadMode::Original => "start,end DESC",
    };
    let clip = !matches!(mode, ReadMode::Original);
    let mut stmt = c.prepare(&format!("{sql} ORDER BY {order}"))?;
    let mut query = stmt.query(params![from, to])?;
    let mut rows = Vec::new();
    while let Some(row) = query.next()? {
        let start = row.get::<_, i64>(1)?;
        let end = row.get::<_, i64>(2)?;
        anyhow::ensure!(
            start >= MIN_UTC_MS && end <= MAX_UTC_MS && end > start,
            "Invalid UTC activity interval"
        );
        let youtube = if let Some(raw) = row.get::<_, Option<String>>(8)? {
            let video: crate::youtube::Video = serde_json::from_str(&raw)?;
            anyhow::ensure!(video.valid(), "Invalid YouTube activity metadata");
            Some(Arc::new(video))
        } else {
            None
        };
        rows.push(Activity {
            id: row.get(0)?,
            start: if clip { start.max(from) } else { start },
            end: if clip { end.min(to) } else { end },
            app: intern(pool, row.get_ref(3)?.as_str()?),
            title: intern(pool, row.get_ref(4)?.as_str()?),
            domain: intern(pool, row.get_ref(5)?.as_str()?),
            path: intern(pool, row.get_ref(6)?.as_str()?),
            state: intern(pool, row.get_ref(7)?.as_str()?),
            youtube,
        });
    }
    Ok(rows)
}
pub fn normalize(mut rows: Vec<Activity>) -> Vec<Activity> {
    rows.sort_unstable_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut end = i64::MIN;
    rows.retain_mut(|a| {
        a.start = a.start.max(end);
        if a.end <= a.start {
            return false;
        }
        end = a.end;
        true
    });
    rows
}
pub fn read(root: &Path, settings: &Settings, from: i64, to: i64, archives: bool) -> ReadResult {
    read_matching(root, settings, from, to, archives, |_| true)
}

fn read_matching(
    root: &Path,
    settings: &Settings,
    from: i64,
    to: i64,
    archives: bool,
    include: impl Fn(&Activity) -> bool,
) -> ReadResult {
    let mut out = ReadResult::default();
    let mut pool = HashSet::new();
    let mut folders = vec![root.to_path_buf()];
    if archives {
        folders.extend(settings.archive_folders.iter().map(PathBuf::from));
    }
    folders.sort();
    folders.dedup();
    for folder in folders {
        let files = match fs::read_dir(&folder) {
            Ok(f) => f,
            Err(e) => {
                out.warnings
                    .push(format!("Archive unavailable: {} ({e})", folder.display()));
                continue;
            }
        };
        for file in files
            .filter_map(Result::ok)
            .map(|f| f.path())
            .filter(|p| p.extension().is_some_and(|s| s == "sqlite"))
        {
            let stem = file.file_stem().unwrap_or_default().to_string_lossy();
            if stem.len() == 7
                && let Ok(date) =
                    chrono::NaiveDate::parse_from_str(&format!("{stem}-01"), "%Y-%m-%d")
            {
                let start = date.and_hms_opt(0, 0, 0).unwrap().and_utc();
                let next = if date.month() == 12 {
                    chrono::NaiveDate::from_ymd_opt(date.year() + 1, 1, 1)
                } else {
                    chrono::NaiveDate::from_ymd_opt(date.year(), date.month() + 1, 1)
                }
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc();
                if next.timestamp_millis() <= from || start.timestamp_millis() >= to {
                    continue;
                }
            }
            match read_file_intern(&file, from, to, &mut pool, ReadMode::Normalize) {
                Ok(rows) => out.rows.extend(rows.into_iter().filter(&include)),
                Err(e) => out.warnings.push(format!(
                    "{}: {e}",
                    file.file_name().unwrap_or_default().to_string_lossy()
                )),
            }
        }
    }
    out.rows = normalize(out.rows);
    out
}
pub fn export(
    root: &Path,
    settings: &Settings,
    from: i64,
    to: i64,
    dest: &Path,
) -> Result<PathBuf> {
    if from >= to {
        bail!("Choose a valid date range")
    }
    let data = read_matching(root, settings, from, to, false, |a| {
        !settings.is_excluded(a)
    });
    if !data.warnings.is_empty() {
        bail!("Export stopped: {}", data.warnings.join("; "))
    }
    if data.rows.is_empty() {
        bail!("No exportable local activity in this date range")
    }
    let local = |t| {
        chrono::DateTime::from_timestamp_millis(t)
            .unwrap()
            .with_timezone(&chrono::Local)
            .format("%Y%m%d")
            .to_string()
    };
    let dir = dest.join(format!(
        "daymark-{}-{}-{}",
        local(from),
        local(to - 1),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    fs::create_dir_all(&dir)?;
    let sqlite = dir.join("activity.sqlite");
    let mut c = open(&sqlite, false)?;
    let tx = c.transaction()?;
    for a in &data.rows {
        put(&tx, a)?
    }
    tx.commit()?;
    drop(c);
    let check = read_file(&sqlite, from, to)?;
    if data.rows != check {
        bail!("Archive verification failed; source data is unchanged")
    }
    let c = open(&sqlite, true)?;
    let integrity: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        bail!("Archive integrity failed")
    }
    drop(c);
    use std::io::Write;
    let mut csv_file = fs::File::create(dir.join("activity.csv"))?;
    csv_file.write_all(&[0xEF, 0xBB, 0xBF])?;
    let mut csv = csv::Writer::from_writer(csv_file);
    csv.write_record([
        "start_utc",
        "end_utc",
        "seconds",
        "app",
        "domain",
        "title",
        "category",
        "state",
        "youtube_channel_id",
        "youtube_channel",
        "video_length_seconds",
        "loop_enabled",
        "restart_observed",
        "app_display_name",
    ])?;
    fn safe(s: &str) -> String {
        if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
            format!("'{s}")
        } else {
            s.into()
        }
    }
    for a in &data.rows {
        let video = a.youtube.as_deref();
        csv.write_record([
            chrono::DateTime::from_timestamp_millis(a.start)
                .unwrap()
                .to_rfc3339(),
            chrono::DateTime::from_timestamp_millis(a.end)
                .unwrap()
                .to_rfc3339(),
            a.seconds().to_string(),
            safe(&a.app),
            safe(&a.domain),
            safe(&a.title),
            safe(settings.classify(a).category),
            a.state.to_string(),
            video.map(|v| safe(&v.channel_id)).unwrap_or_default(),
            video.map(|v| safe(&v.channel_name)).unwrap_or_default(),
            video
                .and_then(|v| v.duration_seconds)
                .map(|s| s.to_string())
                .unwrap_or_default(),
            video
                .map(|v| v.loop_enabled.to_string())
                .unwrap_or_default(),
            video
                .map(|v| v.restart_observed.to_string())
                .unwrap_or_default(),
            safe(&settings.display_app(&a.app)),
        ])?
    }
    csv.flush()?;
    let category_rules: Vec<_> = settings.rules.iter().filter(|rule| !rule.exclude).collect();
    fs::write(
        dir.join("rules.json"),
        serde_json::to_vec_pretty(&category_rules)?,
    )?;
    fs::write(
        dir.join("README.txt"),
        format!(
            "Daymark date-range archive v2\nUTC milliseconds: {from} to {to} (exclusive end)\nRecords: {}\nRecorded milliseconds: {}\nSHA256 activity.sqlite: {}\nSHA256 activity.csv: {}\nSHA256 rules.json: {}\n\nStandard SQLite 3, schema version 1, compatible with Daymark. CSV includes the same data with spreadsheet formula escaping. rules.json preserves custom category rules. No expiry. Add this exact folder under Archives to reconnect it.\n",
            data.rows.len(),
            data.rows.iter().map(|a| a.end - a.start).sum::<i64>(),
            file_sha256(&sqlite)?,
            file_sha256(&dir.join("activity.csv"))?,
            file_sha256(&dir.join("rules.json"))?,
        ),
    )?;
    Ok(dir)
}
fn file_sha256(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn verify_legacy_sidecars(archive: &Path, receipt: &str) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};

    let expected_rows: usize = receipt
        .lines()
        .find_map(|line| line.strip_prefix("Records: "))
        .context("Archive is missing its record count")?
        .parse()
        .context("Invalid archive record count")?;
    let mut file = fs::File::open(archive.join("activity.csv")).context("Missing activity.csv")?;
    file.seek(SeekFrom::End(-1))
        .context("Incomplete activity.csv")?;
    let mut last_byte = [0];
    file.read_exact(&mut last_byte)?;
    anyhow::ensure!(last_byte == *b"\n", "Incomplete activity.csv");
    file.rewind()?;
    let mut csv = csv::Reader::from_reader(file);
    let mut row = csv::ByteRecord::new();
    let mut rows = 0;
    while csv
        .read_byte_record(&mut row)
        .context("Malformed activity.csv")?
    {
        rows += 1;
    }
    anyhow::ensure!(rows == expected_rows, "Incomplete activity.csv");

    let rules = fs::File::open(archive.join("rules.json")).context("Missing rules.json")?;
    serde_json::from_reader::<_, Vec<crate::model::Rule>>(rules).context("Malformed rules.json")?;
    Ok(())
}

/// Check the promised backup and exact date range before any source write.
pub fn verify_archive(archive: &Path, from: i64, to: i64) -> Result<()> {
    let receipt = fs::read_to_string(archive.join("README.txt"))
        .context("A complete Daymark archive is required")?;
    anyhow::ensure!(
        receipt
            .lines()
            .any(|line| line == format!("UTC milliseconds: {from} to {to} (exclusive end)")),
        "The backup covers a different date range"
    );
    let header = receipt.lines().next();
    let checksums: &[_] = match header {
        Some("Daymark date-range archive v2") => &["activity.sqlite", "activity.csv", "rules.json"],
        Some("Daymark date-range archive") => {
            verify_legacy_sidecars(archive, &receipt)?;
            &["activity.sqlite"]
        }
        _ => bail!("Invalid Daymark archive receipt"),
    };
    for name in checksums {
        let prefix = format!("SHA256 {name}: ");
        let expected = receipt
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .with_context(|| format!("Archive is missing the checksum for {name}"))?;
        let hash = file_sha256(&archive.join(name))
            .with_context(|| format!("Cannot read archived {name}"))?;
        anyhow::ensure!(
            hash == expected,
            "Archive checksum changed for {name}. Export again; nothing was removed"
        );
    }
    Ok(())
}

#[derive(Debug, Default, serde::Serialize)]
pub struct RemovalReport {
    committed_months: Vec<String>,
    pending_months: Vec<String>,
    compaction_failures: Vec<String>,
}

impl std::fmt::Display for RemovalReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.committed_months.is_empty() {
            write!(f, "No records were removed")?;
        } else {
            write!(
                f,
                "Removed records from {}",
                self.committed_months.join(", ")
            )?;
        }
        if !self.pending_months.is_empty() {
            write!(
                f,
                ". Removal pending for {}",
                self.pending_months.join(", ")
            )?;
        }
        if !self.compaction_failures.is_empty() {
            write!(
                f,
                ". Compaction failed for {}",
                self.compaction_failures.join(", ")
            )?;
        }
        Ok(())
    }
}

pub fn remove_range(
    root: &Path,
    settings: &Settings,
    from: i64,
    to: i64,
    archive: &Path,
) -> Result<RemovalReport> {
    verify_archive(archive, from, to)?;
    let backed = read_file(&archive.join("activity.sqlite"), from, to)?;
    let mut snapshots = Vec::new();
    for entry in fs::read_dir(root)? {
        let file = entry?.path();
        if file.extension().is_none_or(|s| s != "sqlite") {
            continue;
        }
        let mut rows = read_file(&file, from, to)?;
        rows.retain(|a| !settings.is_excluded(a));
        if !rows.is_empty() {
            snapshots.push((file, rows));
        }
    }
    snapshots.sort_by(|a, b| a.0.cmp(&b.0));
    // Exports use the normalized report view. Never delete rows that it
    // would discard or shorten, even when the overlap spans two files.
    let mut source: Vec<_> = snapshots.iter().flat_map(|(_, rows)| rows).collect();
    source.sort_unstable_by_key(|row| row.start);
    if source.iter().any(|row| row.end <= row.start)
        || source.windows(2).any(|pair| pair[0].end > pair[1].start)
    {
        bail!("Overlapping or invalid activity cannot be moved safely. Nothing was removed")
    }
    if !source.into_iter().eq(&backed) {
        bail!("Source or archive changed. Export again; nothing was removed")
    }
    let mut report = RemovalReport {
        pending_months: snapshots
            .iter()
            .map(|(file, _)| {
                file.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect(),
        ..Default::default()
    };
    for (file, expected) in snapshots {
        let connection = match remove_file_range(&file, &expected, from, to, settings) {
            Ok(connection) => connection,
            Err(error) => return Err(error.context(report)),
        };
        // The deletion is durable even if VACUUM or a later month fails.
        let month = report.pending_months.remove(0);
        report.committed_months.push(month.clone());
        if let Err(error) = connection.execute_batch("VACUUM") {
            report.compaction_failures.push(month);
            return Err(error).context(report);
        }
    }
    Ok(report)
}
fn remove_file_range(
    file: &Path,
    expected: &[Activity],
    from: i64,
    to: i64,
    settings: &Settings,
) -> Result<Connection> {
    let mut c = open(file, false)?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut overlaps = read_connection(&tx, from, to, &mut HashSet::new(), ReadMode::Original)?;
    overlaps.retain(|a| !settings.is_excluded(a));
    let clipped: Vec<_> = overlaps
        .iter()
        .cloned()
        .map(|mut a| {
            a.start = a.start.max(from);
            a.end = a.end.min(to);
            a
        })
        .collect();
    if expected != clipped {
        bail!("Source changed before removal. Archive retained; this file was not modified")
    }
    for a in overlaps {
        anyhow::ensure!(
            tx.execute("DELETE FROM activity WHERE id=?1", [&a.id])? == 1,
            "Could not remove the verified record"
        );
        if a.start < from {
            let mut before = a.clone();
            before.id = uuid::Uuid::new_v4().simple().to_string();
            before.end = from;
            put(&tx, &before)?
        }
        if a.end > to {
            let mut after = a;
            after.id = uuid::Uuid::new_v4().simple().to_string();
            after.start = to;
            put(&tx, &after)?
        }
    }
    tx.commit()?;
    Ok(c)
}
pub fn disk_size(root: &Path) -> u64 {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|f| f.path().extension().is_some_and(|s| s == "sqlite"))
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analysis::Snapshot, model::Rule};
    fn fixture() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "daymark-rust-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn normalization_conserves_utc_coverage_without_counting_overlaps_twice() {
        const WIDTH: usize = 256;
        let epoch = Utc
            .with_ymd_and_hms(2026, 2, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis()
            - 128;
        let mut seed = 0x6a09_e667_f3bc_c909u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed as usize) % WIDTH
        };
        for case in 0..128 {
            let mut rows = Vec::new();
            let mut expected = [false; WIDTH];
            for _ in 0..12 {
                let first = next();
                let last = (first + next() % 30).min(WIDTH);
                expected[first..last].fill(true);
                rows.push(Activity::new(
                    epoch + first as i64,
                    epoch + last as i64,
                    "Editor",
                    "",
                    "",
                    "",
                    "active",
                ));
            }
            let result = normalize(rows);
            assert!(result.windows(2).all(|pair| pair[0].end <= pair[1].start));
            let mut actual = [false; WIDTH];
            for row in result {
                assert!(row.start < row.end);
                actual[(row.start - epoch) as usize..(row.end - epoch) as usize].fill(true);
            }
            assert_eq!(actual, expected, "seeded case {case}");
        }
    }

    #[test]
    fn export_and_move_across_utc_months_preserves_exact_unarchived_intervals() {
        let root = fixture();
        let mut store = Store::new(root.join("data")).unwrap();
        let month = Utc
            .with_ymd_and_hms(2026, 2, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        let row = |start, end, title| {
            Activity::new(
                month + start,
                month + end,
                "Editor",
                title,
                "",
                r"C:\Fictional\editor.exe",
                "active",
            )
        };
        let before = row(-20_000, -15_000, "Untouched before");
        let after = row(15_000, 20_000, "Untouched after");
        let crossing = row(-12_000, 12_000, "Across months");
        for source in [
            &before,
            &row(-13_000, -12_000, "Across months"),
            &crossing,
            &after,
        ] {
            store.append(source.clone()).unwrap();
        }
        let data = store.root.clone();
        drop(store);
        let settings = Settings::default();
        let from = month - 2_500;
        let to = month + 3_750;
        let archive = export(&data, &settings, from, to, &root).unwrap();
        let backed = read_file(&archive.join("activity.sqlite"), from, to).unwrap();
        assert_eq!(
            backed.iter().map(|a| (a.start, a.end)).collect::<Vec<_>>(),
            [(from, month), (month, to)]
        );
        assert!(backed.iter().all(|a| a.same_identity(&crossing)));

        remove_range(&data, &settings, from, to, &archive).unwrap();
        let left = read_file(&data.join("2026-01.sqlite"), month - 30_000, to).unwrap();
        let right = read_file(&data.join("2026-02.sqlite"), from, month + 30_000).unwrap();
        assert_eq!(left.len(), 2);
        assert_eq!(right.len(), 2);
        assert_eq!(left[0], before);
        assert_eq!(right[1], after);
        assert_eq!((left[1].start, left[1].end), (month - 13_000, from));
        assert_eq!((right[0].start, right[0].end), (to, month + 12_000));
        assert!(left[1].same_identity(&crossing) && right[0].same_identity(&crossing));
    }

    #[test]
    fn excluded_history_stays_out_of_reports_and_archive_activity() {
        let root = fixture();
        let mut store = Store::new(root.join("data")).unwrap();
        let mut settings = Settings::default();
        settings
            .set_website_exclusion("blocked.example", true)
            .unwrap();
        let category_rule = Rule {
            kind: "App".into(),
            pattern: "Editor".into(),
            title_domain: String::new(),
            category: "Work".into(),
            keep_active: false,
            exclude: false,
        };
        settings.rules.push(category_rule.clone());
        for (kind, pattern) in [
            ("App", "Fictional vault"),
            ("Title contains", "confidential"),
        ] {
            settings.rules.push(Rule {
                kind: kind.into(),
                pattern: pattern.into(),
                title_domain: String::new(),
                category: "Excluded".into(),
                keep_active: false,
                exclude: true,
            });
        }
        let allowed = Activity::new(
            1_000,
            2_000,
            "Editor",
            "Ordinary notes",
            "public.example",
            "",
            "active",
        );
        let excluded = [
            Activity::new(
                2_000,
                3_000,
                "Fictional vault",
                "Vault session",
                "",
                "",
                "active",
            ),
            Activity::new(
                3_000,
                4_000,
                "Browser",
                "Blocked page",
                "login.blocked.example",
                "",
                "active",
            ),
            Activity::new(
                4_000,
                5_000,
                "Editor",
                "Ticket 123 confidential",
                "public.example",
                "",
                "active",
            ),
        ];
        for record in std::iter::once(&allowed).chain(&excluded) {
            store.append(record.clone()).unwrap();
        }
        let data = store.root.clone();
        drop(store);
        let raw = read(&data, &settings, 0, 10_000, false);
        let day = chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
        let snapshot = Snapshot::new(
            &raw.rows.into_iter().map(Arc::new).collect::<Vec<_>>(),
            &settings,
            day,
            day,
            false,
            "All categories",
            "",
        );
        assert_eq!(snapshot.rows.len(), 1);
        assert_eq!(*snapshot.rows[0].activity, allowed);
        let archive = export(&data, &settings, 0, 10_000, &root).unwrap();
        assert_eq!(
            read_file(&archive.join("activity.sqlite"), 0, 10_000).unwrap(),
            [allowed]
        );
        let csv = fs::read_to_string(archive.join("activity.csv")).unwrap();
        assert_eq!(csv.lines().count(), 2);
        assert!(csv.contains("Ordinary notes"));
        for text in [
            "Fictional vault",
            "Vault session",
            "login.blocked.example",
            "Blocked page",
            "Ticket 123 confidential",
        ] {
            assert!(!csv.contains(text), "{text}");
        }
        let rules: Vec<Rule> =
            serde_json::from_slice(&fs::read(archive.join("rules.json")).unwrap()).unwrap();
        assert_eq!(rules, [category_rule]);
        remove_range(&data, &settings, 0, 10_000, &archive).unwrap();
        assert_eq!(read(&data, &settings, 0, 10_000, false).rows, excluded);
    }

    #[test]
    fn partial_archive_payloads_cannot_delete_source_rows() {
        let root = fixture();
        let mut store = Store::new(root.join("data")).unwrap();
        let row = Activity::new(1_000, 2_000, "Editor", "Fictional notes", "", "", "active");
        store.append(row.clone()).unwrap();
        let data = store.root.clone();
        drop(store);
        let settings = Settings::default();
        for name in ["activity.sqlite", "activity.csv", "rules.json"] {
            let archive = export(&data, &settings, 0, 10_000, &root).unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(archive.join(name))
                .unwrap()
                .set_len(1)
                .unwrap();
            let err = remove_range(&data, &settings, 0, 10_000, &archive).unwrap_err();
            assert!(err.to_string().contains(name), "{err:#}");
            assert_eq!(
                read(&data, &settings, 0, 10_000, false).rows.as_slice(),
                std::slice::from_ref(&row)
            );
        }
    }

    #[test]
    fn legacy_archive_requires_complete_sidecars() {
        let root = fixture();
        let mut store = Store::new(root.join("data")).unwrap();
        let row = Activity::new(1_000, 2_000, "Editor", "Fictional notes", "", "", "active");
        store.append(row.clone()).unwrap();
        let data = store.root.clone();
        drop(store);
        let settings = Settings::default();
        let export_legacy = || {
            let archive = export(&data, &settings, 0, 10_000, &root).unwrap();
            let receipt = fs::read_to_string(archive.join("README.txt")).unwrap();
            let mut legacy = vec!["Daymark date-range archive"];
            legacy.extend(receipt.lines().filter(|line| {
                [
                    "UTC milliseconds: ",
                    "Records: ",
                    "Recorded milliseconds: ",
                    "SHA256 activity.sqlite: ",
                ]
                .iter()
                .any(|prefix| line.starts_with(prefix))
            }));
            fs::write(
                archive.join("README.txt"),
                format!("{}\n", legacy.join("\n")),
            )
            .unwrap();
            archive
        };

        let intact = export_legacy();
        verify_archive(&intact, 0, 10_000).unwrap();

        let truncated_csv = export_legacy();
        fs::OpenOptions::new()
            .write(true)
            .open(truncated_csv.join("activity.csv"))
            .unwrap()
            .set_len(1)
            .unwrap();
        assert!(remove_range(&data, &settings, 0, 10_000, &truncated_csv).is_err());
        assert_eq!(
            read(&data, &settings, 0, 10_000, false).rows.as_slice(),
            std::slice::from_ref(&row)
        );

        let header_only_csv = export_legacy();
        let csv_path = header_only_csv.join("activity.csv");
        let csv_bytes = fs::read(&csv_path).unwrap();
        let header_end = csv_bytes.iter().position(|&b| b == b'\n').unwrap() + 1;
        fs::write(&csv_path, &csv_bytes[..header_end]).unwrap();
        assert!(remove_range(&data, &settings, 0, 10_000, &header_only_csv).is_err());
        assert_eq!(
            read(&data, &settings, 0, 10_000, false).rows.as_slice(),
            std::slice::from_ref(&row)
        );

        let truncated_rules = export_legacy();
        fs::write(truncated_rules.join("rules.json"), "[").unwrap();
        assert!(remove_range(&data, &settings, 0, 10_000, &truncated_rules).is_err());
        assert_eq!(
            read(&data, &settings, 0, 10_000, false).rows.as_slice(),
            std::slice::from_ref(&row)
        );

        let fresh = export_legacy();
        remove_range(&data, &settings, 0, 10_000, &fresh).unwrap();
        assert!(read(&data, &settings, 0, 10_000, false).rows.is_empty());
    }

    #[test]
    fn malformed_archive_interval_warns_without_adding_partial_activity() {
        let root = fixture();
        let mut store = Store::new(root.join("data")).unwrap();
        let row = Activity::new(1_000, 2_000, "Editor", "", "", "", "active");
        store.append(row.clone()).unwrap();
        let data = store.root.clone();
        drop(store);
        let mut settings = Settings::default();
        let archive = export(&data, &settings, 0, 10_000, &root).unwrap();
        let db = open(&archive.join("activity.sqlite"), false).unwrap();
        db.execute("UPDATE activity SET start=2000,end=3000", [])
            .unwrap();
        // A corrupt end would otherwise be clipped into a plausible interval.
        put(
            &db,
            &Activity::new(4_000, i64::MAX, "Other", "", "", "", "active"),
        )
        .unwrap();
        drop(db);
        settings
            .archive_folders
            .push(archive.to_string_lossy().into());
        let result = read(&data, &settings, 0, 10_000, true);
        assert_eq!(result.rows, [row]);
        assert_eq!(result.warnings.len(), 1);
        assert!(result.warnings[0].contains("Invalid UTC activity interval"));
    }
    #[test]
    fn youtube_details_survive_export_and_both_removal_boundaries() {
        let root = fixture();
        let data = root.join("data");
        let from = 3000;
        let to = 5000;
        let mut store = Store::new(data.clone()).unwrap();
        let mut row = Activity::new(
            1000,
            8000,
            "brave",
            "Fictional video",
            "youtube.com",
            "",
            "active",
        );
        row.youtube = Some(Arc::new(crate::youtube::Video {
            channel_id: "UCabcdefghijklmnopqrstuv".into(),
            channel_name: "Fictional channel".into(),
            duration_seconds: Some(500),
            loop_enabled: true,
            restart_observed: true,
        }));
        store.append(row.clone()).unwrap();
        drop(store);
        let settings = Settings::default();
        let archive = export(&data, &settings, from, to, &root).unwrap();
        let exported = read_file(&archive.join("activity.sqlite"), from, to).unwrap();
        assert_eq!(exported[0].youtube, row.youtube);
        let csv = fs::read_to_string(archive.join("activity.csv")).unwrap();
        assert!(csv.contains("Fictional channel,500,true,true"));
        remove_range(&data, &settings, from, to, &archive).unwrap();
        let remaining = read(&data, &settings, 0, 10000, false);
        assert_eq!(remaining.rows.len(), 2);
        assert!(remaining.rows.iter().all(|a| a.youtube == row.youtube));
        assert_eq!((remaining.rows[0].end, remaining.rows[1].start), (from, to));
        let c = open(&data.join("1970-01.sqlite"), true).unwrap();
        assert_eq!(
            c.query_row("SELECT COUNT(*) FROM activity_youtube", [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            2
        );
    }
    #[test]
    fn removal_refuses_nested_and_shortened_intervals() {
        let settings = Settings::default();
        for end in [3000, 6000] {
            let root = fixture();
            let data = root.join("data");
            let mut store = Store::new(data.clone()).unwrap();
            let first = Activity::new(1000, 5000, "Code", "first", "", "", "active");
            let other = Activity::new(2000, end, "Code", "other", "", "", "active");
            store.append(first.clone()).unwrap();
            store.append(other.clone()).unwrap();
            drop(store);
            let archive = export(&data, &settings, 1500, 5500, &root).unwrap();
            assert!(remove_range(&data, &settings, 1500, 5500, &archive).is_err());
            assert_eq!(
                read_file(&data.join("1970-01.sqlite"), 0, 10000).unwrap(),
                [first, other]
            );
        }
    }
    #[test]
    fn removal_refuses_replaced_record_with_identical_content() {
        let root = fixture();
        let data = root.join("data");
        let settings = Settings::default();
        let mut store = Store::new(data.clone()).unwrap();
        store
            .append(Activity::new(1000, 5000, "Code", "first", "", "", "active"))
            .unwrap();
        drop(store);
        let archive = export(&data, &settings, 0, 10000, &root).unwrap();
        let file = data.join("1970-01.sqlite");
        open(&file, false)
            .unwrap()
            .execute("UPDATE activity SET id='replacement'", [])
            .unwrap();
        assert!(remove_range(&data, &settings, 0, 10000, &archive).is_err());
        assert_eq!(read_file(&file, 0, 10000).unwrap()[0].id, "replacement");
    }
    #[test]
    fn concurrent_append_before_removal_is_preserved() {
        let root = fixture();
        let file = root.join("activity.sqlite");
        let c = open(&file, false).unwrap();
        put(
            &c,
            &Activity::new(1000, 2000, "Code", "first", "", "", "active"),
        )
        .unwrap();
        let verified = read_file(&file, 0, 10000).unwrap();
        put(
            &c,
            &Activity::new(
                2000,
                3000,
                "Code",
                "new after verification",
                "",
                "",
                "active",
            ),
        )
        .unwrap();
        drop(c);
        assert!(remove_file_range(&file, &verified, 0, 10000, &Settings::default()).is_err());
        let retained = read_file(&file, 0, 10000).unwrap();
        assert_eq!(retained.len(), 2);
        assert_eq!(retained.iter().map(Activity::seconds).sum::<f64>(), 2.);
    }
    #[test]
    fn export_remove_restore_boundary() {
        let root = fixture();
        let mut store = Store::new(root.join("data")).unwrap();
        let settings = Settings::default();
        store
            .append(Activity::new(
                1000,
                10000,
                "Code",
                "=formula",
                "github.com",
                "",
                "active",
            ))
            .unwrap();
        drop(store);
        let archive = export(&root.join("data"), &settings, 3000, 7000, &root).unwrap();
        assert_eq!(
            read_file(&archive.join("activity.sqlite"), 0, 20000).unwrap()[0].seconds(),
            4.
        );
        remove_range(&root.join("data"), &settings, 3000, 7000, &archive).unwrap();
        let rows = read(&root.join("data"), &settings, 0, 20000, false).rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().map(Activity::seconds).sum::<f64>(), 5.);
        let mut linked = settings;
        linked
            .archive_folders
            .push(archive.to_string_lossy().into());
        assert_eq!(
            read(&root.join("data"), &linked, 0, 20000, true)
                .rows
                .iter()
                .map(Activity::seconds)
                .sum::<f64>(),
            9.
        );
    }
    #[test]
    fn tampered_archive_rejected() {
        let root = fixture();
        let settings = Settings::default();
        let mut store = Store::new(root.join("data")).unwrap();
        store
            .append(Activity::new(
                1000, 5000, "Code", "private", "", "", "active",
            ))
            .unwrap();
        drop(store);
        let archive = export(&root.join("data"), &settings, 0, 10000, &root).unwrap();
        let c = open(&archive.join("activity.sqlite"), false).unwrap();
        c.execute("UPDATE activity SET title='changed'", [])
            .unwrap();
        drop(c);
        assert!(remove_range(&root.join("data"), &settings, 0, 10000, &archive).is_err());
        assert_eq!(
            read(&root.join("data"), &settings, 0, 10000, false)
                .rows
                .len(),
            1
        )
    }
    #[test]
    fn dedup_and_coalesce() {
        let root = fixture();
        let mut store = Store::new(root.join("data")).unwrap();
        for i in 0..100 {
            store
                .append(Activity::new(
                    1000 + i * 2000,
                    3000 + i * 2000,
                    "Code",
                    "same",
                    "",
                    "",
                    "active",
                ))
                .unwrap()
        }
        drop(store);
        let rows = read(&root.join("data"), &Settings::default(), 0, 500000, false).rows;
        assert_eq!(rows.len(), 4);
        let both = normalize([rows.clone(), rows].concat());
        assert_eq!(both.iter().map(Activity::seconds).sum::<f64>(), 200.);
    }
    #[test]
    fn month_rotation() {
        let root = fixture();
        let mut store = Store::new(root.join("data")).unwrap();
        let t = Utc
            .with_ymd_and_hms(2026, 2, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        store
            .append(Activity::new(
                t - 2000,
                t + 2000,
                "vlc",
                "film",
                "",
                "",
                "active",
            ))
            .unwrap();
        drop(store);
        assert_eq!(fs::read_dir(root.join("data")).unwrap().count(), 2)
    }
    #[test]
    fn removal_distinguishes_rollback_from_failed_compaction() {
        let boundary = Utc
            .with_ymd_and_hms(2026, 2, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        let (from, to) = (boundary - 1000, boundary + 1000);
        let settings = Settings::default();
        for fail_compaction in [false, true] {
            let root = fixture();
            let data = root.join("data");
            let mut store = Store::new(data.clone()).unwrap();
            store
                .append(Activity::new(from, to, "Code", "sample", "", "", "active"))
                .unwrap();
            drop(store);
            let archive = export(&data, &settings, from, to, &root).unwrap();
            let january = data.join("2026-01.sqlite");
            let february = data.join("2026-02.sqlite");
            if fail_compaction {
                // Simulate a database created with a custom collation. Only
                // VACUUM needs to recreate this unrelated table.
                open(&january, false).unwrap().execute_batch(
                    "CREATE TABLE extra(value TEXT);
                     PRAGMA writable_schema=ON;
                     UPDATE sqlite_schema SET sql='CREATE TABLE extra(value TEXT COLLATE unavailable)'
                     WHERE name='extra';
                     PRAGMA writable_schema=OFF;"
                ).unwrap();
            } else {
                open(&february, false)
                    .unwrap()
                    .execute_batch(
                        "CREATE TRIGGER stop_delete BEFORE DELETE ON activity
                     BEGIN SELECT RAISE(ABORT, 'delete failed'); END;",
                    )
                    .unwrap();
            }
            let error = remove_range(&data, &settings, from, to, &archive).unwrap_err();
            let report = error.downcast_ref::<RemovalReport>().unwrap();
            assert_eq!(report.committed_months, ["2026-01"]);
            assert_eq!(report.pending_months, ["2026-02"]);
            if fail_compaction {
                assert_eq!(report.compaction_failures, ["2026-01"]);
            } else {
                assert!(report.compaction_failures.is_empty());
            }
            assert!(read_file(&january, from, to).unwrap().is_empty());
            assert_eq!(read_file(&february, from, to).unwrap().len(), 1);
            verify_archive(&archive, from, to).unwrap();
        }
    }

    #[test]
    fn source_change_blocks_removal() {
        let root = fixture();
        let settings = Settings::default();
        let mut store = Store::new(root.join("data")).unwrap();
        store
            .append(Activity::new(1000, 5000, "Code", "first", "", "", "active"))
            .unwrap();
        let archive = export(&root.join("data"), &settings, 0, 10000, &root).unwrap();
        store
            .append(Activity::new(
                5000, 7000, "Code", "second", "", "", "active",
            ))
            .unwrap();
        store.reset();
        assert!(remove_range(&root.join("data"), &settings, 0, 10000, &archive).is_err());
        assert_eq!(
            read(&root.join("data"), &settings, 0, 10000, false)
                .rows
                .iter()
                .map(Activity::seconds)
                .sum::<f64>(),
            6.
        );
    }
    #[test]
    fn missing_or_corrupt_data_cannot_remove_history() {
        let root = fixture();
        let settings = Settings::default();
        let mut store = Store::new(root.join("data")).unwrap();
        store
            .append(Activity::new(1000, 5000, "Code", "first", "", "", "active"))
            .unwrap();
        store.reset();
        assert!(
            remove_range(
                &root.join("data"),
                &settings,
                0,
                10000,
                &root.join("missing")
            )
            .is_err()
        );
        fs::write(root.join("data/bad.sqlite"), "broken").unwrap();
        assert!(export(&root.join("data"), &settings, 0, 10000, &root).is_err());
    }
    #[test]
    fn old_history_and_unicode_round_trip() {
        let root = fixture();
        let settings = Settings::default();
        let t = Utc
            .with_ymd_and_hms(2001, 1, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        let mut store = Store::new(root.join("data")).unwrap();
        store
            .append(Activity::new(
                t,
                t + 5000,
                "Code",
                "Čitanje, Zagreb\n=not a formula",
                "",
                "",
                "active",
            ))
            .unwrap();
        drop(store);
        let archive = export(&root.join("data"), &settings, t, t + 5000, &root).unwrap();
        let row = read_file(&archive.join("activity.sqlite"), t, t + 5000).unwrap();
        assert_eq!(row[0].title.as_ref(), "Čitanje, Zagreb\n=not a formula");
    }
    #[test]
    fn full_range_removal_and_restart_can_record_again() {
        let root = fixture();
        let settings = Settings::default();
        let mut store = Store::new(root.join("data")).unwrap();
        store
            .append(Activity::new(1000, 5000, "Code", "", "", "", "active"))
            .unwrap();
        store.reset();
        let archive = export(&root.join("data"), &settings, 0, 10000, &root).unwrap();
        remove_range(&root.join("data"), &settings, 0, 10000, &archive).unwrap();
        assert!(
            read(&root.join("data"), &settings, 0, 10000, false)
                .rows
                .is_empty()
        );
        store
            .append(Activity::new(10000, 12000, "Code", "", "", "", "active"))
            .unwrap();
        assert_eq!(
            read(&root.join("data"), &settings, 0, 20000, false)
                .rows
                .len(),
            1
        );
    }
}
