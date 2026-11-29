#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![allow(dead_code)] // The same small backend modules are shared with the reporting binary.
#[cfg(windows)]
#[path = "../background.rs"]
mod background;
#[path = "../collector.rs"]
mod collector;
#[path = "../model.rs"]
mod model;
#[path = "../native.rs"]
mod native;
#[path = "../store.rs"]
mod store;
#[path = "../youtube.rs"]
mod youtube;
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = if let Some(i) = args.iter().position(|a| a == "--collector-probe") {
        args.get(i + 1)
            .ok_or_else(|| anyhow::anyhow!("Probe directory required"))
            .and_then(|p| {
                let root = std::path::PathBuf::from(p);
                std::fs::create_dir_all(&root)?;
                if root
                    .canonicalize()?
                    .starts_with(model::Settings::root().canonicalize()?)
                {
                    anyhow::bail!("A probe may not use real Daymark data")
                }
                collector::run(Some(root), Some(std::time::Duration::from_secs(60)))
            })
    } else {
        collector::run(None, None)
    };
    if let Err(error) = result {
        let root = model::Settings::root();
        let _ = std::fs::write(root.join("last-collector-error.txt"), format!("{error:#}"));
        std::process::exit(1)
    }
}
