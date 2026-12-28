//! Cross-platform system tray icon and quick daemon menu (`tray-icon` behind the `gui` feature).

use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    StartDaemon,
    PauseDaemon,
    ResumeDaemon,
    StopDaemon,
    Quit,
}

struct TrayController {
    _tray: TrayIcon,
    start_item: MenuItem,
    pause_item: MenuItem,
    resume_item: MenuItem,
    stop_item: MenuItem,
    last_state: Option<(bool, bool)>,
}

thread_local! {
    static TRAY: RefCell<Option<TrayController>> = const { RefCell::new(None) };
}

static TRAY_RX: Mutex<Option<Receiver<(TrayAction, Instant)>>> = Mutex::new(None);

fn load_tray_icon() -> Option<Icon> {
    let bytes = include_bytes!("../../assets/logos/ypm-logo.png");
    let img = image::load_from_memory(bytes).ok()?;
    let small = img
        .resize_exact(32, 32, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    Icon::from_rgba(small.into_raw(), 32, 32).ok()
}

fn send_action(tx: &Sender<(TrayAction, Instant)>, action: TrayAction) {
    let _ = tx.send((action, Instant::now()));
}

/// Initializes the system tray icon on the main GUI thread and stores its event receiver.
pub fn init() {
    let Some(icon) = load_tray_icon() else {
        return;
    };
    let menu = Menu::new();
    let open_item = MenuItem::new("Open ypm", true, None);
    let start_item = MenuItem::new("Start Daemon", true, None);
    let pause_item = MenuItem::new("Pause Daemon", false, None);
    let resume_item = MenuItem::new("Resume Daemon", false, None);
    let stop_item = MenuItem::new("Stop Daemon", false, None);
    let quit_item = MenuItem::new("Quit", true, None);

    let _ = menu.append(&open_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&start_item);
    let _ = menu.append(&pause_item);
    let _ = menu.append(&resume_item);
    let _ = menu.append(&stop_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    let open_id = open_item.id().clone();
    let start_id = start_item.id().clone();
    let pause_id = pause_item.id().clone();
    let resume_id = resume_item.id().clone();
    let stop_id = stop_item.id().clone();
    let quit_id = quit_item.id().clone();

    let (tx, rx) = mpsc::channel::<(TrayAction, Instant)>();
    let tx_click = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |event| match event {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
        | TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } => send_action(&tx_click, TrayAction::Show),
        _ => {}
    }));

    let tx_menu = Mutex::new(tx);
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let id = event.id();
        let action = if *id == open_id {
            Some(TrayAction::Show)
        } else if *id == start_id {
            Some(TrayAction::StartDaemon)
        } else if *id == pause_id {
            Some(TrayAction::PauseDaemon)
        } else if *id == resume_id {
            Some(TrayAction::ResumeDaemon)
        } else if *id == stop_id {
            Some(TrayAction::StopDaemon)
        } else if *id == quit_id {
            Some(TrayAction::Quit)
        } else {
            None
        };
        if let Some(a) = action
            && let Ok(sender) = tx_menu.lock()
        {
            send_action(&sender, a);
        }
    })));

    let Ok(tray) = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("ypm")
        .with_icon(icon)
        .with_menu_on_left_click(false)
        .build()
    else {
        return;
    };

    if let Ok(mut slot) = TRAY_RX.lock() {
        *slot = Some(rx);
    }
    TRAY.with(|cell| {
        *cell.borrow_mut() = Some(TrayController {
            _tray: tray,
            start_item,
            pause_item,
            resume_item,
            stop_item,
            last_state: None,
        });
    });
}

/// Returns true when the tray icon was created successfully on this thread.
pub fn is_available() -> bool {
    TRAY.with(|cell| cell.borrow().is_some())
}

/// Takes the tray event receiver once for Iced's subscription stream.
pub fn take_receiver() -> Option<Receiver<(TrayAction, Instant)>> {
    TRAY_RX.lock().ok()?.take()
}

/// Updates enabled states on the tray menu's daemon items when status changes.
pub fn sync_daemon_state(alive: bool, running: bool) {
    TRAY.with(|cell| {
        if let Some(ctrl) = cell.borrow_mut().as_mut() {
            let next = (alive, running);
            if ctrl.last_state == Some(next) {
                return;
            }
            ctrl.last_state = Some(next);
            ctrl.start_item.set_enabled(!alive);
            ctrl.pause_item.set_enabled(alive && running);
            ctrl.resume_item.set_enabled(alive && !running);
            ctrl.stop_item.set_enabled(alive);
        }
    });
}

/// Drops the tray icon cleanly so it disappears immediately on exit.
pub fn shutdown() {
    TRAY.with(|cell| {
        *cell.borrow_mut() = None;
    });
    if let Ok(mut slot) = TRAY_RX.lock() {
        *slot = None;
    }
}
