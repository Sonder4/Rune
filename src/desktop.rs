//! The Rune window: the access key, the ChatGPT app and the route on one screen.
//!
//! Long steps (activation, ChatGPT install, the ChatGPT session itself) run on worker
//! threads and write into `View`; a UI timer copies `View` into the window.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use slint::{CloseRequestResponse, ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};

use crate::card::{self, Card, CardFile};
use crate::cardview::{self, Confetti, Event, Scene};
use crate::float::{Float, FloatEvent, Spot};
use crate::{chatgpt, AppConfig, KEY_PROFILE_ID, KEY_PROXY_ID};

slint::include_modules!();

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Task {
    #[default]
    Idle,
    Activating,
    Installing,
    /// Opening the route and starting ChatGPT.
    Launching,
    /// ChatGPT is running through the route; ends when ChatGPT exits.
    Running,
    UpdatingRune,
    /// Installing or updating Google Chrome.
    Chrome,
}

#[derive(Default)]
struct View {
    task: Task,
    /// The installed-app scan has finished at least once.
    scanned: bool,
    scanning: bool,
    installed: Option<String>,
    latest: Option<String>,
    latest_failed: bool,
    install_failed: bool,
    /// ChatGPT is running but was not started by this Rune.
    outside_running: bool,
    status: String,
    status_error: bool,
    progress: Option<f32>,
    rune_update: Option<String>,
    /// Set when a key was saved, so the window leaves key editing.
    key_saved: bool,
    /// Start ChatGPT (installing it first if needed) as soon as Rune is free.
    launch_pending: bool,
    /// The running install was started by `launch_pending`; launch when it is done.
    launch_after_install: bool,
    /// Something worth a little confetti happened on the main page.
    celebrate: bool,
    /// The PowerShell 7 scripts run in (version, Rune's own copy); `None` until the
    /// first lookup, `Some(None)` when there is none yet.
    shell: Option<Option<(String, bool)>>,
    /// The Windows PowerShell version, shown while there is no PowerShell 7.
    windows_shell: Option<String>,
    shell_busy: bool,
    /// What the PowerShell setup is doing, or why it failed.
    shell_status: String,
    shell_failed: bool,
    /// The Chrome scan has finished at least once.
    chrome_scanned: bool,
    chrome_scanning: bool,
    chrome: Option<crate::chrome::Installed>,
    chrome_latest: Option<String>,
    /// Closing a ChatGPT that Rune did not start.
    closing: bool,
    /// The running orb was clicked: close ChatGPT, then quit Rune.
    quitting: bool,
    /// A flash card dropped on the window or picked in the file dialog.
    open_card: Option<PathBuf>,
    /// When ChatGPT started running through the route.
    running_since: Option<Instant>,
}

struct Shared {
    config: Mutex<AppConfig>,
    config_path: PathBuf,
    view: Mutex<View>,
}

impl Shared {
    fn view(&self) -> MutexGuard<'_, View> {
        self.view.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn config(&self) -> AppConfig {
        self.config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn config_dir(&self) -> PathBuf {
        self.config_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Starts `task` unless another one is under way.
    fn begin(&self, task: Task, status: &str) -> bool {
        let mut view = self.view();
        if view.task != Task::Idle {
            return false;
        }
        view.task = task;
        view.status = String::from(status);
        view.status_error = false;
        view.progress = None;
        true
    }

    fn progress(&self, status: &str, fraction: Option<f32>) {
        let mut view = self.view();
        view.status = String::from(status);
        view.status_error = false;
        view.progress = fraction;
    }

    fn finish(&self, result: Result<String, String>) {
        let mut view = self.view();
        view.task = Task::Idle;
        view.progress = None;
        let (status, error) = match result {
            Ok(message) => (message, false),
            Err(message) => (message, true),
        };
        view.status = status;
        view.status_error = error;
    }
}

/// Opens the Rune window; `card` is a flash card file to show first.
pub fn run(card: Option<PathBuf>) -> Result<(), String> {
    let config_path = crate::config_path()?;
    let config_dir = config_path.parent().map(Path::to_path_buf).unwrap_or_default();
    let card = card.map(|path| std::path::absolute(&path).unwrap_or(path));
    if !win::claim_single_instance() {
        // Hand the card to the Rune window that is already open.
        if let Some(card) = card {
            let _ = fs::create_dir_all(&config_dir);
            fs::write(config_dir.join(PENDING_CARD), card.to_string_lossy().as_bytes())
                .map_err(|error| format!("pass the card to the open Rune window: {error}"))?;
        }
        return Ok(());
    }
    let _ = fs::remove_file(config_dir.join(PENDING_CARD));
    if let Ok(exe) = std::env::current_exe() {
        thread::spawn(move || win::register_card_type(&exe.to_string_lossy()));
    }
    crate::sysproxy::recover_stale();
    let shared = Arc::new(Shared {
        config: Mutex::new(crate::load_config()?),
        config_path,
        view: Mutex::new(View::default()),
    });

    let ui = MainWindow::new().map_err(|error| format!("open the Rune window: {error}"))?;
    ui.set_version_text(format!("v{}", env!("CARGO_PKG_VERSION")).into());
    ui.on_activate_key({
        let shared = Arc::clone(&shared);
        move |key| start_activation(&shared, key.to_string())
    });
    ui.on_primary_clicked({
        let shared = Arc::clone(&shared);
        move || {
            if shared.view().task == Task::Running {
                stop_and_quit(&shared);
                return;
            }
            let needs_install = {
                let view = shared.view();
                view.scanned && (view.installed.is_none() || chatgpt_outdated(&view))
            };
            if needs_install {
                shared.view().launch_after_install = true;
                start_install(&shared);
            } else {
                start_launch(&shared);
            }
        }
    });
    ui.on_app_action_clicked({
        let shared = Arc::clone(&shared);
        move |action| match action.as_str() {
            ACTION_UPDATE => start_install(&shared),
            ACTION_STORE_UPDATE => start_install(&shared),
            ACTION_STORE => crate::open_browser(&chatgpt::store_url()),
            _ => {}
        }
    });
    ui.on_chrome_action_clicked({
        let shared = Arc::clone(&shared);
        move || start_chrome(&shared)
    });
    ui.on_shell_action_clicked({
        let shared = Arc::clone(&shared);
        move || spawn_powershell(&shared)
    });
    ui.on_extra_clicked({
        let shared = Arc::clone(&shared);
        move || close_outside_chatgpt(&shared)
    });
    ui.on_rune_update_clicked({
        let shared = Arc::clone(&shared);
        move || start_rune_update(&shared)
    });
    ui.on_pick_card({
        let shared = Arc::clone(&shared);
        let picking = Arc::new(std::sync::atomic::AtomicBool::new(false));
        move || {
            use std::sync::atomic::Ordering;
            if picking.swap(true, Ordering::SeqCst) {
                return;
            }
            let owner = win::own_foreground_window();
            let shared = Arc::clone(&shared);
            let picking = Arc::clone(&picking);
            thread::spawn(move || {
                if let Some(path) = win::pick_card_file(owner) {
                    shared.view().open_card = Some(path);
                }
                picking.store(false, Ordering::SeqCst);
            });
        }
    });
    watch_dropped_files(&ui, &shared);
    ui.on_drag_window({
        let weak = ui.as_weak();
        move || {
            use slint::winit_030::WinitWindowAccessor;
            if let Some(ui) = weak.upgrade() {
                ui.window().with_winit_window(|window| {
                    let _ = window.drag_window();
                });
            }
        }
    });
    let tray = Rc::new(crate::tray::Tray::start());
    ui.on_minimize_clicked({
        let weak = ui.as_weak();
        let shared = Arc::clone(&shared);
        let tray = Rc::clone(&tray);
        move || {
            if let Some(ui) = weak.upgrade() {
                // With a tray icon available, minimizing always goes to the tray.
                match tray.as_ref() {
                    Some(tray) => hide_to_tray(&ui, &shared, tray),
                    None => ui.window().set_minimized(true),
                }
            }
        }
    });
    ui.on_close_clicked({
        let shared = Arc::clone(&shared);
        let weak = ui.as_weak();
        let tray = Rc::clone(&tray);
        move || {
            if let Some(ui) = weak.upgrade() {
                if !keep_open(&ui, &shared, tray.as_ref().as_ref()) {
                    let _ = slint::quit_event_loop();
                }
            }
        }
    });
    ui.window().on_close_requested({
        let shared = Arc::clone(&shared);
        let weak = ui.as_weak();
        let tray = Rc::clone(&tray);
        move || match weak.upgrade() {
            Some(ui) if keep_open(&ui, &shared, tray.as_ref().as_ref()) => {
                CloseRequestResponse::KeepWindowShown
            }
            _ => {
                let _ = slint::quit_event_loop();
                CloseRequestResponse::HideWindow
            }
        }
    });
    let cards = Rc::new(RefCell::new(CardUi::new(&shared)));
    ui.on_card_pointer({
        let cards = Rc::clone(&cards);
        let weak = ui.as_weak();
        move |kind, x, y| {
            let (Ok(mut cards), Some(ui)) = (cards.try_borrow_mut(), weak.upgrade()) else {
                return;
            };
            if cards.floating != Floating::No {
                return;
            }
            cards.last_pointer = Instant::now();
            cards.scene.pointer(kind, x, y);
            // Dragged past the window's edge: the card goes out onto the desktop.
            let (wx, wy) = (x, y + CANVAS_TOP);
            let outside = wx < -12.0 || wy < -12.0 || wx > WINDOW_WIDTH + 12.0 || wy > WINDOW_HEIGHT + 12.0;
            if kind == cardview::POINTER_MOVE && cards.scene.dragging() && outside {
                float_card(&ui, &mut cards);
            }
        }
    });
    ui.on_card_float({
        let cards = Rc::clone(&cards);
        let weak = ui.as_weak();
        move || {
            let (Ok(mut cards), Some(ui)) = (cards.try_borrow_mut(), weak.upgrade()) else {
                return;
            };
            cards.last_pointer = Instant::now();
            if cards.floating == Floating::Out {
                if let Some(float) = &cards.float {
                    float.recall();
                }
            } else {
                float_card(&ui, &mut cards);
            }
        }
    });
    ui.on_card_flip({
        let cards = Rc::clone(&cards);
        move || {
            if let Ok(mut cards) = cards.try_borrow_mut() {
                cards.last_pointer = Instant::now();
                cards.scene.flip();
            }
        }
    });
    ui.on_audio_control({
        let cards = Rc::clone(&cards);
        move |step| {
            if let Ok(mut cards) = cards.try_borrow_mut() {
                if cards.screen == 1 {
                    cards.player.control(step);
                }
            }
        }
    });
    ui.on_card_primary_clicked({
        let cards = Rc::clone(&cards);
        let shared = Arc::clone(&shared);
        move || {
            if let Ok(mut cards) = cards.try_borrow_mut() {
                card_primary(&shared, &mut cards);
            }
        }
    });
    ui.on_card_later({
        let cards = Rc::clone(&cards);
        move || {
            if let Ok(mut cards) = cards.try_borrow_mut() {
                if !cards.scene.busy() {
                    if cards.floating != Floating::No {
                        if let Some(float) = &cards.float {
                            float.recall();
                        }
                    }
                    cards.screen = 0;
                }
            }
        }
    });
    ui.on_open_card({
        let cards = Rc::clone(&cards);
        let shared = Arc::clone(&shared);
        let weak = ui.as_weak();
        move || {
            let (Ok(mut cards), Some(ui)) = (cards.try_borrow_mut(), weak.upgrade()) else {
                return;
            };
            if cards.card.is_some() {
                cards.reshow(&shared);
            } else {
                let saved = shared.config_dir().join(SAVED_CARD);
                open_card(&ui, &mut cards, saved);
            }
        }
    });
    if let Some(path) = card {
        open_card(&ui, &mut cards.borrow_mut(), path);
    }

    render(&ui, &shared);
    let frames = Timer::default();
    {
        let weak = ui.as_weak();
        let shared = Arc::clone(&shared);
        let cards = Rc::clone(&cards);
        let mut started = false;
        frames.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            if let (Some(ui), Ok(mut cards)) = (weak.upgrade(), cards.try_borrow_mut()) {
                frame(&ui, &shared, &mut cards);
                // Opening a viewing card from Explorer should work entirely offline.
                if !started && (cards.screen == 0 || cards.key.is_some()) {
                    started = true;
                    spawn_scan(&shared);
                    spawn_powershell(&shared);
                    spawn_chrome_scan(&shared);
                    spawn_rune_update_check(&shared);
                    spawn_running_watch(&shared);
                }
            }
        });
    }
    let timer = Timer::default();
    {
        let weak = ui.as_weak();
        let shared = Arc::clone(&shared);
        let tray = Rc::clone(&tray);
        let mut seen = TraySeen::default();
        timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
            if let Some(ui) = weak.upgrade() {
                if let Some(tray) = tray.as_ref() {
                    sync_tray(&ui, &shared, tray, &mut seen);
                }
                render(&ui, &shared);
            }
        });
    }
    // Hiding the window (to the tray) must not end the program; quitting is explicit.
    ui.show().map_err(|error| format!("open the Rune window: {error}"))?;
    let result = slint::run_event_loop_until_quit();
    drop(tray);
    result.map_err(|error| format!("run the Rune window: {error}"))
}

