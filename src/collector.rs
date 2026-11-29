use crate::native::{self, Handle};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(windows)]
#[path = "collector_windows.rs"]
mod platform;
#[cfg(windows)]
#[allow(unused_imports)]
pub use platform::run;

#[cfg(not(windows))]
pub fn run(_: Option<PathBuf>, _: Option<Duration>) -> Result<()> {
    bail!(
        "The live activity collector is available on Windows only. Use daymark or daymark-cli to open reports."
    )
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Control {
    pub paused: bool,
    #[serde(default)]
    pub until_ms: Option<i64>,
}
impl Control {
    pub fn active(&self) -> bool {
        self.paused
            && self
                .until_ms
                .is_none_or(|t| chrono::Utc::now().timestamp_millis() < t)
    }
}
pub fn control(root: &Path) -> Control {
    fs::read(root.join("control.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub fn write_control(root: &Path, c: &Control) -> Result<()> {
    fs::create_dir_all(root)?;
    let new = root.join("control.json.new");
    fs::write(&new, serde_json::to_vec(c)?)?;
    fs::rename(new, root.join("control.json"))?;
    Ok(())
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Health {
    pub last_sample_utc: String,
    pub status: String,
    pub error: String,
    pub process_id: u32,
    pub version: String,
    pub app: String,
    pub domain: String,
    pub browser_status: String,
}
pub fn health(root: &Path) -> Health {
    if !native::TRACKING_AVAILABLE {
        return Health {
            status: "Reports only".into(),
            ..Default::default()
        };
    }
    fs::read(root.join("health.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub struct PauseLease {
    root: PathBuf,
    previous: Control,
    _lock: Handle,
}
#[cfg(windows)]
fn operation_lock(root: &Path) -> Result<Handle> {
    use sha2::{Digest, Sha256};
    fs::create_dir_all(root)?;
    let root = root.canonicalize()?.to_string_lossy().to_lowercase();
    let key = format!("{:x}", Sha256::digest(root.as_bytes()));
    native::named_mutex(&format!(r"Local\Daymark-Archive-{key}")).ok_or_else(|| {
        anyhow::anyhow!("A Daymark archive or tracking operation is already running")
    })
}
#[cfg(not(windows))]
fn operation_lock(root: &Path) -> Result<Handle> {
    fs::create_dir_all(root)?;
    native::lock(&root.join("archive-operation.lock"))
        .ok_or_else(|| anyhow::anyhow!("A Daymark archive operation is already running"))
}
pub fn set_tracking_control(root: &Path, value: &Control) -> Result<()> {
    if !native::TRACKING_AVAILABLE {
        bail!("Live collection is available on Windows only");
    }
    let _lock = operation_lock(root)?;
    write_control(root, value)
}
impl PauseLease {
    pub fn acquire(root: &Path) -> Result<Self> {
        let lock = operation_lock(root)?;
        let requested = chrono::Utc::now();
        let previous = control(root);
        let lease = Self {
            root: root.to_owned(),
            previous,
            _lock: lock,
        };
        if !native::TRACKING_AVAILABLE {
            return Ok(lease);
        }
        write_control(
            root,
            &Control {
                paused: true,
                until_ms: Some(chrono::Utc::now().timestamp_millis() + 120_000),
            },
        )?;
        for _ in 0..70 {
            let health = health(root);
            if health.status == "Paused"
                && chrono::DateTime::parse_from_rfc3339(&health.last_sample_utc)
                    .is_ok_and(|sample| sample >= requested)
            {
                return Ok(lease);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        bail!("The collector did not acknowledge pause; source data was preserved")
    }
}
impl Drop for PauseLease {
    fn drop(&mut self) {
        if native::TRACKING_AVAILABLE {
            let _ = write_control(&self.root, &self.previous);
        }
    }
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::Instant;
    #[test]
    fn stale_pause_heartbeat_cannot_acknowledge_a_new_lease() {
        let root = PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join("agent-files/trash")
            .join(format!(
                "daymark-lease-test-{}",
                uuid::Uuid::new_v4().simple()
            ));
        fs::create_dir_all(&root).unwrap();
        let mut status = Health {
            status: "Paused".into(),
            last_sample_utc: "2000-01-01T00:00:00Z".into(),
            ..Default::default()
        };
        fs::write(
            root.join("health.json"),
            serde_json::to_vec(&status).unwrap(),
        )
        .unwrap();
        let worker_root = root.clone();
        let ack = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            status.last_sample_utc = chrono::Utc::now().to_rfc3339();
            fs::write(
                worker_root.join("health.json"),
                serde_json::to_vec(&status).unwrap(),
            )
            .unwrap();
        });
        let start = Instant::now();
        let lease = PauseLease::acquire(&root).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(250));
        assert!(control(&root).active());
        drop(lease);
        assert!(!control(&root).active());
        ack.join().unwrap();
    }
}
