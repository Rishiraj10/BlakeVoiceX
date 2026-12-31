//! Windows integration helpers for the BlakeVoiceX desktop shell.
//!
//! Everything platform-specific lives here so the bridge and UI code stay portable:
//!
//! * [`app_data_dir`] / [`init_logging`] — `%LOCALAPPDATA%\BlakeVoiceX` and rotating logs.
//! * [`CredentialStore`] — Windows Credential Manager (`keyring`), never plain files.
//! * [`SingleInstance`] — Win32 named mutex `Local\BlakeVoiceX.SingleInstance`.
//! * [`spawn_ptt_monitor`] — global push-to-talk key polling (`GetAsyncKeyState`).
//! * [`spawn_tray`] — best-effort tray icon with Open / Quit.
//! * [`pick_file`] / [`copy_to_clipboard`] — native file dialog and clipboard.
//!
//! Non-Windows builds compile with inert fallbacks so `cargo check` works anywhere.

use std::path::PathBuf;
use tracing_appender::non_blocking::WorkerGuard;

/// Virtual-key code of the push-to-talk key (X).
pub const PTT_KEY: u32 = 0x58;
/// Label of the push-to-talk key.
pub const PTT_KEY_LABEL: &str = "X";

/// `%LOCALAPPDATA%\BlakeVoiceX` (or `profiles\<profile>` for isolated multi-client runs).
pub fn app_data_dir_for(profile: Option<&str>) -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = match profile.filter(|p| !p.is_empty()) {
        Some(p) => base.join("BlakeVoiceX").join("profiles").join(p),
        None => base.join("BlakeVoiceX"),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `%LOCALAPPDATA%\BlakeVoiceX` on Windows (created if missing); a temp folder elsewhere.
#[allow(dead_code)]
pub fn app_data_dir() -> PathBuf {
    app_data_dir_for(None)
}

/// Start daily-rotating file logging in `dir/logs/blakevoicex.log` (7 files kept).
///
/// Also mirrors logs to stderr. Returns the non-blocking guard, which must stay alive for the
/// process lifetime, or `None` when the log directory cannot be created.
pub fn init_logging(dir: &std::path::Path) -> Option<WorkerGuard> {
    let logs = dir.join("logs");
    std::fs::create_dir_all(&logs).ok()?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("blakevoicex.log")
        .max_log_files(7)
        .build(&logs)
        .ok()?;
    let (non_blocking, guard) = tracing_appender::non_blocking(appender);
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(tracing_subscriber::fmt::writer::MakeWriterExt::and(
            non_blocking,
            std::io::stderr,
        ))
        .with_ansi(false)
        .try_init();
    Some(guard)
}

// ---------------------------------------------------------------------------------------------
// Credential storage
// ---------------------------------------------------------------------------------------------

/// Windows Credential Manager backed [`SecretStore`](blakevoicex_client_core::SecretStore).
///
/// Uses the generic credential store with service name `BlakeVoiceX`, optionally prefixed by
/// profile so two test executables can stay signed into different Google accounts side-by-side.
#[cfg(windows)]
#[derive(Debug, Default)]
pub struct CredentialStore {
    key_prefix: String,
}

#[cfg(windows)]
impl CredentialStore {
    /// Create a default credential store handle.
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self {
            key_prefix: String::new(),
        }
    }

    /// Create a profile-scoped credential store handle.
    pub fn with_profile(profile: Option<&str>) -> Self {
        let key_prefix = match profile.filter(|p| !p.is_empty()) {
            Some(p) => format!("{p}:"),
            None => String::new(),
        };
        Self { key_prefix }
    }

    fn entry(&self, key: &str) -> Result<keyring::Entry, blakevoicex_client_core::CoreError> {
        let full = format!("{}{}", self.key_prefix, key);
        keyring::Entry::new("BlakeVoiceX", &full)
            .map_err(|err| blakevoicex_client_core::CoreError::Secret(err.to_string()))
    }
}

#[cfg(windows)]
impl blakevoicex_client_core::SecretStore for CredentialStore {
    fn get(&self, key: &str) -> Result<Option<String>, blakevoicex_client_core::CoreError> {
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(blakevoicex_client_core::CoreError::Secret(err.to_string())),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), blakevoicex_client_core::CoreError> {
        self.entry(key)?
            .set_password(value)
            .map_err(|err| blakevoicex_client_core::CoreError::Secret(err.to_string()))
    }