/// What `sync_tray` remembers between ticks.
#[derive(Default)]
struct TraySeen {
    running: bool,
    /// The window went to the tray for the current ChatGPT session.
    hid_for_run: bool,
    tip: String,
    /// When the window last came back from the tray.
    shown_at: Option<Instant>,
    /// Where the window was while it was last on screen; a window minimized before
    /// it was hidden would otherwise come back at Windows' off-screen minimized spot.
    last_position: Option<slint::PhysicalPosition>,
}

/// How long the window shows "运行中" before it goes to the tray.
const TRAY_AFTER: Duration = Duration::from_millis(1500);

/// Sends the window to the tray once ChatGPT is running, brings it back when ChatGPT
/// exits, and handles the tray icon's clicks.
fn sync_tray(ui: &MainWindow, shared: &Arc<Shared>, tray: &crate::tray::Tray, seen: &mut TraySeen) {
    use crate::tray::TrayEvent;
    while let Some(event) = tray.poll() {
        match event {
            TrayEvent::Show => {
                show_from_tray(ui, tray, seen.last_position);
                seen.shown_at = Some(Instant::now());
            }
            TrayEvent::Quit => {
                let task = shared.view().task;
                match task {
                    Task::Running => stop_and_quit(shared),
                    Task::Idle => {
                        tray.hide_icon();
                        let _ = slint::quit_event_loop();
                    }
                    // Installing or similar: show why Rune cannot quit yet.
                    _ => {
                        show_from_tray(ui, tray, seen.last_position);
                        seen.shown_at = Some(Instant::now());
                    }
                }
            }
        }
    }
    let window = ui.window();
    if window.is_visible() && !window.is_minimized() {
        let position = window.position();
        if position.x > -10000 && position.y > -10000 {
            seen.last_position = Some(position);
        }
    }
    // Minimized some other way (the taskbar button, Win+Down): go to the tray instead.
    // Right after coming back, the window may still report minimized for a moment.
    let settled = seen.shown_at.map_or(true, |at| at.elapsed() >= Duration::from_millis(800));
    if settled && ui.window().is_minimized() && !tray.icon_shown() {
        hide_to_tray(ui, shared, tray);
    }
    let (running, since, quitting) = {
        let view = shared.view();
        (view.task == Task::Running, view.running_since, view.quitting)
    };
    if running && !seen.hid_for_run && since.is_some_and(|since| since.elapsed() >= TRAY_AFTER) {
        seen.hid_for_run = true;
        if !quitting {
            hide_to_tray(ui, shared, tray);
        }
    }
    if !running {
        seen.hid_for_run = false;
        // ChatGPT was closed some other way: come back so the user sees it.
        if seen.running && !quitting && tray.icon_shown() {
            show_from_tray(ui, tray, seen.last_position);
        }
    }
    seen.running = running;
    if tray.icon_shown() {
        let (tip, quit) = tray_text(shared);
        if tip != seen.tip {
            tray.show_icon(&tip, &quit);
            seen.tip = tip;
        }
    }
}

fn tray_text(shared: &Shared) -> (String, String) {
    let view = shared.view();
    match view.task {
        Task::Running if view.quitting => (String::from("Rune · 正在关闭 ChatGPT"), String::from("退出")),
        Task::Running => (String::from("Rune · ChatGPT 运行中"), String::from("关闭 ChatGPT 并退出")),
        Task::Idle => (String::from("Rune"), String::from("退出 Rune")),
        _ => (String::from("Rune · 请稍候"), String::from("退出")),
    }
}

fn hide_to_tray(ui: &MainWindow, shared: &Shared, tray: &crate::tray::Tray) {
    let (tip, quit) = tray_text(shared);
    tray.show_icon(&tip, &quit);
    let _ = ui.hide();
}

fn show_from_tray(ui: &MainWindow, tray: &crate::tray::Tray, position: Option<slint::PhysicalPosition>) {
    use slint::winit_030::WinitWindowAccessor;
    tray.hide_icon();
    let _ = ui.show();
    ui.window().set_minimized(false);
    ui.window().set_size(slint::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT));
    if let Some(position) = position {
        ui.window().set_position(position);
    }
    ui.window().with_winit_window(|window| {
        window.set_visible(true);
        window.focus_window();
    });
}

const ACTION_UPDATE: &str = "更新";
const ACTION_STORE_UPDATE: &str = "通过商店更新";
const ACTION_STORE: &str = "去 Microsoft Store";
const ACTION_RETRY: &str = "重试";
const ACTION_INSTALL: &str = "安装";
const ACTION_CHECK: &str = "检查更新";

