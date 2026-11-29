use crate::{
    analysis::{CHARTS, Snapshot, UsageTree},
    model::{Activity, CATEGORIES, Rule, Settings},
    store,
};
use anyhow::Result;
use chrono::{TimeZone, Utc};
use std::{path::Path, sync::Arc, time::Instant};

pub fn run(output: &Path) -> Result<()> {
    let root = output
        .parent()
        .unwrap()
        .join(format!("benchmark-data-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&root)?;
    let data = root.join("data");
    let start = Utc
        .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
        .unwrap()
        .timestamp_millis();
    let mut s = store::Store::new(data.clone())?;
    s.append(Activity::new(
        start,
        start + 2000,
        "Fictional app 0",
        "file 0 - Project - Fictional app 0",
        "fictional.example",
        "C:\\Fictional\\app.exe",
        "active",
    ))?;
    drop(s);
    let generated = Instant::now();
    let mut c = rusqlite::Connection::open(data.join("2026-01.sqlite"))?;
    let tx = c.transaction()?;
    {
        let mut statement=tx.prepare("INSERT INTO activity VALUES(?1,?2,?3,?4,?5,'fictional.example','C:\\Fictional\\app.exe','active')")?;
        for i in 1..100_000i64 {
            let app = format!("Fictional app {}", i % 10);
            let title = format!("file {} - Project - {app}", i % 1024);
            statement.execute(rusqlite::params![
                format!("benchmark-{i}"),
                start + i * 2000,
                start + (i + 1) * 2000,
                app,
                title
            ])?;
        }
    }
    tx.commit()?;
    drop(c);
    let generation_ms = generated.elapsed().as_secs_f64() * 1000.;
    let mut settings = Settings::default();
    for (i, category) in CATEGORIES.iter().enumerate() {
        settings.rules.push(Rule {
            kind: "App".into(),
            pattern: format!("Fictional app {i}"),
            title_domain: String::new(),
            category: (*category).into(),
            keep_active: false,
            exclude: false,
        });
    }
    let at = Instant::now();
    let result = store::read(&data, &settings, start, start + 200_000_000, false);
    anyhow::ensure!(result.warnings.is_empty());
    let rows: Vec<_> = result.rows.into_iter().map(Arc::new).collect();
    anyhow::ensure!(rows.len() == 100_000);
    let read_ms = at.elapsed().as_secs_f64() * 1000.;
    let from = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let to = chrono::NaiveDate::from_ymd_opt(2026, 1, 4).unwrap();
    let at = Instant::now();
    let snapshot = Snapshot::new(&rows, &settings, from, to, false, "All categories", "");
    for (kind, _) in CHARTS {
        anyhow::ensure!(
            (snapshot
                .buckets(kind)
                .iter()
                .map(|b| b.seconds())
                .sum::<f64>()
                - 200_000.)
                .abs()
                < 0.001
        );
    }
    let charts_ms = at.elapsed().as_secs_f64() * 1000.;
    let at = Instant::now();
    let tree = UsageTree::build(&snapshot, "Apps", "");
    anyhow::ensure!(tree.nodes[0].seconds == 200_000.);
    for node in &tree.nodes {
        if !node.children.is_empty() {
            anyhow::ensure!(
                (node
                    .children
                    .iter()
                    .map(|i| tree.nodes[*i].seconds)
                    .sum::<f64>()
                    - node.seconds)
                    .abs()
                    < 0.001
            );
        }
    }
    let tree_ms = at.elapsed().as_secs_f64() * 1000.;
    let at = Instant::now();
    for _ in 0..100_000 {
        std::hint::black_box(snapshot.total());
        std::hint::black_box(snapshot.buckets(crate::analysis::ChartKind::Hours));
    }
    let cached_lookup_ms = at.elapsed().as_secs_f64() * 1000.;
    let bytes_before = store::disk_size(&data);
    let at = Instant::now();
    let archive = store::export(
        &data,
        &settings,
        start + 86_400_000,
        start + 172_800_000,
        &root,
    )?;
    let export_ms = at.elapsed().as_secs_f64() * 1000.;
    let at = Instant::now();
    store::remove_range(
        &data,
        &settings,
        start + 86_400_000,
        start + 172_800_000,
        &archive,
    )?;
    let remove_ms = at.elapsed().as_secs_f64() * 1000.;
    let bytes_after = store::disk_size(&data);
    anyhow::ensure!(bytes_after < bytes_before);
    settings
        .archive_folders
        .push(archive.to_string_lossy().into());
    let restored = store::read(&data, &settings, start, start + 200_000_000, true);
    anyhow::ensure!(restored.rows.iter().map(Activity::seconds).sum::<f64>() == 200_000.);
    let report = serde_json::json!({"kind":"Fictional, warm-cache validation benchmark", "records":100_000,"generation_ms":generation_ms,"range_read_ms":read_ms,"all_five_charts_ms":charts_ms,"usage_tree_ms":tree_ms,"usage_nodes":tree.nodes.len(),"cached_lookups_100000_ms":cached_lookup_ms,"one_day_export_ms":export_ms,"archive_then_remove_and_compact_ms":remove_ms,"source_bytes_before":bytes_before,"source_bytes_after":bytes_after,"reconnected_seconds":200_000,"fixtures_retained_at":root});
    std::fs::write(output, serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}
