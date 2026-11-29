use crate::{model::Activity, store::Store};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use windows::{
    Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
    },
    Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
};
use windows_future::{AsyncStatus, IAsyncOperation};

#[derive(Default)]
pub struct BackgroundMedia {
    initialized: bool,
    requested: Option<Instant>,
    pending: Option<IAsyncOperation<Manager>>,
    manager: Option<Manager>,
    storage: Option<Store>,
    previous: bool,
}

fn spotify_source(id: &str) -> bool {
    id.eq_ignore_ascii_case("Spotify.exe")
        || id.eq_ignore_ascii_case("Spotify")
        || id
            .to_ascii_lowercase()
            .starts_with("spotifyab.spotifymusic_zpdnekdrzrea0!")
}

impl BackgroundMedia {
    pub fn interrupt(&mut self) {
        self.previous = false;
    }

    fn playing(&mut self) -> bool {
        if !self.initialized {
            if unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }.is_err() {
                return false;
            }
            self.initialized = true;
        }
        if let Some(operation) = &self.pending {
            if operation
                .Status()
                .is_ok_and(|status| status == AsyncStatus::Started)
            {
                if self
                    .requested
                    .is_some_and(|at| at.elapsed() > Duration::from_secs(15))
                {
                    let _ = operation.Cancel();
                    self.pending = None;
                }
                return false;
            }
            self.manager = operation.GetResults().ok();
            self.pending = None;
        }
        if self.manager.is_none()
            && self
                .requested
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
        {
            self.requested = Some(Instant::now());
            self.pending = Manager::RequestAsync().ok();
        }
        let Some(manager) = &self.manager else {
            return false;
        };
        let Ok(sessions) = manager.GetSessions() else {
            self.manager = None;
            return false;
        };
        (0..sessions.Size().unwrap_or_default().min(64)).any(|i| {
            let Ok(session) = sessions.GetAt(i) else {
                return false;
            };
            session
                .SourceAppUserModelId()
                .is_ok_and(|id| spotify_source(&id.to_string_lossy()))
                && session
                    .GetPlaybackInfo()
                    .and_then(|info| info.PlaybackStatus())
                    .is_ok_and(|status| status == Playback::Playing)
        })
    }

    pub fn sample(
        &mut self,
        root: &Path,
        enabled: bool,
        foreground: &str,
        start: i64,
        end: i64,
    ) -> anyhow::Result<()> {
        let playing = enabled && !foreground.eq_ignore_ascii_case("Spotify") && self.playing();
        let confirmed = std::mem::replace(&mut self.previous, playing) && playing;
        if confirmed {
            if self.storage.is_none() {
                self.storage = Some(Store::new(root.join("background-media"))?);
            }
            self.storage
                .as_mut()
                .unwrap()
                .append(Activity::new(start, end, "Spotify", "", "", "", "playback"))?;
        }
        Ok(())
    }
}

impl Drop for BackgroundMedia {
    fn drop(&mut self) {
        if let Some(operation) = self.pending.take() {
            let _ = operation.Cancel();
        }
        self.manager = None;
        if self.initialized {
            unsafe { RoUninitialize() };
        }
    }
}

#[test]
fn media_identity_requires_a_spotify_application() {
    assert!(spotify_source("Spotify.exe"));
    assert!(spotify_source(
        "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"
    ));
    assert!(!spotify_source("Brave"));
    assert!(!spotify_source("Discord.exe"));
    assert!(!spotify_source("SpotifyAB.SpotifyMusic_other!Spotify"));
}