fn render(ui: &MainWindow, shared: &Arc<Shared>) {
    // ChatGPT has exited and the route is closed: the user asked Rune to quit too.
    if shared.view().quitting && shared.view().task == Task::Idle {
        let _ = ui.hide();
        let _ = slint::quit_event_loop();
        return;
    }
    // A redeemed card asked to start ChatGPT once Rune is free.
    let pending = {
        let mut view = shared.view();
        let ready = view.launch_pending && view.task == Task::Idle && view.scanned;
        if ready {
            view.launch_pending = false;
        }
        (ready && !view.outside_running).then(|| view.installed.is_none())
    };
    match pending {
        Some(true) => {
            shared.view().launch_after_install = true;
            start_install(shared);
        }
        Some(false) => start_launch(shared),
        None => {}
    }

    let (activated, key_label) = {
        let config = shared.config.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let label = config
            .proxies
            .iter()
            .find(|proxy| proxy.id == KEY_PROXY_ID)
            .and_then(|proxy| proxy.proxy_username.clone())
            .map(|name| format!("{name}-····"))
            .unwrap_or_default();
        (crate::key_activated(&config), label)
    };
    let mut view = shared.view();
    if view.key_saved {
        view.key_saved = false;
        ui.set_editing_key(false);
    }
    let idle = view.task == Task::Idle;
    let newer = chatgpt_outdated(&view);

    let app_text = match (&view.installed, &view.latest) {
        _ if !view.scanned => String::from("检查中"),
        (Some(installed), Some(latest)) if newer => format!("{installed} → {latest}"),
        (Some(installed), Some(_)) => format!("{installed} · 最新"),
        (Some(installed), None) => installed.clone(),
        (None, _) => String::from("未安装"),
    };
    let app_action = if !idle || view.scanning {
        ""
    } else if view.install_failed {
        ACTION_STORE
    } else if newer {
        ACTION_UPDATE
    } else if view.scanned && view.latest_failed {
        ACTION_STORE_UPDATE
    } else {
        ""
    };

    let shell_text = shell_text(&view);
    let shell_action = if view.shell_failed && !view.shell_busy {
        ACTION_RETRY
    } else {
        ""
    };

    let (chrome_text, mut chrome_action) = chrome_row(&view);
    if !idle || view.chrome_scanning {
        chrome_action = "";
    }

    let (primary_text, primary_enabled) = match view.task {
        Task::Activating => ("正在验证密钥…", false),
        Task::Installing if view.installed.is_some() => ("正在更新 ChatGPT…", false),
        Task::Installing => ("正在安装 ChatGPT…", false),
        Task::Launching => ("正在启动…", false),
        Task::Running => ("ChatGPT 运行中", false),
        Task::UpdatingRune => ("正在更新 Rune…", false),
        Task::Chrome if view.chrome.is_some() => ("正在更新 Chrome…", false),
        Task::Chrome => ("正在安装 Chrome…", false),
        Task::Idle if view.scanned && view.installed.is_none() => ("安装并启动 ChatGPT", activated),
        Task::Idle => (
            "启动 ChatGPT",
            activated && view.scanned && !view.outside_running,
        ),
    };
    let extra_action = if idle && view.outside_running && !view.closing {
        "关闭正在运行的 ChatGPT"
    } else {
        ""
    };

    let (status, status_error) = if view.task == Task::Running && !view.quitting && !view.status_error {
        // The button already says ChatGPT is running.
        (String::from("已连接 Rune 线路"), false)
    } else if !view.status.is_empty() {
        (view.status.clone(), view.status_error)
    } else if idle && view.outside_running {
        (
            String::from("ChatGPT 已经在运行，但没有走 Rune 线路。先关闭它，再从这里启动。"),
            false,
        )
    } else {
        (String::new(), false)
    };

    let (progress_mode, progress) = match (view.task, view.progress) {
        (_, Some(fraction)) => (1, fraction.clamp(0.0, 1.0)),
        (Task::Idle | Task::Running, None) => (0, 0.0),
        (_, None) => (2, 0.0),
    };

    if view.task == Task::Running {
        view.running_since.get_or_insert_with(Instant::now);
    } else {
        view.running_since = None;
    }
    let orb = orb(&view, activated, newer);
    ui.set_orb_label(orb.label.into());
    ui.set_orb_sub(orb.sub.into());
    ui.set_orb_mode(orb.mode);
    ui.set_orb_enabled(orb.enabled);
    // Only what needs the user; ChatGPT is installed or updated on launch anyway.
    let attention = view.install_failed
        || (view.shell_failed && !view.shell_busy)
        || view.rune_update.is_some();
    ui.set_attention(attention);

    ui.set_activated(activated);
    ui.set_key_label(key_label.into());
    ui.set_key_busy(view.task == Task::Activating);
    ui.set_app_text(app_text.into());
    ui.set_app_action(app_action.into());
    ui.set_chrome_text(chrome_text.into());
    ui.set_chrome_action(chrome_action.into());
    ui.set_shell_text(shell_text.into());
    ui.set_shell_action(shell_action.into());
    ui.set_primary_text(primary_text.into());
    ui.set_primary_enabled(primary_enabled);
    ui.set_extra_action(extra_action.into());
    ui.set_status(status.into());
    ui.set_status_error(status_error);
    ui.set_progress_mode(progress_mode);
    ui.set_progress(progress);
    ui.set_rune_update(
        view.rune_update
            .as_ref()
            .filter(|_| idle)
            .map(|tag| format!("更新到 {tag}"))
            .unwrap_or_default()
            .into(),
    );
}

/// While Rune is in the middle of something, closing the window only minimizes it and
/// says why; returns whether the window stays.
fn keep_open(ui: &MainWindow, shared: &Shared, tray: Option<&crate::tray::Tray>) -> bool {
    let mut view = shared.view();
    if view.task == Task::Running {
        if let Some(tray) = tray {
            drop(view);
            hide_to_tray(ui, shared, tray);
            return true;
        }
    }
    let reason = match view.task {
        Task::Launching | Task::Running => {
            "ChatGPT 还在通过 Rune 运行，Rune 已缩到任务栏。先退出 ChatGPT，再关闭 Rune。"
        }
        Task::Installing => "正在安装 ChatGPT，Rune 已缩到任务栏。完成后再关闭。",
        Task::Chrome => "正在安装 Chrome，Rune 已缩到任务栏。完成后再关闭。",
        Task::Activating | Task::UpdatingRune => "请稍等，当前步骤完成后再关闭。",
        Task::Idle => return false,
    };
    view.status = String::from(reason);
    view.status_error = false;
    drop(view);
    ui.window().set_minimized(true);
    true
}

/// The installed ChatGPT is older than the latest one.
fn chatgpt_outdated(view: &View) -> bool {
    match (&view.installed, &view.latest) {
        (Some(installed), Some(latest)) => {
            chatgpt::compare_versions(installed, latest) == std::cmp::Ordering::Less
        }
        _ => false,
    }
}

/// What the launch button on the main page shows.
struct OrbView {
    label: String,
    sub: String,
    /// See `Orb` in rune.slint: 0 ready, 1 progress, 2 busy, 3 running.
    mode: i32,
    enabled: bool,
}

fn orb(view: &View, activated: bool, newer: bool) -> OrbView {
    let busy = |label: &str, sub: &str| {
        let sub = match view.progress {
            Some(fraction) => format!("{}%", (fraction.clamp(0.0, 1.0) * 100.0).round()),
            None => String::from(sub),
        };
        OrbView {
            label: String::from(label),
            sub,
            mode: if view.progress.is_some() { 1 } else { 2 },
            enabled: false,
        }
    };
    let ready = |label: &str, sub: &str, enabled: bool| OrbView {
        label: String::from(label),
        sub: String::from(sub),
        mode: 0,
        enabled,
    };
    match view.task {
        Task::Activating => busy("验证中", "密钥"),
        Task::Installing if view.installed.is_some() => busy("更新中", "ChatGPT"),
        Task::Installing => busy("安装中", "ChatGPT"),
        Task::Launching => busy("连接中", "线路"),
        Task::Running if view.quitting => busy("关闭中", "ChatGPT"),
        Task::Running => {
            let seconds = view.running_since.map(|since| since.elapsed().as_secs()).unwrap_or(0);
            OrbView {
                label: String::from("运行中"),
                sub: format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60),
                mode: 3,
                enabled: true,
            }
        }
        Task::UpdatingRune => busy("更新中", "Rune"),
        Task::Chrome if view.chrome.is_some() => busy("更新中", "Chrome"),
        Task::Chrome => busy("安装中", "Chrome"),
        Task::Idle if !view.scanned => OrbView { mode: 2, ..ready("自检中", "请稍候", false) },
        Task::Idle if view.outside_running || view.closing => ready("启动", "先关闭 ChatGPT", false),
        Task::Idle if view.installed.is_none() => ready("启动", "先安装 ChatGPT", activated),
        Task::Idle if newer => ready("启动", "先更新 ChatGPT", activated),
        Task::Idle => ready("启动", "ChatGPT", activated),
    }
}

