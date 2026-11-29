#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod analysis;
#[cfg(windows)]
mod background;
mod benchmark;
#[allow(dead_code)]
mod collector;
mod database;
#[allow(dead_code)]
mod model; // Backend entry points are also built into the separate collector.
#[allow(dead_code)]
mod native;
mod render;
#[allow(dead_code)]
mod store;
mod ui;
mod workspace;
#[allow(dead_code)]
mod youtube;

fn main() {
    if let Err(error) = run() {
        let message = format!("{error:#}");
        let _ = std::fs::write(model::Settings::root().join("last-error.txt"), &message);
        eprintln!("{message}");
        if !std::env::args().any(|s| s.starts_with("--")) {
            rfd::MessageDialog::new()
                .set_title("Daymark")
                .set_description(&message)
                .show();
        }
        std::process::exit(1);
    }
}
fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--scroll-review") {
        let report = render::scroll_review(Some(std::path::Path::new(
            args.get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("review directory required"))?,
        )))?;
        anyhow::ensure!(
            report["passed"] == true,
            "Scroll replay failed; see scroll-review.json"
        );
        return Ok(());
    }
    if args.iter().any(|a| a == "--quit") {
        native::signal_quit();
        return Ok(());
    }
    if args.iter().any(|a| a == "--install-shortcuts") {
        return native::install_shortcuts();
    }
    if let Some(i) = args.iter().position(|a| a == "--benchmark") {
        return benchmark::run(std::path::Path::new(
            args.get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("benchmark output required"))?,
        ));
    }
    if let Some(i) = args
        .iter()
        .position(|a| a == "--native-smoke" || a == "--native-lifecycle")
    {
        return ui::native_smoke(std::path::Path::new(
            args.get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("smoke report path required"))?,
        ));
    }
    if let Some(i) = args.iter().position(|a| a == "--workspace-review") {
        return render::workspace_review(std::path::Path::new(
            args.get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("workspace review directory required"))?,
        ));
    }
    if args.iter().any(|a| a == "--render-review") {
        let i = args.iter().position(|a| a == "--render-review").unwrap();
        return render::review(std::path::Path::new(
            args.get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("review output directory required"))?,
        ));
    }
    if args.iter().any(|a| a == "--background") {
        anyhow::ensure!(
            native::TRACKING_AVAILABLE,
            "Live activity capture is available on Windows only"
        );
        return native::ensure_collector();
    }
    if let Some(i) = args.iter().position(|a| a == "--collector-probe") {
        anyhow::ensure!(
            native::TRACKING_AVAILABLE,
            "Collector probes are available on Windows only"
        );
        let root = std::path::PathBuf::from(
            args.get(i + 1)
                .ok_or_else(|| anyhow::anyhow!("probe directory required"))?,
        );
        let status = std::process::Command::new(
            std::env::current_exe()?
                .parent()
                .unwrap()
                .join("daymark-collector.exe"),
        )
        .arg("--collector-probe")
        .arg(root)
        .status()?;
        if !status.success() {
            anyhow::bail!("Collector probe failed")
        };
        return Ok(());
    }
    ui::run()
}
