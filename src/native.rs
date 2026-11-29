use crate::model::Activity;
use anyhow::Result;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{StationsAndDesktops::*, SystemInformation::GetTickCount, Threading::*},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
pub struct Handle(pub HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
pub fn named_mutex(name: &str) -> Option<Handle> {
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, wide(name).as_ptr());
        if h.is_null() {
            return None;
        }
        let owned = Handle(h);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            None
        } else {
            Some(owned)
        }
    }
}
pub fn collector_running() -> bool {
    unsafe {
        let h = OpenMutexW(0x100000, 0, wide("Local\\Daymark-Rust-Collector").as_ptr());
        if h.is_null() {
            false
        } else {
            CloseHandle(h);
            true
        }
    }
}
pub fn signal_quit() {
    unsafe {
        for name in ["Local\\Daymark-Rust-Quit", "Local\\Daymark-Rust-UI-Quit"] {
            let h = OpenEventW(EVENT_MODIFY_STATE, 0, wide(name).as_ptr());
            if !h.is_null() {
                SetEvent(h);
                CloseHandle(h);
            }
        }
    }
}
pub fn signal_ui_quit() {
    unsafe {
        let h = OpenEventW(
            EVENT_MODIFY_STATE,
            0,
            wide("Local\\Daymark-Rust-UI-Quit").as_ptr(),
        );
        if !h.is_null() {
            SetEvent(h);
            CloseHandle(h);
        }
    }
}
pub fn ensure_collector() -> Result<()> {
    if !collector_running() {
        let exe = std::env::current_exe()?;
        std::process::Command::new(exe.parent().unwrap().join("daymark-collector.exe"))
            .arg("--background")
            .spawn()?;
    }
    Ok(())
}
pub fn launch_ui() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe.parent().unwrap().join("Daymark.exe"))
            .arg("--ui")
            .spawn();
    }
}
pub fn ui_quit_event() -> Handle {
    unsafe {
        Handle(CreateEventW(
            std::ptr::null(),
            1,
            0,
            wide("Local\\Daymark-Rust-UI-Quit").as_ptr(),
        ))
    }
}
pub fn signalled(handle: &Handle) -> bool {
    unsafe { WaitForSingleObject(handle.0, 0) == WAIT_OBJECT_0 }
}
pub fn show_existing_ui() {
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), wide("Daymark").as_ptr());
        if !hwnd.is_null() {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}