/// Files dragged over the window: a flash card is opened when dropped.
fn watch_dropped_files(ui: &MainWindow, shared: &Arc<Shared>) {
    use slint::winit_030::winit::event::WindowEvent;
    use slint::winit_030::{EventResult, WinitWindowAccessor};

    let weak = ui.as_weak();
    let shared = Arc::clone(shared);
    ui.window().on_winit_window_event(move |_, event| {
        let Some(ui) = weak.upgrade() else {
            return EventResult::Propagate;
        };
        match event {
            WindowEvent::HoveredFile(path) => {
                ui.set_drop_ok(card::is_card_path(&path.to_string_lossy()));
                ui.set_drop_hover(true);
            }
            WindowEvent::HoveredFileCancelled => ui.set_drop_hover(false),
            WindowEvent::DroppedFile(path) => {
                ui.set_drop_hover(false);
                let mut view = shared.view();
                if card::is_card_path(&path.to_string_lossy()) {
                    view.open_card = Some(path.clone());
                } else if view.task == Task::Idle {
                    view.status = String::from("请选择 .runecard 文件。");
                    view.status_error = true;
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

fn start_activation(shared: &Arc<Shared>, key: String) {
    if !shared.begin(Task::Activating, "正在通过 Rune 线路验证密钥…") {
        return;
    }
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let result = crate::activate_key(&shared.config(), &shared.config_dir(), &key).and_then(
            |config| {
                crate::save_config(&shared.config_path, &config)?;
                *shared.config.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
                Ok(())
            },
        );
        let result = result.map(|()| {
            let mut view = shared.view();
            view.key_saved = true;
            view.celebrate = true;
            if view.scanned && view.installed.is_none() {
                String::from("激活成功。点「启动」会先安装 ChatGPT。")
            } else {
                String::from("激活成功。")
            }
        });
        shared.finish(result);
    });
}

fn start_install(shared: &Arc<Shared>) {
    if !shared.begin(Task::Installing, "正在检查 ChatGPT 的最新版本…") {
        return;
    }
    let before = {
        let mut view = shared.view();
        view.install_failed = false;
        view.installed.clone()
    };
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let result = crate::ensure_latest_chatgpt(
            &shared.config(),
            &shared.config_dir(),
            &|status, fraction| shared.progress(status, fraction),
        );
        let installed = chatgpt::installed().map(|app| app.version);
        {
            let mut view = shared.view();
            view.install_failed = result.is_err();
            view.celebrate |= result.is_ok() && installed.is_some() && installed != before;
            view.launch_pending = result.is_ok() && view.launch_after_install;
            view.launch_after_install = false;
            view.installed = installed;
        }
        shared.finish(result);
    });
}

fn start_launch(shared: &Arc<Shared>) {
    let config = shared.config();
    if !crate::key_activated(&config) {
        shared.finish(Err(String::from("请先输入密钥并激活。")));
        return;
    }
    if !shared.begin(Task::Launching, "正在准备…") {
        return;
    }
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let result = crate::launch_profile(&config, KEY_PROFILE_ID, None, None, false, &|status| {
            let mut view = shared.view();
            view.status = String::from(status);
            view.status_error = false;
            if status.starts_with(crate::LAUNCHED) {
                view.task = Task::Running;
            }
        });
        // An update installed while Rune was closed changes the version.
        let installed = chatgpt::installed().map(|app| app.version);
        shared.view().installed = installed;
        shared.finish(result.map(|()| String::from("ChatGPT 已退出")));
    });
}

/// Closes the ChatGPT that Rune started; once the route has shut down, `render` quits.
fn stop_and_quit(shared: &Arc<Shared>) {
    {
        let mut view = shared.view();
        if view.quitting || view.task != Task::Running {
            return;
        }
        view.quitting = true;
        view.status = String::from("正在关闭 ChatGPT…");
        view.status_error = false;
    }
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        if let Err(error) = crate::close_chatgpt() {
            let mut view = shared.view();
            view.quitting = false;
            view.status = error;
            view.status_error = true;
        }
    });
}

fn close_outside_chatgpt(shared: &Arc<Shared>) {
    {
        let mut view = shared.view();
        if view.closing || view.task != Task::Idle {
            return;
        }
        view.closing = true;
        view.status = String::from("正在关闭 ChatGPT…");
        view.status_error = false;
    }
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let result = crate::close_chatgpt();
        let running = crate::chatgpt_running();
        let mut view = shared.view();
        view.closing = false;
        if view.task != Task::Idle {
            return;
        }
        view.outside_running = running;
        drop(view);
        shared.finish(result.map(|()| String::from("已关闭 ChatGPT，现在可以从这里启动了。")));
    });
}

/// Looks up the installed Chrome, then the latest stable version (directly; the route is
/// opened only when the user asks for an update).
fn spawn_chrome_scan(shared: &Arc<Shared>) {
    shared.view().chrome_scanning = true;
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let installed = crate::chrome::installed();
        {
            let mut view = shared.view();
            view.chrome = installed;
            view.chrome_scanned = true;
        }
        let latest = crate::chrome::latest(None).ok();
        let mut view = shared.view();
        view.chrome_latest = latest;
        view.chrome_scanning = false;
    });
}

fn start_chrome(shared: &Arc<Shared>) {
    if !shared.begin(Task::Chrome, "正在检查 Chrome 的最新版本…") {
        return;
    }
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let result = crate::ensure_chrome(
            &shared.config(),
            &shared.config_dir(),
            &|status, fraction| shared.progress(status, fraction),
        );
        let installed = crate::chrome::installed();
        let result = {
            let mut view = shared.view();
            view.celebrate |= result.is_ok() && installed.is_some() && installed != view.chrome;
            view.chrome = installed;
            result.map(|(message, latest)| {
                view.chrome_latest = Some(latest);
                message
            })
        };
        shared.finish(result);
    });
}

/// The Chrome row and its action: install when missing, update when Google has a newer
/// stable version, and check again when the latest version could not be looked up.
fn chrome_row(view: &View) -> (String, &'static str) {
    if !view.chrome_scanned {
        return (String::from("检查中"), "");
    }
    match (&view.chrome, &view.chrome_latest) {
        (Some(app), Some(latest)) if crate::chrome::needs_update(app, latest) => {
            (format!("{} → {latest}", app.current()), ACTION_UPDATE)
        }
        (Some(app), _) if app.pending.is_some() && !view.chrome_scanning && view.chrome_latest.is_some() => {
            (format!("{} · 重启后生效", app.current()), "")
        }
        (Some(app), Some(_)) => (format!("{} · 最新", app.version), ""),
        (Some(app), None) if view.chrome_scanning => (app.current().to_string(), ""),
        (Some(app), None) => (app.current().to_string(), ACTION_CHECK),
        (None, _) => (String::from("未安装"), ACTION_INSTALL),
    }
}

/// The PowerShell row: the version in use, and the download while Rune sets up its own
/// PowerShell 7. The quick look-ups before a download are not shown.
fn shell_text(view: &View) -> String {
    let current = match &view.shell {
        None => return String::from("检查中"),
        Some(Some((version, true))) => format!("{version} · 自带"),
        Some(Some((version, false))) => version.clone(),
        Some(None) => {
            let windows = view
                .windows_shell
                .as_deref()
                .map(|version| version.split('.').take(2).collect::<Vec<_>>().join("."))
                .unwrap_or_else(|| String::from("5.1"));
            format!("Windows PowerShell {windows}")
        }
    };
    let quiet = view.shell_status.is_empty()
        || view.shell_status.starts_with("正在查找")
        || view.shell_status.starts_with("正在检查");
    // The reason is shown under the start button; the row stays short.
    if view.shell_failed && matches!(view.shell, Some(None)) {
        format!("{current}\nPowerShell 7 没装上，暂时用它")
    } else if view.shell_failed {
        format!("{current}\n更新没有完成，继续用这个版本")
    } else if view.shell_busy && !quiet {
        // The row is labelled PowerShell already; this keeps a download on one line.
        format!("{current}\n{}", view.shell_status.replace("PowerShell ", ""))
    } else {
        current
    }
}

/// Finds PowerShell 7 for Rune's scripts, and downloads or updates Rune's own copy when
/// the computer has none (see `crate::ensure_powershell`).
fn spawn_powershell(shared: &Arc<Shared>) {
    {
        let mut view = shared.view();
        if view.shell_busy {
            return;
        }
        view.shell_busy = true;
        view.shell_failed = false;
        view.shell_status.clear();
    }
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let windows = crate::pwsh::windows_version();
        let found = crate::pwsh::selected().map(|shell| (shell.version, shell.bundled));
        {
            let mut view = shared.view();
            view.windows_shell = windows;
            view.shell = Some(found);
        }
        let result = crate::ensure_powershell(&shared.config(), &|status, _| {
            shared.view().shell_status = String::from(status);
        });
        let selected = crate::pwsh::selected().map(|shell| (shell.version, shell.bundled));
        let mut view = shared.view();
        view.shell = Some(selected);
        view.shell_busy = false;
        view.shell_failed = result.is_err();
        view.shell_status = result
            .err()
            .map(|error| chatgpt::first_line(&error))
            .unwrap_or_default();
    });
}

