//! The notification-area (tray) icon Rune shows while its window is hidden.
//!
//! A hidden helper window on its own thread receives the icon's mouse messages and the
//! "show yourself" message a second rune.exe sends; both arrive as [`TrayEvent`]s that the
//! UI thread polls.

use std::sync::mpsc::Receiver;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// Bring the Rune window back.
    Show,
    /// "退出" in the icon's menu.
    Quit,
}

pub struct Tray {
    #[cfg_attr(not(windows), allow(dead_code))]
    window: isize,
    events: Receiver<TrayEvent>,
}

impl Tray {
    pub fn poll(&self) -> Option<TrayEvent> {
        self.events.try_recv().ok()
    }
}

#[cfg(windows)]
pub use imp::show_running_instance;

#[cfg(windows)]
mod imp {
    use super::{Tray, TrayEvent};
    use std::ffi::c_void;
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Mutex, OnceLock};

    type Handle = *mut c_void;

    const CLASS: &str = "Rune.Tray";
    const WM_APP: u32 = 0x8000;
    /// The icon's mouse messages.
    const WM_TRAY: u32 = WM_APP + 1;
    /// Sent by a second rune.exe.
    const WM_SHOW: u32 = WM_APP + 2;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_CONTEXTMENU: u32 = 0x007B;
    const WM_NULL: u32 = 0;

    const NIM_ADD: u32 = 0;
    const NIM_MODIFY: u32 = 1;
    const NIM_DELETE: u32 = 2;
    const NIF_MESSAGE: u32 = 1;
    const NIF_ICON: u32 = 2;
    const NIF_TIP: u32 = 4;

    const MENU_SHOW: usize = 1;
    const MENU_QUIT: usize = 2;
    const MF_STRING: u32 = 0;
    const MF_SEPARATOR: u32 = 0x800;
    const TPM_RIGHTBUTTON: u32 = 0x2;
    const TPM_RETURNCMD: u32 = 0x100;
    const IMAGE_ICON: u32 = 1;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;
    const ASFW_ANY: u32 = u32::MAX;

    #[repr(C)]
    struct WndClassExW {
        size: u32,
        style: u32,
        proc_: extern "system" fn(Handle, u32, usize, isize) -> isize,
        class_extra: i32,
        window_extra: i32,
        instance: Handle,
        icon: Handle,
        cursor: Handle,
        background: Handle,
        menu_name: *const u16,
        class_name: *const u16,
        small_icon: Handle,
    }

    #[repr(C)]
    struct Msg {
        window: Handle,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        point: Point,
        private: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        size: u32,
        window: Handle,
        id: u32,
        flags: u32,
        callback_message: u32,
        icon: Handle,
        tip: [u16; 128],
        state: u32,
        state_mask: u32,
        info: [u16; 256],
        timeout_or_version: u32,
        info_title: [u16; 64],
        info_flags: u32,
        guid: [u32; 4],
        balloon_icon: Handle,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Handle;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(class: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Handle,
            menu: Handle,
            instance: Handle,
            param: *const c_void,
        ) -> Handle;
        fn DefWindowProcW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, window: Handle, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> i32;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn FindWindowW(class: *const u16, title: *const u16) -> Handle;
        fn AllowSetForegroundWindow(process_id: u32) -> i32;
        fn SetForegroundWindow(window: Handle) -> i32;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn CreatePopupMenu() -> Handle;
        fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
        fn TrackPopupMenu(
            menu: Handle,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            window: Handle,
            rect: *const c_void,
        ) -> i32;
        fn DestroyMenu(menu: Handle) -> i32;
        fn LoadImageW(
            instance: Handle,
            name: *const u16,
            kind: u32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> Handle;
        fn GetSystemMetrics(index: i32) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> i32;
    }

    /// What the icon shows while it is in the tray; `None` while the window is visible.
    struct Shown {
        tip: String,
        quit: String,
    }

    struct State {
        events: Sender<TrayEvent>,
        icon: isize,
        taskbar_created: u32,
        shown: Option<Shown>,
    }

    static STATE: OnceLock<Mutex<State>> = OnceLock::new();

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn send(event: TrayEvent) {
        if let Some(state) = STATE.get() {
            let _ = state.lock().unwrap_or_else(|e| e.into_inner()).events.send(event);
        }
    }

    fn notify(window: Handle, message: u32, tip: &str) -> bool {
        let icon = STATE
            .get()
            .map(|state| state.lock().unwrap_or_else(|e| e.into_inner()).icon)
            .unwrap_or(0);
        let mut data = NotifyIconDataW {
            size: std::mem::size_of::<NotifyIconDataW>() as u32,
            window,
            id: 1,
            flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            callback_message: WM_TRAY,
            icon: icon as Handle,
            tip: [0; 128],
            state: 0,
            state_mask: 0,
            info: [0; 256],
            timeout_or_version: 0,
            info_title: [0; 64],
            info_flags: 0,
            guid: [0; 4],
            balloon_icon: std::ptr::null_mut(),
        };
        for (slot, unit) in data.tip.iter_mut().zip(tip.encode_utf16().take(127)) {
            *slot = unit;
        }
        unsafe { Shell_NotifyIconW(message, &data) != 0 }
    }

    fn menu(window: Handle) {
        let quit = STATE
            .get()
            .and_then(|state| {
                let state = state.lock().unwrap_or_else(|e| e.into_inner());
                state.shown.as_ref().map(|shown| shown.quit.clone())
            })
            .unwrap_or_else(|| String::from("退出"));
        let show = wide("显示 Rune");
        let quit = wide(&quit);
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, MENU_SHOW, show.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(menu, MF_STRING, MENU_QUIT, quit.as_ptr());
            let mut point = Point::default();
            GetCursorPos(&mut point);
            // Without this the menu does not close when the user clicks elsewhere.
            SetForegroundWindow(window);
            let chosen = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD,
                point.x,
                point.y,
                0,
                window,
                std::ptr::null(),
            );
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(menu);
            match chosen as usize {
                MENU_SHOW => send(TrayEvent::Show),
                MENU_QUIT => send(TrayEvent::Quit),
                _ => {}
            }
        }
    }

    extern "system" fn window_proc(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize {
        match message {
            WM_TRAY => match (lparam as u32) & 0xFFFF {
                WM_LBUTTONUP => send(TrayEvent::Show),
                WM_RBUTTONUP | WM_CONTEXTMENU => menu(window),
                _ => {}
            },
            WM_SHOW => send(TrayEvent::Show),
            _ => {
                // Explorer restarted: the icon has to be added again.
                let readd = STATE.get().and_then(|state| {
                    let state = state.lock().unwrap_or_else(|e| e.into_inner());
                    (message == state.taskbar_created && state.taskbar_created != 0)
                        .then(|| state.shown.as_ref().map(|shown| shown.tip.clone()))
                        .flatten()
                });
                if let Some(tip) = readd {
                    notify(window, NIM_ADD, &tip);
                    return 0;
                }
                return unsafe { DefWindowProcW(window, message, wparam, lparam) };
            }
        }
        0
    }

    pub fn start() -> Option<Tray> {
        let (events, receiver) = mpsc::channel();
        let (ready, window) = mpsc::channel::<isize>();
        std::thread::Builder::new()
            .name(String::from("rune-tray"))
            .spawn(move || unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                // Resource 1 is Rune's icon (see build.rs).
                let icon = LoadImageW(
                    instance,
                    1 as *const u16,
                    IMAGE_ICON,
                    GetSystemMetrics(SM_CXSMICON),
                    GetSystemMetrics(SM_CYSMICON),
                    0,
                );
                let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
                let _ = STATE.set(Mutex::new(State {
                    events,
                    icon: icon as isize,
                    taskbar_created,
                    shown: None,
                }));
                let class_name = wide(CLASS);
                let class = WndClassExW {
                    size: std::mem::size_of::<WndClassExW>() as u32,
                    style: 0,
                    proc_: window_proc,
                    class_extra: 0,
                    window_extra: 0,
                    instance,
                    icon: std::ptr::null_mut(),
                    cursor: std::ptr::null_mut(),
                    background: std::ptr::null_mut(),
                    menu_name: std::ptr::null(),
                    class_name: class_name.as_ptr(),
                    small_icon: std::ptr::null_mut(),
                };
                RegisterClassExW(&class);
                let window = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    class_name.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    instance,
                    std::ptr::null(),
                );
                let _ = ready.send(window as isize);
                if window.is_null() {
                    return;
                }
                let mut msg: Msg = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            })
            .ok()?;
        let window = window.recv().ok().filter(|window| *window != 0)?;
        Some(Tray { window, events: receiver })
    }

    /// Asks an already running Rune to bring its window back; false when there is none.
    pub fn show_running_instance() -> bool {
        let class = wide(CLASS);
        let window = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if window.is_null() {
            return false;
        }
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            PostMessageW(window, WM_SHOW, 0, 0) != 0
        }
    }

    impl Tray {
        pub fn start() -> Option<Tray> {
            start()
        }

        /// Puts the icon in the tray, or updates its tooltip and menu.
        pub fn show_icon(&self, tip: &str, quit: &str) {
            let Some(state) = STATE.get() else { return };
            let added = {
                let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                let added = state.shown.is_some();
                state.shown = Some(Shown { tip: tip.to_string(), quit: quit.to_string() });
                added
            };
            let window = self.window as Handle;
            if !added || !notify(window, NIM_MODIFY, tip) {
                notify(window, NIM_ADD, tip);
            }
        }

        pub fn hide_icon(&self) {
            let Some(state) = STATE.get() else { return };
            let was = state.lock().unwrap_or_else(|e| e.into_inner()).shown.take();
            if was.is_some() {
                notify(self.window as Handle, NIM_DELETE, "");
            }
        }

        pub fn icon_shown(&self) -> bool {
            STATE
                .get()
                .map(|state| state.lock().unwrap_or_else(|e| e.into_inner()).shown.is_some())
                .unwrap_or(false)
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            self.hide_icon();
        }
    }
}

#[cfg(not(windows))]
impl Tray {
    pub fn start() -> Option<Tray> {
        None
    }
    pub fn show_icon(&self, _tip: &str, _quit: &str) {}
    pub fn hide_icon(&self) {}
    pub fn icon_shown(&self) -> bool {
        false
    }
}

#[cfg(not(windows))]
pub fn show_running_instance() -> bool {
    false
}
