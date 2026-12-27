use crate::native::{self, Handle};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, time::Duration};

#[cfg(windows)]
#[path = "collector_windows.rs"]
mod platform;
#[cfg(windows)]
#[allow(unused_imports)]
pub use platform::run;

#[cfg(not(windows))]
pub fn run(_: Option<std::path::PathBuf>, _: Option<Duration>) -> Result<()> {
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
const MANUAL: &str = "control.json";
const LEASE: &str = "archive-pause.json";

#[derive(Serialize, Deserialize)]
struct PauseLease {
    until_ms: i64,
}

#[derive(Default)]
pub struct PauseState {
    pub manual: bool,
    lease_until_ms: Option<i64>,
    error: Option<String>,
}

impl PauseState {
    pub fn active(&self) -> bool {
        self.manual || self.lease_until_ms.is_some() || self.error.is_some()
    }
}

fn read_optional<T: serde::de::DeserializeOwned>(root: &Path, name: &str) -> Result<Option<T>> {
    match fs::read(root.join(name)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("Invalid {name}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Cannot read {name}")),
    }
}

pub fn pause_state(root: &Path) -> PauseState {
    match (
        read_optional::<Control>(root, MANUAL),
        read_optional::<PauseLease>(root, LEASE),
    ) {
        (Ok(control), Ok(lease)) => PauseState {
            manual: control.is_some_and(|c| c.active()),
            lease_until_ms: lease
                .map(|l| l.until_ms)
                .filter(|&t| chrono::Utc::now().timestamp_millis() < t),
            error: None,
        },
        (Err(e), _) | (_, Err(e)) => PauseState {
            error: Some(format!("Tracking suspended. {e:#}")),
            ..Default::default()
        },
    }
}