fn spawn_scan(shared: &Arc<Shared>) {
    {
        let mut view = shared.view();
        if view.scanning {
            return;
        }
        view.scanning = true;
        view.latest_failed = false;
    }
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let installed = chatgpt::installed().map(|app| app.version);
        {
            let mut view = shared.view();
            view.installed = installed;
            view.scanned = true;
        }
        let latest = chatgpt::latest();
        let mut view = shared.view();
        view.scanning = false;
        match latest {
            Ok(release) => view.latest = Some(release.version),
            Err(_) => view.latest_failed = true,
        }
    });
}

/// Tracks a ChatGPT that runs outside Rune: it would not use the route, and Rune cannot
/// start a second one, so the window offers to close it.
fn spawn_running_watch(shared: &Arc<Shared>) {
    let shared = Arc::clone(shared);
    thread::spawn(move || loop {
        let watching = matches!(shared.view().task, Task::Idle | Task::Activating);
        if watching {
            let running = crate::chatgpt_running();
            let mut view = shared.view();
            if matches!(view.task, Task::Idle | Task::Activating) {
                view.outside_running = running;
            }
        } else {
            shared.view().outside_running = false;
        }
        thread::sleep(Duration::from_secs(2));
    });
}

// Keep long-running tray sessions informed without interrupting ChatGPT.
const UPDATE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const UPDATE_RETRY: Duration = Duration::from_secs(15 * 60);

fn spawn_rune_update_check(shared: &Arc<Shared>) {
    if !cfg!(windows) || !shared.config().auto_update {
        return;
    }
    let weak = Arc::downgrade(shared);
    thread::spawn(move || {
        while let Some(shared) = weak.upgrade() {
            let config = shared.config();
            if !config.auto_update {
                return;
            }
            let delay = match crate::latest_release(&config.github_repo) {
                Ok(release) => {
                    let newer = crate::version_key(&release.tag)
                        > crate::version_key(env!("CARGO_PKG_VERSION"));
                    shared.view().rune_update = newer.then_some(release.tag);
                    UPDATE_INTERVAL
                }
                Err(_) => UPDATE_RETRY,
            };
            drop(shared);
            thread::sleep(delay);
        }
    });
}

fn start_rune_update(shared: &Arc<Shared>) {
    if !shared.begin(Task::UpdatingRune, "正在下载新版 Rune…") {
        return;
    }
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let result = crate::latest_release(&shared.config().github_repo).and_then(|release| {
            if crate::version_key(&release.tag) <= crate::version_key(env!("CARGO_PKG_VERSION")) {
                shared.view().rune_update = None;
                return Err(String::from("当前没有可安装的新版 Rune。"));
            }
            let source = crate::download_update_asset(&release.asset_url)?;
            crate::schedule_self_update(&source, &[])
        });
        match result {
            // The updater replaces rune.exe once this process has exited, then reopens it.
            Ok(()) => {
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
            }
            Err(error) => shared.finish(Err(format!("Rune 更新失败：{error}"))),
        }
    });
}

// ---------------------------------------------------------------------------------------
// The flash card page

/// The card canvas and the window, in logical pixels (see ui/rune.slint).
const CANVAS_WIDTH: f32 = 330.0;
const CANVAS_HEIGHT: f32 = 340.0;
/// The card canvas's top edge in the window; it sits at the window's left edge.
const CANVAS_TOP: f32 = 40.0;
const WINDOW_WIDTH: f32 = 620.0;
const WINDOW_HEIGHT: f32 = 392.0;
/// The card's width on the canvas at rest; matches the loading placeholder.
const CARD_WIDTH: f32 = 198.0;
/// A redeemed card is kept here so the main page can show it again.
const SAVED_CARD: &str = "card.runecard";
/// A second rune.exe opened with a card leaves the card's path here.
const PENDING_CARD: &str = "pending-card";
/// How long the card stays on screen after a successful redeem.
const CELEBRATION: Duration = Duration::from_millis(1900);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardPhase {
    Loading,
    Viewing,
    /// Not redeemed yet.
    Ready,
    /// Its key is the one in use.
    Owned,
    Redeeming,
    Celebrating,
    /// Playing the exit, then going to ChatGPT.
    Leaving,
    Failed,
    /// The file could not be read.
    Broken,
}

impl CardPhase {
    fn interactive(self) -> bool {
        matches!(self, Self::Viewing | Self::Ready | Self::Owned | Self::Failed)
    }
}

/// Where the card is while it floats over the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Floating {
    No,
    /// Asked to float; Rune keeps drawing it until the floating copy is up.
    Lifting,
    Out,
}

struct Loaded {
    card: Card,
    /// Normalized access key. Never shown.
    key: Option<String>,
    tracks: Vec<card::Track>,
}

struct CardUi {
    screen: i32,
    phase: CardPhase,
    path: Option<PathBuf>,
    loading: Option<Receiver<Result<Loaded, String>>>,
    card: Option<Arc<Card>>,
    key: Option<String>,
    player: crate::audio::Player,
    headline: String,
    subline: String,
    accents: Vec<[u8; 3]>,
    scene: Scene,
    confetti: Confetti,
    fx_on: bool,
    message: String,
    redeem: Option<Receiver<Result<(), String>>>,
    redeem_error: String,
    hold_until: Option<Instant>,
    saved: bool,
    last_tick: Instant,
    last_render: Option<Instant>,
    last_pointer: Instant,
    last_poll: Instant,
    /// Fraction of the device resolution the card renders at; lowered on slow machines.
    render_scale: f32,
    /// The resting card is on screen at full resolution; nothing to draw until it moves.
    rested: bool,
    /// The card was dropped or picked on the main page: redeem it without a click.
    auto: bool,
    /// When to redeem (or launch with) the auto card, once it has been seen.
    auto_at: Option<Instant>,
    /// The frameless window has its shadow and rounded corners.
    framed: bool,
    /// The main page's background.
    flow: crate::flow::Flow,
    last_flow: Option<Instant>,
    /// The desktop overlay, started the first time the card floats.
    float: Option<Float>,
    floating: Floating,
}

impl CardUi {
    fn new(shared: &Shared) -> Self {
        let now = Instant::now();
        Self {
            screen: 0,
            phase: CardPhase::Loading,
            path: None,
            loading: None,
            card: None,
            key: None,
            player: crate::audio::Player::default(),
            headline: String::new(),
            subline: String::new(),
            accents: Vec::new(),
            scene: Scene::new(CANVAS_WIDTH, CANVAS_HEIGHT),
            confetti: Confetti::default(),
            fx_on: false,
            message: String::new(),
            redeem: None,
            redeem_error: String::new(),
            hold_until: None,
            saved: shared.config_dir().join(SAVED_CARD).is_file(),
            last_tick: now,
            last_render: None,
            last_pointer: now,
            last_poll: now,
            render_scale: 1.0,
            rested: false,
            auto: false,
            auto_at: None,
            framed: false,
            flow: crate::flow::Flow::default(),
            last_flow: None,
            float: None,
            floating: Floating::No,
        }
    }

    /// An absent card key must never match an unactivated profile.
    fn settled_phase(&self, shared: &Shared) -> CardPhase {
        let Some(key) = self.key.as_deref() else {
            return CardPhase::Viewing;
        };
        let config = shared.config.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if crate::active_key(&config) == Some(key) {
            CardPhase::Owned
        } else {
            CardPhase::Ready
        }
    }

    /// Shows the already loaded card again, intro included.
    fn reshow(&mut self, shared: &Shared) {
        if self.floating != Floating::No {
            self.screen = 1;
            return;
        }
        if self.phase.interactive() {
            self.phase = self.settled_phase(shared);
        }
        self.scene = Scene::new(CANVAS_WIDTH, CANVAS_HEIGHT);
        self.scene.show();
        self.screen = 1;
    }
}

fn open_card(ui: &MainWindow, cards: &mut CardUi, path: PathBuf) {
    if matches!(cards.phase, CardPhase::Redeeming | CardPhase::Celebrating | CardPhase::Leaving) {
        return;
    }
    if cards.floating != Floating::No {
        if let Some(float) = &cards.float {
            float.close();
        }
        cards.floating = Floating::No;
    }
    cards.screen = 1;
    cards.phase = CardPhase::Loading;
    cards.auto = false;
    cards.auto_at = None;
    cards.path = Some(path.clone());
    cards.card = None;
    cards.key = None;
    cards.player = crate::audio::Player::default();
    cards.rested = false;
    cards.headline = String::from("Card");
    cards.subline.clear();
    cards.message.clear();
    cards.scene = Scene::new(CANVAS_WIDTH, CANVAS_HEIGHT);
    ui.set_card_frame(Image::default());

    let texture_width = ((CARD_WIDTH * ui.window().scale_factor() * 1.6) as usize).clamp(320, 1080);
    let (sender, receiver) = mpsc::channel();
    cards.loading = Some(receiver);
    thread::spawn(move || {
        let result = CardFile::read(&path).and_then(|file| {
            let key = file.access_key()?;
            let card = Card::decode(&file, texture_width)?;
            Ok(Loaded { card, key, tracks: file.tracks })
        });
        let _ = sender.send(result);
    });
}

