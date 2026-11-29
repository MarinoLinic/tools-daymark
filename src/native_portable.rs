use anyhow::{Result, bail};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub const TRACKING_AVAILABLE: bool = false;

pub struct Handle {
    _lock: Option<File>,
    watch: Option<SystemTime>,
}

pub fn lock(path: &Path) -> Option<Handle> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .ok()?;
    file.try_lock().ok()?;
    Some(Handle {
        _lock: Some(file),
        watch: None,
    })
}

pub fn named_mutex(name: &str) -> Option<Handle> {
    let root = crate::model::Settings::root();
    fs::create_dir_all(&root).ok()?;
    let suffix = name.rsplit('\\').next()?;
    if !suffix
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    lock(&root.join(format!("{suffix}.lock")))
}

fn quit_marker() -> PathBuf {
    crate::model::Settings::root().join("viewer.quit")
}

pub fn signal_ui_quit() {
    let path = quit_marker();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, []);
}

pub fn signal_quit() {
    signal_ui_quit();
}

pub fn ui_quit_event() -> Handle {
    Handle {
        _lock: None,
        watch: Some(SystemTime::now()),
    }
}

pub fn signalled(handle: &Handle) -> bool {
    handle.watch.is_some_and(|start| {
        fs::metadata(quit_marker())
            .and_then(|entry| entry.modified())
            .is_ok_and(|at| at > start)
    })
}

pub fn show_existing_ui() {}
pub fn ensure_collector() -> Result<()> {
    Ok(())
}
pub fn startup_enabled() -> bool {
    false
}
pub fn set_startup(_: bool) -> Result<()> {
    bail!("Startup registration is available on Windows only")
}
pub fn install_shortcuts() -> Result<()> {
    bail!("Launch this source checkout with cargo run --bin daymark")
}

pub fn downloads() -> PathBuf {
    std::env::home_dir()
        .map(|home| home.join("Downloads"))
        .unwrap_or_else(crate::model::Settings::root)
}

pub fn open_folder(path: &Path) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Ok(mut child) = std::process::Command::new(opener).arg(path).spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}