fn write_control(root: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let new = root.join(format!("{name}.new"));
    fs::write(&new, serde_json::to_vec(value)?).with_context(|| format!("Cannot write {name}"))?;
    fs::rename(new, root.join(name)).with_context(|| format!("Cannot replace {name}"))?;
    Ok(())
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Health {
    pub last_sample_utc: String,
    pub lease_until_ms: Option<i64>,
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
    write_control(root, MANUAL, value)
}
pub fn status(root: &Path) -> (Health, PauseState) {
    let mut health = health(root);
    let pause = pause_state(root);
    if let Some(error) = &pause.error {
        health.status = "Tracking suspended".into();
        health.error.clone_from(error);
        health.app.clear();
        health.domain.clear();
    }
    (health, pause)
}

/// Keep the outcome of a completed operation even if releasing its pause fails.
pub fn with_pause<T>(
    root: &Path,
    operation: impl FnOnce() -> Result<T>,
) -> Result<(T, Result<()>)> {
    let _lock = operation_lock(root)?;
    if !native::TRACKING_AVAILABLE {
        return Ok((operation()?, Ok(())));
    }
    let requested = chrono::Utc::now();
    let lease = PauseLease {
        until_ms: requested.timestamp_millis() + 120_000,
    };
    write_control(root, LEASE, &lease)?;
    let result = lease
        .wait_for_pause(root, requested)
        .and_then(|()| operation());
    let release = fs::remove_file(root.join(LEASE))
        .context("Could not release the archive pause. It expires automatically");
    match (result, release) {
        (Ok(value), release) => Ok((value, release)),
        (Err(e), Ok(())) => Err(e),
        (Err(e), Err(release)) => Err(e.context(format!("{release:#}"))),
    }
}

pub fn remove_with_pause(
    root: &Path,
    settings: &crate::model::Settings,
    from: i64,
    to: i64,
    archive: &Path,
) -> Result<crate::store::RemovalReport> {
    let (report, release) = with_pause(root, || {
        crate::store::remove_range(&root.join("data"), settings, from, to, archive)
    })?;
    match release {
        Ok(()) => Ok(report),
        Err(error) => Err(error.context(report)),
    }
}

impl PauseLease {
    fn wait_for_pause(&self, root: &Path, requested: chrono::DateTime<chrono::Utc>) -> Result<()> {
        for _ in 0..70 {
            if let Some(error) = pause_state(root).error {
                bail!(error)
            }
            let health = health(root);
            if health.status == "Paused"
                && health.lease_until_ms == Some(self.until_ms)
                && chrono::DateTime::parse_from_rfc3339(&health.last_sample_utc)
                    .is_ok_and(|sample| sample >= requested)
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        bail!("The collector did not acknowledge pause. Source data was preserved")
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn acknowledge_lease(root: &Path) -> std::thread::JoinHandle<()> {
        let root = root.to_owned();
        std::thread::spawn(move || {
            for _ in 0..100 {
                if let Some(until) = pause_state(&root).lease_until_ms {
                    std::thread::sleep(Duration::from_millis(250));
                    let status = Health {
                        status: "Paused".into(),
                        lease_until_ms: Some(until),
                        last_sample_utc: chrono::Utc::now().to_rfc3339(),
                        ..Default::default()
                    };
                    fs::write(
                        root.join("health.json"),
                        serde_json::to_vec(&status).unwrap(),
                    )
                    .unwrap();
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("No archive lease requested");
        })
    }

    #[test]
    fn manual_pause_survives_an_expired_archive_lease() {
        let root = std::env::temp_dir().join(format!("daymark-pause-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        write_control(
            &root,
            MANUAL,
            &Control {
                paused: true,
                until_ms: None,
            },
        )
        .unwrap();
        let original = fs::read(root.join(MANUAL)).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let ack = acknowledge_lease(&root);
            let (handle, release) = with_pause(&root, || {
                assert_eq!(fs::read(root.join(MANUAL))?, original);
                // Deny deletion while the operation finishes.
                Ok(fs::OpenOptions::new()
                    .read(true)
                    .share_mode(1)
                    .open(root.join(LEASE))?)
            })
            .unwrap();
            assert!(release.is_err());
            drop(handle);
            ack.join().unwrap();
        }
        // Leave the expired operation record on disk, as after a crash.
        write_control(&root, LEASE, &PauseLease { until_ms: 0 }).unwrap();
        let pause = pause_state(&root);
        assert!(pause.active() && pause.manual);
        assert_eq!(pause.lease_until_ms, None);
        assert_eq!(fs::read(root.join(MANUAL)).unwrap(), original);
    }

    #[test]
    fn invalid_or_unreadable_control_suspends_tracking_until_repaired() {
        let root = std::env::temp_dir().join(format!("daymark-pause-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        assert!(!pause_state(&root).active());
        fs::write(root.join(MANUAL), b"{").unwrap();
        let (health, pause) = status(&root);
        assert!(pause.active());
        assert!(health.error.contains(MANUAL));
        write_control(&root, MANUAL, &Control::default()).unwrap();
        assert!(!pause_state(&root).active());
        fs::create_dir(root.join(LEASE)).unwrap();
        let (health, pause) = status(&root);
        assert!(pause.active());
        assert!(health.error.contains(LEASE));
    }

    #[cfg(windows)]
    #[test]
    fn stale_pause_heartbeat_cannot_acknowledge_a_new_lease() {
        let root = std::env::temp_dir().join(format!(
            "daymark-lease-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&root).unwrap();
        let status = Health {
            status: "Paused".into(),
            last_sample_utc: "2000-01-01T00:00:00Z".into(),
            ..Default::default()
        };
        fs::write(
            root.join("health.json"),
            serde_json::to_vec(&status).unwrap(),
        )
        .unwrap();
        let ack = acknowledge_lease(&root);
        let start = std::time::Instant::now();
        let ((), release) = with_pause(&root, || {
            assert!(start.elapsed() >= Duration::from_millis(250));
            assert!(pause_state(&root).active());
            assert!(!root.join(MANUAL).exists());
            Ok(())
        })
        .unwrap();
        release.unwrap();
        assert!(!pause_state(&root).active());
        ack.join().unwrap();
    }
}