fn card_primary(shared: &Arc<Shared>, cards: &mut CardUi) {
    match cards.phase {
        CardPhase::Viewing => {
            cards.last_pointer = Instant::now();
            cards.scene.flip();
        }
        CardPhase::Ready | CardPhase::Failed => start_card_redeem(shared, cards),
        CardPhase::Owned => {
            if shared.view().task == Task::Idle && !cards.scene.busy() {
                cards.phase = CardPhase::Leaving;
                cards.scene.exit();
            }
        }
        CardPhase::Broken => cards.screen = 0,
        _ => {}
    }
}

fn start_card_redeem(shared: &Arc<Shared>, cards: &mut CardUi) {
    let Some(key) = cards.key.clone() else { return };
    if cards.scene.busy() || !shared.begin(Task::Activating, "正在兑换 Card…") {
        return;
    }
    cards.phase = CardPhase::Redeeming;
    cards.redeem_error.clear();
    cards.scene.spin();
    let (sender, receiver) = mpsc::channel();
    cards.redeem = Some(receiver);
    let source = cards.path.clone();
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let result = crate::activate_key(&shared.config(), &shared.config_dir(), &key).and_then(|config| {
            crate::save_config(&shared.config_path, &config)?;
            *shared.config.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = config;
            Ok(())
        });
        if result.is_ok() {
            shared.view().key_saved = true;
            // Keep the card so the main page can show it again.
            if let Some(source) = source {
                let target = shared.config_dir().join(SAVED_CARD);
                let same = match (fs::canonicalize(&source), fs::canonicalize(&target)) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                };
                if !same {
                    let _ = fs::copy(&source, &target);
                }
            }
        }
        shared.finish(result.clone().map(|()| String::from("Card 已兑换。")));
        let _ = sender.send(result);
    });
}

/// One display frame: card loading and redeem results, the scene, and confetti.
fn frame(ui: &MainWindow, shared: &Arc<Shared>, cards: &mut CardUi) {
    let now = Instant::now();
    let dt = now.duration_since(cards.last_tick).as_secs_f32();
    cards.last_tick = now;

    if now.duration_since(cards.last_poll) >= Duration::from_millis(250) {
        cards.last_poll = now;
        let pending = shared.config_dir().join(PENDING_CARD);
        if let Ok(text) = fs::read_to_string(&pending) {
            let _ = fs::remove_file(&pending);
            let path = PathBuf::from(text.trim());
            if !path.as_os_str().is_empty() {
                open_card(ui, cards, path);
            }
        }
    }

    if !cards.framed {
        cards.framed = frame_window(ui);
    }

    let dropped = shared.view().open_card.take();
    if let Some(path) = dropped {
        open_card(ui, cards, path);
        cards.auto = cards.phase == CardPhase::Loading;
    }

    let celebrate = std::mem::take(&mut shared.view().celebrate);
    if celebrate && cards.screen == 0 {
        cards.confetti.burst(WINDOW_WIDTH, WINDOW_HEIGHT, 90, &cardview::MONO);
    }

    if let Some(receiver) = &cards.loading {
        let result = match receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(String::from("Card 没有打开。"))),
        };
        if let Some(result) = result {
            cards.loading = None;
            match result {
                Ok(loaded) => {
                    let meta = &loaded.card.meta;
                    cards.headline = [&meta.headline, &meta.title]
                        .into_iter()
                        .find(|text| !text.is_empty())
                        .cloned()
                        .unwrap_or_else(|| String::from("Card"));
                    cards.subline = match (meta.to.is_empty(), meta.from.is_empty()) {
                        (false, false) => format!("{} · 给 {}，来自 {}", meta.subline, meta.to, meta.from),
                        (false, true) => format!("{} · 给 {}", meta.subline, meta.to),
                        (true, false) => format!("{} · 来自 {}", meta.subline, meta.from),
                        (true, true) => meta.subline.clone(),
                    }
                    .trim_start_matches(" · ")
                    .to_string();
                    cards.accents = meta.accents();
                    cards.key = loaded.key;
                    cards.player.tracks = loaded.tracks;
                    cards.card = Some(Arc::new(loaded.card));
                    cards.phase = cards.settled_phase(shared);
                    cards.scene.show();
                    if cards.auto && cards.key.is_some() {
                        cards.auto_at = Some(now + Duration::from_millis(1600));
                    }
                }
                Err(error) => {
                    cards.phase = CardPhase::Broken;
                    cards.message = error;
                }
            }
        }
    }

    if let Some(receiver) = &cards.redeem {
        if let Ok(result) = receiver.try_recv() {
            cards.redeem = None;
            cards.scene.resolve(result.is_ok());
            if let Err(error) = result {
                cards.redeem_error = error;
            }
        }
    }

    if cards.card.is_some() && cards.screen == 1 {
        match cards.scene.step(dt) {
            Some(Event::Settled { success: true }) => {
                cards.phase = CardPhase::Celebrating;
                cards.saved = true;
                cards.hold_until = Some(now + CELEBRATION);
                let mut colors = cards.accents.clone();
                colors.extend_from_slice(&cardview::MONO[..2]);
                cards.confetti.burst(WINDOW_WIDTH, WINDOW_HEIGHT, 130, &colors);
            }
            Some(Event::Settled { success: false }) => cards.phase = CardPhase::Failed,
            Some(Event::ExitDone) => {
                cards.screen = 0;
                cards.phase = CardPhase::Owned;
                cards.scene = Scene::new(CANVAS_WIDTH, CANVAS_HEIGHT);
                shared.view().launch_pending = true;
                render(ui, shared);
            }
            None => {}
        }
        if cards.phase == CardPhase::Celebrating && cards.hold_until.is_some_and(|until| now >= until) {
            cards.hold_until = None;
            cards.phase = CardPhase::Leaving;
            cards.scene.exit();
        }
    }

    // A dropped card: let it be seen for a moment, then redeem it, or go on to ChatGPT
    // when its key is already the one in use.
    if cards.screen == 1
        && cards.floating == Floating::No
        && cards.auto_at.is_some_and(|at| now >= at)
        && !cards.scene.busy()
    {
        let idle = shared.view().task == Task::Idle;
        match cards.phase {
            CardPhase::Ready | CardPhase::Owned if idle => {
                cards.auto_at = None;
                card_primary(shared, cards);
            }
            CardPhase::Ready | CardPhase::Owned => {}
            _ => cards.auto_at = None,
        }
    }
    if cards.screen != 1 {
        cards.auto_at = None;
        cards.player.stop();
    } else {
        cards.player.tick();
    }

    poll_float(ui, cards);
    render_flow(ui, shared, cards, now, dt);
    render_card_page(ui, shared, cards, now);
    render_confetti(ui, cards, dt);
}

/// Gives the frameless window the system shadow and, on Windows 11, rounded corners.
fn frame_window(ui: &MainWindow) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    ui.window()
        .with_winit_window(|window| {
            #[cfg(windows)]
            {
                use slint::winit_030::winit::platform::windows::WindowExtWindows;
                use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
                window.set_undecorated_shadow(true);
                if let Ok(handle) = window.window_handle() {
                    if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                        win::round_corners(handle.hwnd.get());
                    }
                }
            }
            #[cfg(not(windows))]
            let _ = window;
        })
        .is_some()
}

/// The main page's moving background, redrawn a few times a second while it is visible.
fn render_flow(ui: &MainWindow, shared: &Shared, cards: &mut CardUi, now: Instant, dt: f32) {
    let task = shared.view().task;
    let (speed, interval) = match task {
        Task::Idle => (1.0, 66),
        Task::Running => (1.6, 50),
        _ => (3.0, 33),
    };
    cards.flow.step(dt, speed);
    let hidden = cards.screen != 0
        || ui.get_show_details()
        || ui.window().is_minimized()
        || !ui.window().is_visible();
    if hidden {
        return;
    }
    if cards
        .last_flow
        .is_some_and(|last| now.duration_since(last) < Duration::from_millis(interval))
    {
        return;
    }
    cards.last_flow = Some(now);
    let scale = ui.window().scale_factor();
    let width = (WINDOW_WIDTH * scale).round() as u32;
    let height = (WINDOW_HEIGHT * scale).round() as u32;
    let activated = ui.get_activated();
    let look = crate::flow::Look {
        center: (WINDOW_WIDTH / 2.0, 168.0),
        radius: if activated { 118.0 } else { 172.0 },
        top: 48.0,
        bottom: WINDOW_HEIGHT + 40.0,
    };
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    cards
        .flow
        .render(width as usize, height as usize, scale, &look, buffer.make_mut_bytes());
    ui.set_flow_frame(Image::from_rgba8_premultiplied(buffer));
}

