use super::{Control, Health, pause_state, set_tracking_control};
use crate::{
    model::{Activity, Settings, active_boundary},
    native::{self, Handle},
    store::Store,
};
use anyhow::{Result, bail};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{LibraryLoader::GetModuleHandleW, RemoteDesktop::*, Threading::*},
    UI::{Shell::*, WindowsAndMessaging::*},
};

struct State {
    root: PathBuf,
    store: Store,
    settings: Settings,
    settings_stamp: Option<SystemTime>,
    last_wall: i64,
    last_tick: Instant,
    previous: Option<Activity>,
    cache: native::ForegroundCache,
    browser: native::BrowserReader,
    youtube: crate::youtube::Observation,
    media: crate::background::BackgroundMedia,
    locked: bool,
    was_paused: bool,
    health: Health,
    heartbeat: Instant,
    quit: Handle,
    started: Instant,
    limit: Option<Duration>,
    samples: u64,
    max_sample_us: u128,
}
impl State {
    fn tick(&mut self) -> Result<()> {
        if unsafe { WaitForSingleObject(self.quit.0, 0) } == WAIT_OBJECT_0
            || self.limit.is_some_and(|l| self.started.elapsed() > l)
        {
            unsafe { PostQuitMessage(0) };
            return Ok(());
        }
        let now = Instant::now();
        let wall = chrono::Utc::now().timestamp_millis();
        let elapsed = now.duration_since(self.last_tick);
        let start = self.last_wall;
        self.last_tick = now;
        self.last_wall = wall;
        let pause = pause_state(&self.root);
        self.health.lease_until_ms = pause.lease_until_ms;
        if pause.active() {
            self.media.interrupt();
            self.youtube.clear();
            if !self.was_paused {
                self.store.reset();
            }
            self.was_paused = true;
            self.previous = None;
            self.health.app.clear();
            self.health.domain.clear();
            if let Some(error) = pause.error {
                bail!(error)
            }
            self.health.status = "Paused".into();
            return Ok(());
        }
        self.was_paused = false;
        let stamp = fs::metadata(Settings::root().join("settings.json"))
            .and_then(|m| m.modified())
            .ok();
        if stamp != self.settings_stamp {
            self.settings = Settings::load()?;
            if !self.settings.youtube_metadata || !self.settings.read_domains {
                self.youtube.clear();
                if let Some(previous) = &mut self.previous {
                    previous.youtube = None;
                }
            }
            self.settings_stamp = stamp;
        }
        if elapsed > Duration::from_secs(8)
            || (wall - start - elapsed.as_millis() as i64).abs() > 2000
            || wall <= start
        {
            self.media.interrupt();
            self.previous = None;
            self.health.status = "Resumed".into();
            return Ok(());
        }
        if self.locked || native::locked() {
            self.media.interrupt();
            self.store
                .append(Activity::new(start, wall, "", "", "", "", "locked"))?;
            self.previous = None;
            self.health.status = "Locked".into();
            self.health.app.clear();
            self.health.domain.clear();
            return Ok(());
        }
        let (hwnd, pid, title) = native::foreground_key();
        if hwnd == 0 || pid == 0 {
            self.media.interrupt();
            self.previous = None;
            self.health.status = "Desktop unavailable".into();
            return Ok(());
        }
        let mut observed = self.cache.activity(pid, &title, start, wall);
        if self.settings.read_domains && crate::model::is_browser(&observed.app) {
            let read_video = self.settings.youtube_metadata
                && crate::youtube::supported_browser(&observed.app)
                && self.youtube.matches_window(hwnd);
            let (domain, video_id) = self.browser.read(hwnd, &title, read_video);
            observed.domain = domain.into();
            if read_video {
                observed.youtube = self.youtube.video(hwnd, video_id.as_deref());
            }
        }
        let class = self.settings.classify(&observed);
        if class.exclude {
            self.media.interrupt();
            self.previous = None;
            self.health.status = "Excluded".into();
            self.health.app.clear();
            self.health.domain.clear();
            return Ok(());
        }
        self.health.app = observed.app.to_string();
        let enabled = self.settings.background_playback
            && !self
                .settings
                .classify(&Activity::new(start, wall, "Spotify", "", "", "", "active"))
                .exclude;
        if self
            .media
            .sample(&self.root, enabled, &observed.app, start, wall)
            .is_err()
        {
            self.media.interrupt();
        }
        self.health.domain = observed.domain.to_string();
        self.health.browser_status = self.browser.status.clone();
        if let Some(mut previous) = self.previous.take() {
            let previous_class = self.settings.classify(&previous);
            let keep = previous_class.keep_active && previous.app == observed.app;
            let idle = native::idle_seconds();
            let cut = active_boundary(
                start,
                wall,
                idle,
                self.settings.idle_minutes as f64 * 60.,
                keep,
            );
            if cut > start && !previous_class.exclude {
                previous.start = start;
                previous.end = cut;
                if !self.settings.store_titles
                    || (self.settings.skip_known_websites
                        && previous.domain.is_empty()
                        && crate::model::is_browser(&previous.app))
                {
                    previous.title = "".into();
                }
                self.store.append(previous)?
            }
            if wall > cut {
                self.store
                    .append(Activity::new(cut, wall, "", "", "", "", "idle"))?
            }
            self.health.status = if cut == start {
                "Idle"
            } else if keep && idle > self.settings.idle_minutes as f64 * 60. {
                "Tracking · watching"
            } else {
                "Tracking"
            }
            .into();
        } else {
            self.health.status = "Tracking".into()
        }
        self.previous = Some(observed);
        Ok(())
    }
    fn sample(&mut self) {
        let sample_at = Instant::now();
        let old = self.health.status.clone();
        match self.tick() {
            Ok(()) => self.health.error.clear(),
            Err(e) => {
                self.health.error = format!("{e:#}");
                self.health.status = if self.was_paused {
                    "Tracking suspended"
                } else {
                    "Tracking error"
                }
                .into();
                self.previous = None
            }
        }
        self.samples += 1;
        self.max_sample_us = self.max_sample_us.max(sample_at.elapsed().as_micros());
        if self.heartbeat.elapsed() > Duration::from_secs(30)
            || old != self.health.status
            || self.health.status == "Paused"
        {
            self.heartbeat = Instant::now();
            self.health.last_sample_utc = chrono::Utc::now().to_rfc3339();
            if let Ok(b) = serde_json::to_vec(&self.health) {
                let _ = fs::write(self.root.join("health.json"), b);
            }
        }
    }
}
const TRAY_MESSAGE: u32 = WM_APP + 17;
unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if !pointer.is_null() {
            let state = &mut *pointer;
            match msg {
                WM_COPYDATA => {
                    let Some(message) = crate::youtube::receive(lparam) else {
                        return 0;
                    };
                    return state.youtube.update(
                        message,
                        !state.was_paused
                            && state.settings.youtube_metadata
                            && state.settings.read_domains,
                        GetForegroundWindow() as isize,
                    );
                }
                WM_TIMER => {
                    state.sample();
                    return 0;
                }
                WM_WTSSESSION_CHANGE => {
                    if wparam == WTS_SESSION_LOCK as usize {
                        state.locked = true;
                    }
                    if wparam == WTS_SESSION_UNLOCK as usize {
                        state.locked = false;
                        state.previous = None;
                    }
                    return 0;
                }
                WM_POWERBROADCAST => {
                    if wparam == PBT_APMSUSPEND as usize
                        || wparam == PBT_APMRESUMEAUTOMATIC as usize
                    {
                        state.previous = None;
                    }
                    return 1;
                }
                TRAY_MESSAGE => {
                    if lparam as u32 == WM_LBUTTONDBLCLK {
                        native::launch_ui()
                    }
                    if lparam as u32 == WM_RBUTTONUP {
                        let menu = CreatePopupMenu();
                        AppendMenuW(menu, MF_STRING, 1001, native::wide("Open Daymark").as_ptr());
                        let manual = pause_state(&state.root).manual;
                        AppendMenuW(
                            menu,
                            MF_STRING,
                            if manual { 1004 } else { 1002 },
                            native::wide(if manual {
                                "Resume tracking"
                            } else {
                                "Pause tracking"
                            })
                            .as_ptr(),
                        );
                        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                        AppendMenuW(menu, MF_STRING, 1003, native::wide("Exit Daymark").as_ptr());
                        let mut pt = POINT::default();
                        GetCursorPos(&mut pt);
                        SetForegroundWindow(hwnd);
                        TrackPopupMenu(
                            menu,
                            TPM_RIGHTBUTTON,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            std::ptr::null(),
                        );
                        DestroyMenu(menu);
                    }
                    return 0;
                }
                WM_COMMAND => {
                    match wparam & 0xffff {
                        1001 => native::launch_ui(),
                        command @ (1002 | 1004) => {
                            if let Err(error) = set_tracking_control(
                                &state.root,
                                &Control {
                                    paused: command == 1002,
                                    until_ms: None,
                                },
                            ) {
                                MessageBoxW(
                                    hwnd,
                                    native::wide(&format!("{error:#}")).as_ptr(),
                                    native::wide("Daymark could not change tracking").as_ptr(),
                                    MB_OK | MB_ICONERROR,
                                );
                            }
                            state.sample();
                        }
                        1003 => PostQuitMessage(0),
                        _ => {}
                    }
                    return 0;
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    return 0;
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}
pub fn run(probe_root: Option<PathBuf>, limit: Option<Duration>) -> Result<()> {
    let probe = probe_root.is_some();
    let name = if probe {
        "Local\\Daymark-Rust-Probe"
    } else {
        "Local\\Daymark-Rust-Collector"
    };
    let Some(_single) = native::named_mutex(name) else {
        return Ok(());
    };
    let root = probe_root.unwrap_or_else(Settings::root);
    fs::create_dir_all(&root)?;
    let settings = Settings::load()?;
    let quit = unsafe {
        Handle(CreateEventW(
            std::ptr::null(),
            1,
            0,
            native::wide(if probe {
                "Local\\Daymark-Rust-Probe-Quit"
            } else {
                "Local\\Daymark-Rust-Quit"
            })
            .as_ptr(),
        ))
    };
    let mut state = Box::new(State {
        store: Store::new(root.join("data"))?,
        settings,
        settings_stamp: None,
        last_wall: chrono::Utc::now().timestamp_millis(),
        last_tick: Instant::now(),
        previous: None,
        cache: native::ForegroundCache::new(),
        browser: native::BrowserReader::new(),
        youtube: crate::youtube::Observation::default(),
        media: crate::background::BackgroundMedia::default(),
        locked: false,
        was_paused: false,
        health: Health {
            status: "Starting".into(),
            process_id: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            ..Default::default()
        },
        heartbeat: Instant::now() - Duration::from_secs(60),
        quit,
        started: Instant::now(),
        limit,
        samples: 0,
        max_sample_us: 0,
        root,
    });
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = native::wide("DaymarkRustCollector");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            native::wide(if probe {
                "Daymark collector probe"
            } else {
                crate::youtube::WINDOW
            })
            .as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            state.as_mut() as *mut State as *mut _,
        );
        if hwnd.is_null() {
            bail!("Cannot create collector message window")
        }
        WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        SetTimer(hwnd, 1, 2000, None);
        let mut icon: NOTIFYICONDATAW = std::mem::zeroed();
        icon.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        icon.hWnd = hwnd;
        icon.uID = 1;
        icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        icon.uCallbackMessage = TRAY_MESSAGE;
        icon.hIcon = LoadIconW(instance, std::ptr::without_provenance::<u16>(1));
        let tip = native::wide("Daymark · local activity tracker");
        icon.szTip[..tip.len()].copy_from_slice(&tip);
        if !probe {
            Shell_NotifyIconW(NIM_ADD, &icon);
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        KillTimer(hwnd, 1);
        WTSUnRegisterSessionNotification(hwnd);
        if !probe {
            Shell_NotifyIconW(NIM_DELETE, &icon);
        }
        DestroyWindow(hwnd);
    }
    if probe {
        let report = resource_report(state.started.elapsed(), state.samples, state.max_sample_us);
        let _ = fs::write(
            state.root.join("probe-resources.json"),
            serde_json::to_vec_pretty(&report)?,
        );
    }
    drop(state);
    Ok(())
}
fn resource_report(elapsed: Duration, samples: u64, max_sample_us: u128) -> serde_json::Value {
    use windows_sys::Win32::System::ProcessStatus::*;
    unsafe {
        let process = GetCurrentProcess();
        let mut memory: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        memory.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        K32GetProcessMemoryInfo(
            process,
            &mut memory as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            memory.cb,
        );
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        let value = |t: FILETIME| {
            ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 10_000_000.
        };
        let cpu = value(kernel) + value(user);
        let seconds = elapsed.as_secs_f64();
        let mut handles = 0;
        GetProcessHandleCount(process, &mut handles);
        serde_json::json!({"elapsed_seconds":seconds,"cpu_seconds":cpu,"one_core_percent":cpu/seconds*100.,"whole_machine_percent":cpu/seconds*100./std::thread::available_parallelism().map(|n|n.get()).unwrap_or(1)as f64,"working_set_bytes":memory.WorkingSetSize,"peak_working_set_bytes":memory.PeakWorkingSetSize,"private_bytes":memory.PrivateUsage,"handles":handles,"samples":samples,"slowest_sample_microseconds":max_sample_us,"ui_process_running":false,"tray_enabled":false})
    }
}
