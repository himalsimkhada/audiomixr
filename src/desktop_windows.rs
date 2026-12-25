//! Tray icon, starting with Windows, and keeping to one running copy.

use crate::{app::Action, theme};
use std::{
    ffi::c_void,
    fs,
    path::PathBuf,
    sync::{Arc, mpsc::Receiver},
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
            CloseHandle, ERROR_ALREADY_EXISTS, FILETIME, GetLastError, HANDLE, WAIT_OBJECT_0,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, IPersistFile,
            },
            SystemInformation::GetLocalTime,
            Threading::{
                CreateEventW, GetCurrentProcess, GetProcessTimes, INFINITE, SetEvent,
                WaitForSingleObject,
            },
        },
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            Shell::{
                FOLDERID_Startup, IShellLinkW, KF_FLAG_DEFAULT, SHCNE_UPDATEITEM, SHCNF_PATHW,
                SHChangeNotify, SHGetKnownFolderPath, ShellExecuteW, ShellLink,
            },
            WindowsAndMessaging::{
                ASFW_ANY, AllowSetForegroundWindow, DispatchMessageW, MSG,
                MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SW_SHOWNORMAL,
                TranslateMessage,
            },
        },
    },
    core::{HSTRING, Interface, w},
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

/// `AudioMixr.lnk` in the user's Startup folder. The file is the setting:
/// it exists exactly when AudioMixr starts with Windows.
fn startup_file() -> Result<PathBuf, String> {
    unsafe {
        let folder = SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DEFAULT, None)
            .map_err(|e| e.message().to_string())?;
        let path = String::from_utf16_lossy(folder.as_wide());
        CoTaskMemFree(Some(folder.0 as *const c_void));
        Ok(PathBuf::from(path).join("AudioMixr.lnk"))
    }
}

pub fn startup_enabled() -> bool {
    startup_file().is_ok_and(|file| file.exists())
}

/// Takes effect at once: creates the shortcut, or deletes it.
pub fn set_startup(enabled: bool) -> Result<(), String> {
    let file = startup_file()?;
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        return create_shortcut(&file, &exe).map_err(|e| e.message().to_string());
    }
    match fs::remove_file(&file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

fn create_shortcut(file: &std::path::Path, exe: &std::path::Path) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetArguments(w!("--startup"))?;
        if let Some(folder) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(folder))?;
        }
        // By its resource number. Windows remembers icons by where they are, and
        // for "the first icon" it may remember the time when there was none.
        link.SetIconLocation(&HSTRING::from(exe), -1)?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(file), true)?;
        for changed in [exe, file] {
            let path = HSTRING::from(changed);
            let path = Some(path.as_ptr() as *const c_void);
            SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, path, None);
        }
        Ok(())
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