pub fn open_folder(path: &std::path::Path) {
    let fp = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Voidstar/FilePilot/FPilot.exe");
    let _ = std::process::Command::new(if fp.exists() {
        fp
    } else {
        PathBuf::from("explorer.exe")
    })
    .arg(path)
    .spawn();
}
pub fn downloads() -> PathBuf {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let value = p.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(p.0 as *const _));
            if let Some(path) = value {
                return path;
            }
        }
    }
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Downloads")
}
pub fn startup_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Microsoft/Windows/Start Menu/Programs/Startup/Daymark.lnk")
}
pub fn startup_enabled() -> bool {
    startup_path().exists()
}
pub fn shortcut(path: &std::path::Path, args: &str) -> Result<()> {
    use windows::{
        Win32::{
            System::Com::*,
            UI::Shell::{IShellLinkW, ShellLink},
        },
        core::{Interface, PCWSTR},
    };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let exe = std::env::current_exe()?;
        link.SetPath(PCWSTR(wide(&exe.to_string_lossy()).as_ptr()))?;
        link.SetArguments(PCWSTR(wide(args).as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(
            wide(&exe.parent().unwrap().to_string_lossy()).as_ptr(),
        ))?;
        link.SetIconLocation(PCWSTR(wide(&exe.to_string_lossy()).as_ptr()), 0)?;
        link.SetDescription(PCWSTR(wide("Daymark local activity tracker").as_ptr()))?;
        let persist: IPersistFile = link.cast()?;
        persist.Save(PCWSTR(wide(&path.to_string_lossy()).as_ptr()), true)?;
    }
    Ok(())
}
pub fn set_startup(enabled: bool) -> Result<()> {
    if enabled {
        shortcut(&startup_path(), "--background")
    } else {
        let path = startup_path();
        if path.exists() {
            std::fs::rename(
                path,
                crate::model::Settings::root().join(format!(
                    "disabled-startup-{}.lnk",
                    chrono::Utc::now().timestamp_millis()
                )),
            )?
        }
        Ok(())
    }
}
pub fn install_shortcuts() -> Result<()> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Desktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)?;
        let desktop = PathBuf::from(p.to_string()?);
        CoTaskMemFree(Some(p.0 as *const _));
        shortcut(&desktop.join("Daymark.lnk"), "--ui")?;
    }
    let programs = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Microsoft/Windows/Start Menu/Programs");
    shortcut(&programs.join("Daymark.lnk"), "--ui")?;
    set_startup(true)
}
pub fn idle_seconds() -> f64 {
    unsafe {
        let mut input = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut input) != 0 {
            (GetTickCount().wrapping_sub(input.dwTime)) as f64 / 1000.
        } else {
            0.
        }
    }
}
pub fn locked() -> bool {
    unsafe {
        let h = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
        if h.is_null() {
            true
        } else {
            CloseDesktop(h);
            false
        }
    }
}
pub fn foreground_key() -> (isize, u32, String) {
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let mut text = [0u16; 2048];
        let count = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
        (hwnd as isize, pid, String::from_utf16_lossy(&text[..count]))
    }
}
pub struct ForegroundCache {
    items: VecDeque<(u32, String, String)>,
}
impl ForegroundCache {
    pub fn new() -> Self {
        Self {
            items: VecDeque::new(),
        }
    }
    pub fn activity(&mut self, pid: u32, title: &str, start: i64, end: i64) -> Activity {
        if let Some(i) = self.items.iter().position(|(p, _, _)| *p == pid) {
            let info = self.items.remove(i).unwrap();
            let a = Activity::new(start, end, &info.1, title, "", &info.2, "active");
            self.items.push_front(info);
            return a;
        }
        let mut path = String::new();
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !process.is_null() {
                let mut buffer = [0u16; 32768];
                let mut length = buffer.len() as u32;
                if QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) != 0 {
                    path = String::from_utf16_lossy(&buffer[..length as usize])
                }
                CloseHandle(process);
            }
        }
        let app = PathBuf::from(&path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("Process {pid}"));
        let a = Activity::new(start, end, &app, title, "", &path, "active");
        self.items.push_front((pid, app, path));
        if self.items.len() > 64 {
            self.items.pop_back();
        }
        a
    }
}
pub fn parse_domain(value: &str) -> String {
    parse_address(value, false).0
}
fn parse_address(value: &str, youtube: bool) -> (String, Option<String>) {
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return Default::default();
    }
    let text = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    let Ok(url) = url::Url::parse(&text) else {
        return Default::default();
    };
    if !["http", "https"].contains(&url.scheme()) {
        return Default::default();
    }
    let host = url.host_str().unwrap_or("").trim_end_matches('.');
    if !host.contains('.') {
        return Default::default();
    }
    let domain = host
        .strip_prefix("www.")
        .unwrap_or(host)
        .to_ascii_lowercase();
    let video_id = (youtube
        && url.scheme() == "https"
        && host == "www.youtube.com"
        && url.path() == "/watch"
        && url.port().is_none())
    .then(|| {
        url.query_pairs()
            .find(|(key, value)| key == "v" && crate::youtube::token(value, 11))
            .map(|(_, value)| value.into_owned())
    })
    .flatten();
    (domain, video_id)
}
struct BrowserResult {
    hwnd: isize,
    title: String,
    domain: String,
    video_id: Option<String>,
    read_video: bool,
    read_at: Instant,
}
pub struct BrowserReader {
    send: SyncSender<(isize, String, bool)>,
    recv: Receiver<BrowserResult>,
    pending: bool,
    pending_at: Instant,
    cached: Option<(BrowserResult, Instant)>,
    pub status: String,
}
impl BrowserReader {
    pub fn new() -> Self {
        let (send, requests) = mpsc::sync_channel::<(isize, String, bool)>(1);
        let (results, recv) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("Daymark address reader".into())
            .spawn(move || {
                use windows::{
                    Win32::{
                        Foundation::HWND,
                        System::{Com::*, Variant::VARIANT},
                        UI::Accessibility::*,
                    },
                    core::Interface,
                };
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    let automation: windows::core::Result<IUIAutomation> =
                        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER);
                    while let Ok((hwnd, title, read_video)) = requests.recv() {
                        let read_at = Instant::now();
                        let (domain, video_id) =
                            (|| -> windows::core::Result<(String, Option<String>)> {
                                let ui = automation.as_ref().map_err(Clone::clone)?;
                                let root = ui.ElementFromHandle(HWND(hwnd as *mut _))?;
                                let mut conditions = Vec::new();
                                for (property, text) in [
                                    (UIA_AutomationIdPropertyId, "addressEditBox"),
                                    (UIA_AutomationIdPropertyId, "urlbar-input"),
                                    (UIA_NamePropertyId, "Address and search bar"),
                                    (UIA_NamePropertyId, "Search or enter web address"),
                                    (UIA_NamePropertyId, "Address bar"),
                                ] {
                                    conditions.push(
                                        ui.CreatePropertyCondition(property, &VARIANT::from(text))?,
                                    )
                                }
                                let mut condition = conditions.remove(0);
                                for other in conditions {
                                    condition = ui.CreateOrCondition(&condition, &other)?
                                }
                                let address = root.FindFirst(TreeScope_Descendants, &condition)?;
                                let pattern: IUIAutomationValuePattern =
                                    address.GetCurrentPattern(UIA_ValuePatternId)?.cast()?;
                                Ok(parse_address(
                                    &pattern.CurrentValue()?.to_string(),
                                    read_video,
                                ))
                            })()
                            .unwrap_or_default();
                        let _ = results.send(BrowserResult {
                            hwnd,
                            title,
                            domain,
                            video_id,
                            read_video,
                            read_at,
                        });
                    }
                    CoUninitialize();
                }
            })
            .expect("start bounded address-reader thread");
        Self {
            send,
            recv,
            pending: false,
            pending_at: Instant::now(),
            cached: None,
            status: "Waiting for a browser".into(),
        }
    }
    pub fn read(&mut self, hwnd: isize, title: &str, read_video: bool) -> (String, Option<String>) {
        if let Ok(result) = self.recv.try_recv() {
            self.pending = false;
            self.status = if result.domain.is_empty() {
                "Domain unavailable; tracking browser app"
            } else {
                "Address bar available"
            }
            .into();
            self.cached = Some((result, Instant::now()));
        }
        let valid = self.cached.as_ref().filter(|(r, at)| {
            r.hwnd == hwnd && r.title == title && at.elapsed() < Duration::from_secs(6)
        });
        let found = valid
            .map(|(r, _)| {
                (
                    r.domain.clone(),
                    (read_video && r.read_at.elapsed() < Duration::from_millis(2900))
                        .then(|| r.video_id.clone())
                        .flatten(),
                )
            })
            .unwrap_or_default();
        let fresh = valid.is_some_and(|(r, at)| {
            r.read_video == read_video
                && at.elapsed()
                    < if read_video {
                        Duration::from_millis(900)
                    } else {
                        Duration::from_secs(5)
                    }
        });
        if !self.pending
            && !fresh
            && self
                .send
                .try_send((hwnd, title.to_owned(), read_video))
                .is_ok()
        {
            self.pending = true;
            self.pending_at = Instant::now()
        }
        if self.pending && self.pending_at.elapsed() > Duration::from_secs(3) {
            self.status = "Address provider unavailable; tracking browser app".into()
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn domains_only() {
        assert_eq!(
            parse_domain("https://www.chatgpt.com/c/private?secret=value"),
            "chatgpt.com"
        );
        assert_eq!(
            parse_domain("https://foo.www.example.com/path"),
            "foo.www.example.com"
        );
        assert_eq!(parse_domain("my search"), "");
        assert_eq!(parse_domain("file:///C:/private"), "");
    }

    #[test]
    fn youtube_matching_is_opt_in_and_limited_to_watch_addresses() {
        let watch = "https://www.youtube.com/watch?v=abcdefghijk&list=private";
        assert_eq!(parse_address(watch, false), ("youtube.com".into(), None));
        assert_eq!(
            parse_address(watch, true),
            ("youtube.com".into(), Some("abcdefghijk".into()))
        );
        for other in [
            "https://example.com/watch?v=abcdefghijk",
            "https://www.youtube.com/?v=abcdefghijk",
            "https://www.youtube.com/watch?v=not-a-valid-id",
        ] {
            assert!(parse_address(other, true).1.is_none());
        }
    }
}