fn render_card_page(ui: &MainWindow, shared: &Shared, cards: &mut CardUi, now: Instant) {
    ui.set_screen(cards.screen);
    ui.set_has_card(cards.card.is_some() || cards.saved);
    if cards.screen != 1 {
        return;
    }

    let (task, outside) = {
        let view = shared.view();
        (view.task, view.outside_running)
    };
    let activated = crate::key_activated(&shared.config());
    let idle = task == Task::Idle;
    let (status, error, primary, enabled) = match cards.phase {
        CardPhase::Loading => ("正在展开 Card…".to_string(), false, "加载中", false),
        CardPhase::Viewing => ("纯观赏模式".to_string(), false, "翻面", true),
        CardPhase::Ready if !idle => ("Rune 正忙，完成后再兑换。".to_string(), false, "兑换", false),
        CardPhase::Ready if activated => ("兑换后会替换当前的密钥，并启动 ChatGPT。".to_string(), false, "兑换", true),
        CardPhase::Ready => ("兑换后自动启动 ChatGPT。".to_string(), false, "兑换", true),
        CardPhase::Owned if task == Task::Running => ("已兑换".to_string(), false, "ChatGPT 运行中", false),
        CardPhase::Owned if outside => (
            "ChatGPT 已经在运行，但没有走 Rune 线路。先关闭它。".to_string(),
            false,
            "启动 ChatGPT",
            false,
        ),
        CardPhase::Owned => ("已兑换".to_string(), false, "启动 ChatGPT", idle),
        CardPhase::Redeeming => ("正在验证…".to_string(), false, "正在兑换…", false),
        CardPhase::Celebrating => ("兑换成功".to_string(), false, "兑换成功", false),
        CardPhase::Leaving => ("正在进入 ChatGPT…".to_string(), false, "正在进入 ChatGPT…", false),
        CardPhase::Failed => (cards.redeem_error.clone(), true, "重新兑换", idle),
        CardPhase::Broken => (cards.message.clone(), true, "返回", true),
    };
    let (status, error, enabled) = if cards.floating == Floating::No {
        (status, error, enabled)
    } else {
        (String::from("Card 在桌面上，按 Esc 收回。"), false, false)
    };
    ui.set_audio_count(cards.player.tracks.len() as i32);
    if !cards.player.tracks.is_empty() {
        ui.set_audio_title(cards.player.title().into());
        ui.set_audio_playing(cards.player.playing());
        ui.set_audio_progress(cards.player.progress());
    }
    ui.set_card_headline(cards.headline.as_str().into());
    ui.set_card_subline(cards.subline.as_str().into());
    ui.set_card_status(status.into());
    ui.set_card_status_error(error);
    ui.set_card_primary(primary.into());
    ui.set_card_primary_enabled(enabled);
    ui.set_card_loading(cards.phase == CardPhase::Loading);
    ui.set_card_viewing(cards.phase == CardPhase::Viewing);
    ui.set_card_can_float(cfg!(windows));
    ui.set_card_links(cards.floating == Floating::No && cards.phase.interactive());
    if cards.floating == Floating::Out {
        return;
    }

    let Some(card) = &cards.card else {
        return;
    };
    if ui.window().is_minimized() || !ui.window().is_visible() || !cards.scene.visible() {
        return;
    }
    // A resting card is drawn once, sharp, and then left alone: an open but unattended
    // card page costs no CPU.
    let still = cards.scene.still();
    if still && cards.rested {
        return;
    }
    // The idle orbit is slow: 30 frames a second is plenty and halves the work.
    let lively = cards.scene.busy() || now.duration_since(cards.last_pointer) < Duration::from_secs(1);
    let interval = Duration::from_millis(if lively { 15 } else { 32 });
    if !still && cards.last_render.is_some_and(|last| now.duration_since(last) < interval) {
        return;
    }
    cards.last_render = Some(now);
    cards.rested = still;

    let scale = ui.window().scale_factor() * if still { 1.0 } else { cards.render_scale };
    let width = (CANVAS_WIDTH * scale).round().max(1.0) as u32;
    let height = (CANVAS_HEIGHT * scale).round().max(1.0) as u32;
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let started = Instant::now();
    card::render(
        card,
        &cards.scene.pose(),
        width as usize,
        height as usize,
        CARD_WIDTH * scale,
        buffer.make_mut_bytes(),
    );
    let spent = started.elapsed().as_secs_f32() * 1000.0;
    if still {
        // A one-off frame; its cost says nothing about keeping up with motion.
    } else if spent > 11.0 {
        cards.render_scale = (cards.render_scale * 0.9).max(0.55);
    } else if spent < 5.0 {
        cards.render_scale = (cards.render_scale * 1.05).min(1.0);
    }
    ui.set_card_frame(Image::from_rgba8_premultiplied(buffer));
}

/// Where the card sits on screen inside the card page, or `None` when the page is not
/// showing (window hidden, minimized, or on another page).
fn card_spot(ui: &MainWindow, cards: &CardUi, zoom: f32) -> Option<Spot> {
    let window = ui.window();
    if cards.screen != 1 || window.is_minimized() || !window.is_visible() {
        return None;
    }
    let position = window.position();
    if position.x <= -10000 || position.y <= -10000 {
        return None;
    }
    let scale = window.scale_factor();
    Some(Spot {
        x: position.x as f32 + CANVAS_WIDTH * 0.5 * scale,
        y: position.y as f32 + (CANVAS_TOP + CANVAS_HEIGHT * 0.5) * scale,
        width: CARD_WIDTH * scale * zoom,
    })
}

/// Lifts the card out of the window onto the desktop.
fn float_card(ui: &MainWindow, cards: &mut CardUi) {
    if cards.floating != Floating::No
        || cards.scene.busy()
        || !cards.scene.visible()
        || !cards.phase.interactive()
    {
        return;
    }
    let (Some(card), Some(path)) = (cards.card.clone(), cards.path.clone()) else {
        return;
    };
    let Some(from) = card_spot(ui, cards, cards.scene.pose().zoom) else {
        return;
    };
    if cards.float.is_none() {
        cards.float = Float::start();
    }
    let Some(float) = &cards.float else {
        return;
    };
    float.set_home(card_spot(ui, cards, 1.0));
    float.open(card, path, from, cards.scene.handoff());
    cards.floating = Floating::Lifting;
    cards.auto_at = None;
}

/// Follows the floating card: where it should come back to, and when it has left or
/// come home.
fn poll_float(ui: &MainWindow, cards: &mut CardUi) {
    let Some(float) = &cards.float else {
        return;
    };
    let mut events = Vec::new();
    if cards.floating != Floating::No {
        float.set_home(card_spot(ui, cards, 1.0));
        while let Some(event) = float.poll() {
            events.push(event);
        }
    } else {
        // Stale news from a trip that was cut short.
        while float.poll().is_some() {}
    }
    for event in events {
        match event {
            FloatEvent::Out => {
                cards.floating = Floating::Out;
                ui.set_card_frame(Image::default());
            }
            FloatEvent::Home(pose) => {
                cards.floating = Floating::No;
                cards.scene = Scene::resume(CANVAS_WIDTH, CANVAS_HEIGHT, pose);
                cards.rested = false;
                cards.last_render = None;
            }
            FloatEvent::Gone => {
                cards.floating = Floating::No;
                cards.scene = Scene::new(CANVAS_WIDTH, CANVAS_HEIGHT);
                cards.scene.show();
                cards.rested = false;
                cards.last_render = None;
            }
        }
    }
}

fn render_confetti(ui: &MainWindow, cards: &mut CardUi, dt: f32) {
    if !cards.confetti.active() {
        if cards.fx_on {
            cards.fx_on = false;
            ui.set_fx_on(false);
            ui.set_fx_frame(Image::default());
        }
        return;
    }
    cards.confetti.step(dt, WINDOW_HEIGHT);
    let scale = ui.window().scale_factor();
    let width = (WINDOW_WIDTH * scale).round() as u32;
    let height = (WINDOW_HEIGHT * scale).round() as u32;
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    cards
        .confetti
        .render(width as usize, height as usize, scale, buffer.make_mut_bytes());
    ui.set_fx_frame(Image::from_rgba8_premultiplied(buffer));
    if !cards.fx_on {
        cards.fx_on = true;
        ui.set_fx_on(true);
    }
}

/// Attaches a command run from a terminal to that terminal. rune.exe is a windowed
/// program, so it has no console of its own.
pub fn attach_parent_console() {
    win::attach_parent_console();
}