    fn delete(&self, key: &str) -> Result<(), blakevoicex_client_core::CoreError> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(blakevoicex_client_core::CoreError::Secret(err.to_string())),
        }
    }
}

/// In-memory fallback used on non-Windows builds.
#[cfg(not(windows))]
#[derive(Debug, Default)]
pub struct CredentialStore(blakevoicex_client_core::MemorySecretStore);

#[cfg(not(windows))]
impl CredentialStore {
    /// Create an empty in-memory store.
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an empty in-memory store (non-Windows).
    pub fn with_profile(_profile: Option<&str>) -> Self {
        Self::default()
    }
}

#[cfg(not(windows))]
impl blakevoicex_client_core::SecretStore for CredentialStore {
    fn get(&self, key: &str) -> Result<Option<String>, blakevoicex_client_core::CoreError> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), blakevoicex_client_core::CoreError> {
        self.0.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<(), blakevoicex_client_core::CoreError> {
        self.0.delete(key)
    }
}

// ---------------------------------------------------------------------------------------------
// Single instance
// ---------------------------------------------------------------------------------------------

/// Keeps the named single-instance mutex alive; closing it releases the lock.
#[cfg(windows)]
pub struct SingleInstance {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
unsafe impl Send for SingleInstance {}

#[cfg(windows)]
impl SingleInstance {
    /// Acquire the named mutex scoped to `profile`. Returns `None` when the same profile is
    /// already running.
    pub fn acquire_for(profile: Option<&str>) -> Option<Self> {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let raw_name = match profile.filter(|p| !p.is_empty()) {
            Some(p) => format!("Local\\BlakeVoiceX.SingleInstance.{p}"),
            None => "Local\\BlakeVoiceX.SingleInstance".to_owned(),
        };
        let name: Vec<u16> = raw_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            // Could not create the mutex: do not block start-up.
            return Some(Self { handle });
        }
        let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_running {
            unsafe { CloseHandle(handle) };
            let msg = match profile.filter(|p| !p.is_empty()) {
                Some(p) => format!("BlakeVoiceX [{p}] is already running."),
                None => "BlakeVoiceX is already running.".to_owned(),
            };
            show_message(&msg, "BlakeVoiceX");
            None
        } else {
            Some(Self { handle })
        }
    }

    /// Acquire the default mutex.
    #[allow(dead_code)]
    pub fn acquire() -> Option<Self> {
        Self::acquire_for(None)
    }
}

#[cfg(windows)]
impl Drop for SingleInstance {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
        }
    }
}

/// Fallback with no global lock on non-Windows builds.
#[cfg(not(windows))]
pub struct SingleInstance;

#[cfg(not(windows))]
impl SingleInstance {
    /// Always succeeds on non-Windows builds.
    pub fn acquire_for(_profile: Option<&str>) -> Option<Self> {
        Some(Self)
    }

    /// Always succeeds on non-Windows builds.
    #[allow(dead_code)]
    pub fn acquire() -> Option<Self> {
        Some(Self)
    }
}

