//! Tray icon, starting with Windows, and keeping to one running copy.

use crate::{
    app::Action,
    shortcut::{Shortcut, Taken},
    theme,
};
use std::{
    ffi::{OsString, c_void},
    fs,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::Duration,
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, FILETIME, GetLastError,
            HANDLE, LPARAM, WAIT_OBJECT_0, WIN32_ERROR, WPARAM,
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree},
            Registry::{
                HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
                RegGetValueW, RegSetKeyValueW,
            },
            SystemInformation::GetLocalTime,
            Threading::{
                CreateEventW, GetCurrentProcess, GetCurrentThreadId, GetProcessTimes, INFINITE,
                SetEvent, WaitForSingleObject,
            },
        },
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
            },
            Shell::{FOLDERID_Startup, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellExecuteW},
            WindowsAndMessaging::{
                ASFW_ANY, AllowSetForegroundWindow, DispatchMessageW, GetMessageW, MSG,
                MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE, PeekMessageW,
                PostThreadMessageW, QS_ALLINPUT, SW_SHOWNORMAL, TranslateMessage, WM_HOTKEY,
                WM_NULL,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

/// Must run first, on the main thread. The tray creates a window of its own, so
/// sharp text on scaled screens has to be asked for before that.
pub fn init() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// Runs without a window until there is something to do. `tick` is called at
/// least a few times a second.
pub fn wait_in_tray(actions: &Receiver<Action>, mut tick: impl FnMut()) -> Action {
    loop {
        unsafe {
            // The tray icon and its menu only work while messages are handled.
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if let Ok(action) = actions.try_recv() {
                return action;
            }
            tick();
            MsgWaitForMultipleObjects(None, false, 250, QS_ALLINPUT);
        }
    }
}

/// Held by the one running copy. Other copies signal it to show the window.
pub struct Instance(isize);

impl Instance {
    /// Returns `None` if another copy is running, after asking it to show
    /// itself. With `wait`, first gives that copy time to close.
    pub fn claim(wait: bool) -> Option<Self> {
        let mut tries = if wait { 100 } else { 0 };
        loop {
            unsafe {
                let Ok(event) = CreateEventW(None, false, false, w!("Local\\AudioMixr.Show"))
                else {
                    return Some(Self(0)); // better two copies than none
                };
                if GetLastError() != ERROR_ALREADY_EXISTS {
                    return Some(Self(event.0 as isize));
                }
                if tries == 0 {
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                    let _ = SetEvent(event);
                    let _ = CloseHandle(event);
                    return None;
                }
                let _ = CloseHandle(event);
            }
            tries -= 1;
            thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn on_show_request(self, show: impl Fn() + Send + 'static) {
        if self.0 != 0 {
            thread::spawn(move || {
                let event = HANDLE(self.0 as *mut c_void);
                while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
                    show();
                }
            });
        }
    }
}

pub struct Tray(TrayIcon);

impl Tray {
    /// Starts out hidden. Must be called on the window's thread.
    pub fn new(act: impl Fn(Action) + Clone + Send + Sync + 'static) -> Option<Self> {
        let open = MenuItem::new("Open AudioMixr", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::with_items(&[&open, &quit]).ok()?;
        let image = theme::window_icon();
        let icon = Icon::from_rgba(image.rgba, image.width, image.height).ok()?;
        let tray = TrayIconBuilder::new()
            .with_tooltip("AudioMixr")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        tray.set_visible(false).ok()?;

        let (open, quit) = (open.id().clone(), quit.id().clone());
        let menu_act = act.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == open {
                menu_act(Action::Show);
            } else if event.id == quit {
                menu_act(Action::Quit);
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                act(Action::Show);
            }
        }));
        Some(Self(tray))
    }

    pub fn set_visible(&self, visible: bool) -> bool {
        self.0.set_visible(visible).is_ok()
    }
}

/// Shortcuts that work in every app. Windows is asked for exactly these keys
/// and reports only them; no other typing is looked at.
pub struct Hotkeys {
    thread: u32,
    lists: Sender<Vec<Shortcut>>,
}