/// Shows an error when the window cannot open; there is no console to print it to.
pub fn show_error(message: &str) {
    win::message_box(message);
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    type Handle = *mut c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
        fn GetStdHandle(id: u32) -> Handle;
        fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16) -> Handle;
        fn GetLastError() -> u32;
        fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> Handle;
        fn QueryFullProcessImageNameW(process: Handle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowExW(parent: Handle, after: Handle, class: *const u16, title: *const u16) -> Handle;
        fn GetWindowThreadProcessId(window: Handle, process_id: *mut u32) -> u32;
        fn ShowWindow(window: Handle, command: i32) -> i32;
        fn SetForegroundWindow(window: Handle) -> i32;
        fn MessageBoxW(window: Handle, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegSetKeyValueW(
            key: Handle,
            sub_key: *const u16,
            value_name: *const u16,
            kind: u32,
            data: *const c_void,
            size: u32,
        ) -> i32;
        fn RegGetValueW(
            key: Handle,
            sub_key: *const u16,
            value_name: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(event: i32, flags: u32, item1: *const c_void, item2: *const c_void);
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> Handle;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(window: Handle, attribute: u32, value: *const c_void, size: u32) -> i32;
    }

    /// Asks Windows 11 to round the window's corners; older Windows ignores it.
    pub fn round_corners(window: isize) {
        const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
        const DWMWCP_ROUND: u32 = 2;
        let preference = DWMWCP_ROUND;
        unsafe {
            DwmSetWindowAttribute(
                window as Handle,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &preference as *const u32 as *const c_void,
                4,
            )
        };
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(dialog: *mut OpenFileName) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *const c_void, model: u32) -> i32;
        fn CoUninitialize();
    }

    /// OPENFILENAMEW.
    #[repr(C)]
    struct OpenFileName {
        struct_size: u32,
        owner: Handle,
        instance: Handle,
        filter: *const u16,
        custom_filter: *mut u16,
        max_custom_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        default_extension: *const u16,
        custom_data: isize,
        hook: *const c_void,
        template_name: *const u16,
        reserved_pointer: *mut c_void,
        reserved: u32,
        flags_ex: u32,
    }

    /// The foreground window when it is Rune's, as the owner for a dialog.
    pub fn own_foreground_window() -> isize {
        let window = unsafe { GetForegroundWindow() };
        if window.is_null() {
            return 0;
        }
        let mut process_id = 0;
        unsafe { GetWindowThreadProcessId(window, &mut process_id) };
        if process_id == std::process::id() {
            window as isize
        } else {
            0
        }
    }

    /// Asks for a .runecard file; blocks until the dialog closes.
    pub fn pick_card_file(owner: isize) -> Option<std::path::PathBuf> {
        const OFN_NOCHANGEDIR: u32 = 0x8;
        const OFN_HIDEREADONLY: u32 = 0x4;
        const OFN_PATHMUSTEXIST: u32 = 0x800;
        const OFN_FILEMUSTEXIST: u32 = 0x1000;
        const OFN_EXPLORER: u32 = 0x80000;
        let filter: Vec<u16> = "Card (*.runecard)\0*.runecard\0\0".encode_utf16().collect();
        let title = wide("选择 Card");
        let extension = wide("runecard");
        let mut file = vec![0u16; 4096];
        let mut dialog = OpenFileName {
            struct_size: std::mem::size_of::<OpenFileName>() as u32,
            owner: owner as Handle,
            instance: std::ptr::null_mut(),
            filter: filter.as_ptr(),
            custom_filter: std::ptr::null_mut(),
            max_custom_filter: 0,
            filter_index: 1,
            file: file.as_mut_ptr(),
            max_file: file.len() as u32,
            file_title: std::ptr::null_mut(),
            max_file_title: 0,
            initial_dir: std::ptr::null(),
            title: title.as_ptr(),
            flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY,
            file_offset: 0,
            file_extension: 0,
            default_extension: extension.as_ptr(),
            custom_data: 0,
            hook: std::ptr::null(),
            template_name: std::ptr::null(),
            reserved_pointer: std::ptr::null_mut(),
            reserved: 0,
            flags_ex: 0,
        };
        // COINIT_APARTMENTTHREADED: the dialog uses COM for the shell views.
        let initialized = unsafe { CoInitializeEx(std::ptr::null(), 0x2) } >= 0;
        let picked = unsafe { GetOpenFileNameW(&mut dialog) } != 0;
        if initialized {
            unsafe { CoUninitialize() };
        }
        if !picked {
            return None;
        }
        let end = file.iter().position(|&unit| unit == 0).unwrap_or(file.len());
        let path = String::from_utf16_lossy(&file[..end]);
        (!path.is_empty()).then(|| std::path::PathBuf::from(path))
    }

    const REG_SZ: u32 = 1;
    const RRF_RT_REG_SZ: u32 = 0x2;
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;

    /// HKEY_CURRENT_USER is a sign-extended 32-bit constant.
    fn current_user() -> Handle {
        0x8000_0001u32 as i32 as isize as Handle
    }

    fn registry_text(sub_key: &str) -> Option<String> {
        let key = wide(sub_key);
        let mut buffer = vec![0u16; 1024];
        let mut size = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                current_user(),
                key.as_ptr(),
                std::ptr::null(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        let length = (size as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buffer[..length]))
    }

    /// Makes .runecard files open in this rune.exe, for the current user only.
    pub fn register_card_type(exe: &str) {
        let entries = [
            (String::from("Software\\Classes\\.runecard"), String::from("Rune.Card")),
            (String::from("Software\\Classes\\Rune.Card"), String::from("Rune Card")),
            (String::from("Software\\Classes\\Rune.Card\\DefaultIcon"), format!("\"{exe}\",0")),
            (
                String::from("Software\\Classes\\Rune.Card\\shell\\open\\command"),
                format!("\"{exe}\" \"%1\""),
            ),
        ];
        let mut changed = false;
        for (sub_key, value) in &entries {
            if registry_text(sub_key).as_deref() == Some(value.as_str()) {
                continue;
            }
            let key = wide(sub_key);
            let data = wide(value);
            let status = unsafe {
                RegSetKeyValueW(
                    current_user(),
                    key.as_ptr(),
                    std::ptr::null(),
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            };
            changed |= status == 0;
        }
        if changed {
            unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, 0, std::ptr::null(), std::ptr::null()) };
        }
    }

    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SW_RESTORE: i32 = 9;
    const MB_ICONERROR: u32 = 0x10;

    fn wide(text: &str) -> Vec<u16> {
        std::ffi::OsStr::new(text).encode_wide().chain(Some(0)).collect()
    }

    pub fn attach_parent_console() {
        // Output already redirected to a file or pipe needs no console.
        let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if handle.is_null() || handle as isize == -1 {
            unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
    }

    pub fn message_box(message: &str) {
        let text = wide(message);
        let caption = wide("Rune");
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_ICONERROR) };
    }

    /// Returns false when another Rune window is open; that window is brought forward.
    /// The mutex handle stays open for the life of the process.
    pub fn claim_single_instance() -> bool {
        let name = wide("Local\\Rune.Desktop");
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if handle.is_null() || !exists {
            return true;
        }
        if crate::tray::show_running_instance() {
            return false;
        }
        if let Some(window) = existing_window() {
            unsafe {
                ShowWindow(window, SW_RESTORE);
                SetForegroundWindow(window);
            }
        }
        false
    }

    /// The window titled "Rune" that belongs to a rune.exe process.
    fn existing_window() -> Option<Handle> {
        let title = wide("Rune");
        let mut window: Handle = std::ptr::null_mut();
        loop {
            window = unsafe {
                FindWindowExW(std::ptr::null_mut(), window, std::ptr::null(), title.as_ptr())
            };
            if window.is_null() {
                return None;
            }
            let mut process_id = 0;
            unsafe { GetWindowThreadProcessId(window, &mut process_id) };
            if process_image(process_id)
                .map(|path| path.to_ascii_lowercase().ends_with("\\rune.exe"))
                .unwrap_or(false)
            {
                return Some(window);
            }
        }
    }

    fn process_image(process_id: u32) -> Option<String> {
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
        if process.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size) };
        unsafe { CloseHandle(process) };
        (ok != 0).then(|| String::from_utf16_lossy(&buffer[..size as usize]))
    }
}

#[cfg(not(windows))]
mod win {
    pub fn attach_parent_console() {}
    pub fn message_box(message: &str) {
        eprintln!("error: {message}");
    }
    pub fn claim_single_instance() -> bool {
        true
    }
    pub fn register_card_type(_exe: &str) {}
    pub fn own_foreground_window() -> isize {
        0
    }
    pub fn pick_card_file(_owner: isize) -> Option<std::path::PathBuf> {
        None
    }
}

#[cfg(test)]
mod card_tests {
    use super::*;

    #[test]
    fn viewing_does_not_activate_or_launch() {
        let shared = Arc::new(Shared {
            config: Mutex::new(AppConfig::empty()),
            config_path: PathBuf::from("config.conf"),
            view: Mutex::new(View::default()),
        });
        let mut cards = CardUi::new(&shared);
        cards.phase = cards.settled_phase(&shared);
        assert!(cards.phase.interactive());
        assert_eq!(cards.phase, CardPhase::Viewing);
        cards.reshow(&shared);
        card_primary(&shared, &mut cards);
        start_card_redeem(&shared, &mut cards);
        assert!(cards.redeem.is_none());
        assert_eq!(cards.phase, CardPhase::Viewing);
        assert!(shared.view().task == Task::Idle);
        assert!(!shared.view().launch_pending);
        cards.key = Some("example".into());
        assert_eq!(cards.settled_phase(&shared), CardPhase::Ready);
    }
}