/// Show a small informational message box (Windows only; logs elsewhere).
#[cfg(windows)]
fn show_message(text: &str, caption: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let text_w = wide(text);
    let caption_w = wide(caption);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text_w.as_ptr(),
            caption_w.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

#[cfg(not(windows))]
fn show_message(text: &str, _caption: &str) {
    eprintln!("{text}");
}

// ---------------------------------------------------------------------------------------------
// Push-to-talk hotkey monitor
// ---------------------------------------------------------------------------------------------

/// Polls the global push-to-talk key while armed and reports press/release transitions.
pub struct PttMonitor {
    armed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Start the 25 ms push-to-talk polling thread. `on_change(true)` fires on key press and
/// `on_change(false)` on release, only while the monitor is armed.
pub fn spawn_ptt_monitor(on_change: impl Fn(bool) + Send + 'static) -> PttMonitor {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    let armed = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let thread_armed = Arc::clone(&armed);
    let thread_stop = Arc::clone(&stop);
    let thread = std::thread::Builder::new()
        .name("bvx-ptt".to_owned())
        .spawn(move || {
            let mut down = false;
            while !thread_stop.load(Ordering::Relaxed) {
                let now_down = thread_armed.load(Ordering::Relaxed) && ptt_key_down();
                if now_down != down {
                    down = now_down;
                    on_change(down);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            if down {
                on_change(false);
            }
        })
        .ok();
    PttMonitor {
        armed,
        stop,
        thread,
    }
}

impl PttMonitor {
    /// Arm or disarm hotkey reporting. Disarming releases a held key.
    pub fn set_armed(&self, armed: bool) {
        self.armed
            .store(armed, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Drop for PttMonitor {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(windows)]
fn ptt_key_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let state = unsafe { GetAsyncKeyState(PTT_KEY as i32) };
    (state as u16 & 0x8000) != 0
}

#[cfg(not(windows))]
fn ptt_key_down() -> bool {
    false
}

// ---------------------------------------------------------------------------------------------
// Tray icon (best effort)
// ---------------------------------------------------------------------------------------------

/// Events emitted by the tray menu (matching Stitch Screen 12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// "Open BlakeVoiceX" was selected.
    Open,
    /// "Mute microphone" / "Unmute microphone" was selected.
    ToggleMute,
    /// "Leave voice" was selected.
    LeaveVoice,
    /// "Quit BlakeVoiceX" was selected.
    Quit,
}

/// Keeps the tray icon alive; removing it hides the icon.
pub struct TrayHandle {
    #[cfg(windows)]
    icon: tray_icon::TrayIcon,
    #[cfg(windows)]
    mute_item: tray_icon::menu::MenuItem,
    #[cfg(windows)]
    leave_item: tray_icon::menu::MenuItem,
    #[cfg(windows)]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl TrayHandle {
    /// Update the hover tooltip. Best effort.
    pub fn set_tooltip(&self, text: &str) {
        #[cfg(windows)]
        {
            let _ = self.icon.set_tooltip(Some(text));
        }
        #[cfg(not(windows))]
        let _ = text;
    }

    /// Update dynamic voice controls and tooltip in the tray menu. Best effort.
    pub fn set_voice_state(&self, connected: bool, muted: bool, channel_name: &str, mode: &str) {
        #[cfg(windows)]
        {
            self.mute_item.set_enabled(connected);
            self.mute_item.set_text(if muted {
                "Unmute microphone"
            } else {
                "Mute microphone"
            });
            self.leave_item.set_enabled(connected);
            let tooltip = if connected && !channel_name.is_empty() {
                if muted {
                    format!("BlakeVoiceX — {channel_name} (Muted)")
                } else {
                    format!("BlakeVoiceX — {channel_name}")
                }
            } else {
                format!("BlakeVoiceX — {mode} mode")
            };
            let _ = self.icon.set_tooltip(Some(tooltip));
        }
        #[cfg(not(windows))]
        let _ = (connected, muted, channel_name, mode);
    }
}

#[cfg(windows)]
impl Drop for TrayHandle {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.icon.set_visible(false);
    }
}

/// Create the tray icon with Open / Mute / Leave voice / Quit menu and a polling thread that
/// forwards menu clicks to `on_event`. Returns `None` when the tray cannot be created.
///
/// Call on the main thread. The polling thread reads muda's global menu event channel, so
/// only one tray should be created per process.
pub fn spawn_tray(on_event: impl Fn(TrayEvent) + Send + 'static) -> Option<TrayHandle> {
    #[cfg(windows)]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::time::Duration;
        use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
        use tray_icon::{Icon, TrayIconBuilder};

        let menu = Menu::new();
        let open_item = MenuItem::with_id("open", "Open BlakeVoiceX", true, None);
        let mute_item = MenuItem::with_id("mute", "Mute microphone", false, None);
        let leave_item = MenuItem::with_id("leave_voice", "Leave voice", false, None);
        let separator = PredefinedMenuItem::separator();
        let quit_item = MenuItem::with_id("quit", "Quit BlakeVoiceX", true, None);
        menu.append(&open_item).ok()?;
        menu.append(&mute_item).ok()?;
        menu.append(&leave_item).ok()?;
        menu.append(&separator).ok()?;
        menu.append(&quit_item).ok()?;

        let icon = Icon::from_rgba(tray_icon_rgba(), 32, 32).ok()?;
        let tray = TrayIconBuilder::new()
            .with_tooltip("BlakeVoiceX")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .build()
            .ok()?;

        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("bvx-tray".to_owned())
            .spawn(move || {
                while !thread_stop.load(Ordering::Relaxed) {
                    while let Ok(event) = MenuEvent::receiver().try_recv() {
                        match event.id().0.as_str() {
                            "open" => on_event(TrayEvent::Open),
                            "mute" => on_event(TrayEvent::ToggleMute),
                            "leave_voice" => on_event(TrayEvent::LeaveVoice),
                            "quit" => on_event(TrayEvent::Quit),
                            _ => {}
                        }
                    }
                    std::thread::sleep(Duration::from_millis(80));
                }
            })
            .ok()?;

        Some(TrayHandle {
            icon: tray,
            mute_item,
            leave_item,
            stop,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = on_event;
        None
    }
}

/// A 32x32 BlakeVoiceX 4-bar waveform tray icon generated in code (RGBA, row-major).
#[cfg(windows)]
fn tray_icon_rgba() -> Vec<u8> {
    const SIZE: usize = 32;
    let mut pixels = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = (y * SIZE + x) * 4;
            let xi = x as i32;
            let yi = y as i32;
            // Rounded square dark surface matching Stitch sidebar-bg (#1D2028).
            let ax = (xi - 15).abs();
            let ay = (yi - 15).abs();
            let cx = (ax - 9).max(0);
            let cy = (ay - 9).max(0);
            if cx * cx + cy * cy > 49 {
                pixels[idx + 3] = 0;
                continue;
            }
            // 4-bar waveform mark scaled from 24x24 viewbox to 24x24 centered in 32x32.
            let bx = xi - 4;
            let by = yi - 4;
            let in_bar = (bx >= 3 && bx <= 5 && by >= 6 && by <= 17)
                || (bx >= 9 && bx <= 11 && by >= 3 && by <= 20)
                || (bx >= 14 && bx <= 16 && by >= 7 && by <= 16)
                || (bx >= 19 && bx <= 21 && by >= 9 && by <= 14);
            if in_bar {
                // Stitch accent (#7189F5)
                pixels[idx] = 0x71;
                pixels[idx + 1] = 0x89;
                pixels[idx + 2] = 0xF5;
                pixels[idx + 3] = 255;
            } else {
                // Stitch panel-bg (#222630)
                pixels[idx] = 0x22;
                pixels[idx + 1] = 0x26;
                pixels[idx + 2] = 0x30;
                pixels[idx + 3] = 255;
            }
        }
    }
    pixels
}

// ---------------------------------------------------------------------------------------------
// File dialog and clipboard
// ---------------------------------------------------------------------------------------------

/// Open the native file picker. Blocks until the user chooses or cancels; call from a worker
/// thread, not the UI thread.
pub fn pick_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Attach a file (1 MB maximum)")
        .add_filter("All files", &["*"])
        .pick_file()
}

/// Copy text to the Windows clipboard. Best effort.
pub fn copy_to_clipboard(text: &str) {
    #[cfg(windows)]
    {
        if let Ok(mut clipboard) = arboard_clipboard() {
            let _ = clipboard.set_text(text.to_owned());
        }
    }
    #[cfg(not(windows))]
    let _ = text;
}

#[cfg(windows)]
fn arboard_clipboard() -> Result<arboard::Clipboard, arboard::Error> {
    arboard::Clipboard::new()
}

// ---------------------------------------------------------------------------------------------
// Windows audio & camera device auto-detection
// ---------------------------------------------------------------------------------------------

#[cfg(windows)]
#[repr(C)]
struct WaveInCapsW {
    w_mid: u16,
    w_pid: u16,
    v_driver_version: u32,
    sz_pname: [u16; 32],
    dw_formats: u32,
    w_channels: u16,
    w_reserved1: u16,
}

#[cfg(windows)]
#[repr(C)]
struct WaveOutCapsW {
    w_mid: u16,
    w_pid: u16,
    v_driver_version: u32,
    sz_pname: [u16; 32],
    dw_formats: u32,
    w_channels: u16,
    w_reserved1: u16,
    dw_support: u32,
}

#[cfg(windows)]
#[link(name = "winmm")]
extern "system" {
    fn waveInGetNumDevs() -> u32;
    fn waveInGetDevCapsW(u_device_id: usize, pwic: *mut WaveInCapsW, cbwic: u32) -> u32;
    fn waveOutGetNumDevs() -> u32;
    fn waveOutGetDevCapsW(u_device_id: usize, pwoc: *mut WaveOutCapsW, cbwoc: u32) -> u32;
}

#[cfg(windows)]
fn utf16_cstr(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_owned()
}

/// Enumerate real Windows microphone input devices via `winmm`. Device `0` is Windows' default
/// recording device and is tagged `(Default)`.
pub fn enumerate_audio_inputs() -> Vec<String> {
    #[cfg(windows)]
    {
        let count = unsafe { waveInGetNumDevs() };
        let mut out = Vec::new();
        for idx in 0..count {
            let mut caps = std::mem::MaybeUninit::<WaveInCapsW>::zeroed();
            let res = unsafe {
                waveInGetDevCapsW(
                    idx as usize,
                    caps.as_mut_ptr(),
                    std::mem::size_of::<WaveInCapsW>() as u32,
                )
            };
            if res == 0 {
                let caps = unsafe { caps.assume_init() };
                let name = utf16_cstr(&caps.sz_pname);
                if !name.is_empty() {
                    if idx == 0 {
                        out.push(format!("{name} (Default)"));
                    } else {
                        out.push(name);
                    }
                }
            }
        }
        if out.is_empty() {
            vec!["No microphone detected".to_owned()]
        } else {
            out
        }
    }
    #[cfg(not(windows))]
    {
        vec!["Default Microphone".to_owned()]
    }
}

/// Enumerate real Windows speaker/headphone output devices via `winmm`. Device `0` is Windows'
/// default playback device and is tagged `(Default)`.
pub fn enumerate_audio_outputs() -> Vec<String> {
    #[cfg(windows)]
    {
        let count = unsafe { waveOutGetNumDevs() };
        let mut out = Vec::new();
        for idx in 0..count {
            let mut caps = std::mem::MaybeUninit::<WaveOutCapsW>::zeroed();
            let res = unsafe {
                waveOutGetDevCapsW(
                    idx as usize,
                    caps.as_mut_ptr(),
                    std::mem::size_of::<WaveOutCapsW>() as u32,
                )
            };
            if res == 0 {
                let caps = unsafe { caps.assume_init() };
                let name = utf16_cstr(&caps.sz_pname);
                if !name.is_empty() {
                    if idx == 0 {
                        out.push(format!("{name} (Default)"));
                    } else {
                        out.push(name);
                    }
                }
            }
        }
        if out.is_empty() {
            vec!["No speaker detected".to_owned()]
        } else {
            out
        }
    }
    #[cfg(not(windows))]
    {
        vec!["Default Speakers".to_owned()]
    }
}

/// Enumerate connected integrated/USB cameras using hidden PowerShell PnP query (`CREATE_NO_WINDOW`).
/// Call from a background thread so window startup is never delayed.
pub fn enumerate_cameras() -> Vec<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let query = |class: &str| -> Vec<String> {
            let script = format!(
                "Get-PnpDevice -Class {class} -Status OK -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FriendlyName"
            );
            let output = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            let Ok(output) = output else {
                return Vec::new();
            };
            if !output.status.success() {
                return Vec::new();
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let mut names = Vec::new();
            for line in stdout.lines() {
                let trimmed = line.trim();
                if !trimmed.is_empty() && !names.iter().any(|existing: &String| existing == trimmed)
                {
                    names.push(trimmed.to_owned());
                }
            }
            names
        };

        let mut cameras = query("Camera");
        if cameras.is_empty() {
            cameras = query("Image");
        }
        if cameras.is_empty() {
            vec!["No camera detected".to_owned()]
        } else {
            cameras[0] = format!("{} (Default)", cameras[0]);
            cameras
        }
    }
    #[cfg(not(windows))]
    {
        vec!["Default Camera".to_owned()]
    }
}