impl Hotkeys {
    pub fn new(act: impl Fn(Action) + Send + 'static, taken: Taken) -> Self {
        let (lists, new_lists) = channel::<Vec<Shortcut>>();
        let (ready, started) = channel();
        // The tray waits for messages, so this one gets its attention.
        let main = unsafe { GetCurrentThreadId() };
        let nudge = move |thread| unsafe {
            let _ = PostThreadMessageW(thread, WM_NULL, WPARAM(0), LPARAM(0));
        };
        thread::spawn(move || unsafe {
            let mut message = MSG::default();
            // Asking for a message once makes it possible to send any here.
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            let _ = ready.send(GetCurrentThreadId());
            let mut list = Vec::<Shortcut>::new();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == WM_HOTKEY {
                    if let Some(shortcut) = list.get(message.wParam.0) {
                        act(Action::Mute(*shortcut));
                        nudge(main);
                    }
                    continue;
                }
                let Some(new) = new_lists.try_iter().last() else {
                    continue;
                };
                for id in 0..list.len() {
                    let _ = UnregisterHotKey(None, id as i32);
                }
                list = new;
                let mut refused = Vec::new();
                for (id, s) in list.iter().enumerate() {
                    let mut with = MOD_NOREPEAT;
                    for (on, key) in [
                        (s.ctrl, MOD_CONTROL),
                        (s.alt, MOD_ALT),
                        (s.shift, MOD_SHIFT),
                    ] {
                        if on {
                            with |= key;
                        }
                    }
                    if RegisterHotKey(None, id as i32, with, s.key.into()).is_err() {
                        refused.push(*s);
                    }
                }
                *taken.lock().unwrap() = refused;
            }
        });
        Self {
            thread: started.recv().unwrap_or(0),
            lists,
        }
    }

    pub fn listen(&self, shortcuts: Vec<Shortcut>) {
        let _ = self.lists.send(shortcuts);
        let _ = unsafe { PostThreadMessageW(self.thread, WM_NULL, WPARAM(0), LPARAM(0)) };
    }
}

/// The list of programs that Windows starts for this user.
const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("AudioMixr");
/// Where Task Manager notes which of them the user has switched off there.
const APPROVED: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
/// The same for the Startup folder.
const APPROVED_FILES: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder");
const OLD_FILE: PCWSTR = w!("AudioMixr.lnk");

/// Whether Task Manager has this one switched off: its first byte is odd.
fn switched_off(list: PCWSTR, name: PCWSTR) -> bool {
    let mut data = [0_u8; 64];
    let mut size = data.len() as u32;
    let found = unsafe {
        let data = Some(data.as_mut_ptr().cast());
        RegGetValueW(
            HKEY_CURRENT_USER,
            list,
            name,
            RRF_RT_REG_BINARY,
            None,
            data,
            Some(&mut size),
        )
    };
    found.is_ok() && size > 0 && data[0] % 2 == 1
}

fn in_startup_list() -> bool {
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
        .is_ok()
    }
}

pub fn startup_enabled() -> bool {
    in_startup_list() && !switched_off(APPROVED, NAME)
}

/// Takes effect at once.
pub fn set_startup(enabled: bool) -> Result<(), String> {
    let result = if enabled {
        // In case it was switched off in Task Manager.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, NAME) };
        add_to_startup_list()?
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) }
    };
    if result.is_ok() || (!enabled && result == ERROR_FILE_NOT_FOUND) {
        return Ok(());
    }
    Err(result.to_hresult().message().to_string())
}

fn add_to_startup_list() -> Result<WIN32_ERROR, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = OsString::from("\"");
    command.push(exe);
    command.push("\" --startup");
    let command: Vec<u16> = command.encode_wide().chain([0]).collect();
    let size = size_of_val(command.as_slice()) as u32;
    let data = Some(command.as_ptr().cast());
    Ok(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, data, size) })
}

/// Corrects the entry if the exe was moved. Until 0.5.6 it was a file in the
/// Startup folder, which Task Manager showed without an icon.
pub fn refresh_startup() {
    if let Ok(file) = old_startup_file()
        && file.exists()
    {
        let wanted = !switched_off(APPROVED_FILES, OLD_FILE);
        if !wanted || set_startup(true).is_ok() {
            let _ = fs::remove_file(file);
        }
    } else if in_startup_list() {
        let _ = add_to_startup_list();
    }
}

fn old_startup_file() -> Result<PathBuf, String> {
    unsafe {
        let folder = SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DEFAULT, None)
            .map_err(|e| e.message().to_string())?;
        let path = String::from_utf16_lossy(folder.as_wide());
        CoTaskMemFree(Some(folder.0 as *const c_void));
        Ok(PathBuf::from(path).join("AudioMixr.lnk"))
    }
}

/// The local date and time.
pub fn clock() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Processor time this program has used so far.
pub fn cpu_time() -> Duration {
    let [mut created, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    let times = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut ended,
            &mut kernel,
            &mut user,
        )
    };
    if times.is_err() {
        return Duration::ZERO;
    }
    // Counted in steps of 100 nanoseconds.
    let steps = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Duration::from_nanos((steps(kernel) + steps(user)) * 100)
}

/// Opens a file in the app Windows has for it.
pub fn open(file: &std::path::Path) {
    let file = HSTRING::from(file);
    unsafe { ShellExecuteW(None, w!("open"), &file, None, None, SW_SHOWNORMAL) };
}
