use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    sync::Arc,
};
#[cfg(windows)]
use windows_sys::Win32::{
    System::DataExchange::COPYDATASTRUCT,
    UI::WindowsAndMessaging::{
        FindWindowW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WM_COPYDATA,
    },
};

pub const ORIGIN: &str = "chrome-extension://jhlhnhfibcfakgbnhpmfpaabnofkliki/";
pub const WINDOW: &str = "Daymark background collector";
pub const MAX_FRAME: usize = 2048;
#[cfg(windows)]
const COPY_TAG: usize = 0x59444d31;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Video {
    pub channel_id: Arc<str>,
    pub channel_name: Arc<str>,
    pub duration_seconds: Option<u32>,
    pub loop_enabled: bool,
    pub restart_observed: bool,
}

impl Video {
    pub fn valid(&self) -> bool {
        self.channel_id.starts_with("UC")
            && token(&self.channel_id, 24)
            && !self.channel_name.trim().is_empty()
            && self.channel_name.len() <= 512
            && !self.channel_name.chars().any(char::is_control)
            && self
                .duration_seconds
                .is_none_or(|s| (1..=604800).contains(&s))
    }
}

pub fn token(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Message {
    Status,
    Clear,
    Video {
        #[serde(rename = "videoId")]
        video_id: String,
        video: Video,
    },
}

impl Message {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_FRAME {
            return None;
        }
        let message = serde_json::from_slice(bytes).ok()?;
        match &message {
            Self::Video { video_id, video } if !token(video_id, 11) || !video.valid() => None,
            _ => Some(message),
        }
    }
}

#[derive(Default)]
pub struct Observation(Option<(isize, String, Arc<Video>)>);

impl Observation {
    pub fn update(&mut self, message: Message, enabled: bool, window: isize) -> isize {
        if !enabled {
            self.clear();
            return 1;
        }
        match message {
            Message::Status => {}
            Message::Clear => self.clear(),
            Message::Video { video_id, video } => {
                self.0 = (window != 0).then(|| (window, video_id, Arc::new(video)))
            }
        }
        2
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn matches_window(&self, window: isize) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(active, _, _)| *active == window)
    }

    pub fn video(&self, window: isize, address_id: Option<&str>) -> Option<Arc<Video>> {
        let (active, video_id, video) = self.0.as_ref()?;
        (*active == window && address_id == Some(video_id.as_str())).then(|| video.clone())
    }
}

/// The COPYDATA buffer belongs to Windows for the duration of this message.
#[cfg(windows)]
pub unsafe fn receive(lparam: isize) -> Option<Message> {
    let data = unsafe { (lparam as *const COPYDATASTRUCT).as_ref()? };
    if data.dwData != COPY_TAG || data.lpData.is_null() || data.cbData as usize > MAX_FRAME {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.lpData.cast(), data.cbData as usize) };
    Message::parse(bytes)
}

#[cfg(windows)]
fn forward(bytes: &[u8]) -> &'static str {
    let class: Vec<u16> = "DaymarkRustCollector".encode_utf16().chain([0]).collect();
    let window: Vec<u16> = WINDOW.encode_utf16().chain([0]).collect();
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), window.as_ptr());
        if hwnd.is_null() {
            return "unavailable";
        }
        let data = COPYDATASTRUCT {
            dwData: COPY_TAG,
            cbData: bytes.len() as u32,
            lpData: bytes.as_ptr().cast_mut().cast(),
        };
        let mut result = 0;
        let ok = SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            0,
            &data as *const _ as isize,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            250,
            &mut result,
        );
        match (ok, result) {
            (0, _) => "unavailable",
            (_, 1) => "disabled",
            (_, 2) => "ready",
            _ => "unavailable",
        }
    }
}

#[cfg(not(windows))]
fn forward(_: &[u8]) -> &'static str {
    "unavailable"
}

/// Chromium launches a one-message host for sendNativeMessage.
pub fn host(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size == 0 || size > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid frame length",
        ));
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    let state = if Message::parse(&bytes).is_some() {
        forward(&bytes)
    } else {
        "invalid"
    };
    let reply = format!(r#"{{"state":"{state}"}}"#);
    output.write_all(&(reply.len() as u32).to_le_bytes())?;
    output.write_all(reply.as_bytes())?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_metadata_requires_exact_video_and_opt_in() {
        let raw = br#"{"type":"video","videoId":"abcdefghijk","video":{"channelId":"UCabcdefghijklmnopqrstuv","channelName":"Fictional creator","durationSeconds":500,"loopEnabled":true,"restartObserved":false}}"#;
        let mut state = Observation::default();
        assert_eq!(state.update(Message::parse(raw).unwrap(), false, 1), 1);
        assert!(state.video(1, Some("abcdefghijk")).is_none());
        assert_eq!(state.update(Message::parse(raw).unwrap(), true, 1), 2);
        assert!(state.video(1, Some("12345678901")).is_none());
        assert!(state.video(1, None).is_none());
        assert!(state.video(2, Some("abcdefghijk")).is_none());
        assert!(state.video(1, Some("abcdefghijk")).unwrap().loop_enabled);
        state.update(Message::Clear, true, 1);
        assert!(state.video(1, Some("abcdefghijk")).is_none());
        assert!(Message::parse(br#"{"type":"video","videoId":"https://example.com"}"#).is_none());
    }
}

#[cfg(any(windows, test))]
pub fn supported_browser(executable: &str) -> bool {
    ["chrome", "msedge", "brave", "chromium"]
        .iter()
        .any(|browser| executable.eq_ignore_ascii_case(browser))
}

#[test]
fn companion_support_matches_the_registered_browser_families() {
    for app in ["Chrome", "MSEDGE", "brave", "chromium"] {
        assert!(supported_browser(app));
    }
    for app in ["firefox", "opera", "youtube", "chrome_helper"] {
        assert!(!supported_browser(app));
    }
}
