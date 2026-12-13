use crate::lock_unpoisoned;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{
        Arc, LazyLock, Mutex, Once, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::JoinHandle,
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Shell::{
            DefSubclassProc, NIF_GUID, NIF_TIP, NIM_MODIFY, NOTIFYICONDATAW, RemoveWindowSubclass,
            SetWindowSubclass, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
            RegisterWindowMessageW, TranslateMessage, WM_APP, WM_QUIT,
        },
    },
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    tray::{TrayAction, TrayEntry, TrayRegistration, TraySink, TraySnapshot},
};

const TRAY_GUID: u128 = 0x28d750857e904052bafbe54cad31ce5e;
const UPDATE_SNAPSHOT: u32 = WM_APP + 1;
const TRAY_ID: &str = "wsldesktop-main-tray";
static ACTIVE: AtomicBool = AtomicBool::new(false);
static INSTALL_HANDLERS: Once = Once::new();
static DISPATCH: LazyLock<Mutex<Option<Dispatch>>> = LazyLock::new(|| Mutex::new(None));

fn cmd_err<E>(_: E) -> DomainError {
    DomainError::new(ErrorKind::CommandFailed)
}

fn set_dispatch(sink: &Arc<dyn TraySink>, actions: BTreeMap<String, TrayAction>) {
    *lock_unpoisoned(&DISPATCH) = Some(Dispatch {
        sink: Arc::downgrade(sink),
        actions,
    });
}

struct TooltipRecovery {
    window: HWND,
    taskbar_created: u32,
    tip: [u16; 128],
    sink: Weak<dyn TraySink>,
}

thread_local! {
    static TOOLTIP_RECOVERY: RefCell<Option<TooltipRecovery>> = const { RefCell::new(None) };
}

struct TooltipRecoveryGuard(HWND);
impl TooltipRecoveryGuard {
    fn install(
        tray: &TrayIcon,
        taskbar_created: u32,
        sink: &Arc<dyn TraySink>,
    ) -> DomainResult<Self> {
        let window = HWND(tray.window_handle());
        if !unsafe { SetWindowSubclass(window, Some(recover_tooltip), TRAY_GUID as usize, 0) }
            .as_bool()
        {
            return Err(DomainError::new(ErrorKind::CommandFailed));
        }
        TOOLTIP_RECOVERY.with(|state| {
            *state.borrow_mut() = Some(TooltipRecovery {
                window,
                taskbar_created,
                tip: [0; 128],
                sink: Arc::downgrade(sink),
            })
        });
        Ok(Self(window))
    }
}
impl Drop for TooltipRecoveryGuard {
    fn drop(&mut self) {
        TOOLTIP_RECOVERY.with(|state| *state.borrow_mut() = None);
        unsafe {
            let _ = RemoveWindowSubclass(self.0, Some(recover_tooltip), TRAY_GUID as usize);
        }
    }
}

unsafe extern "system" fn recover_tooltip(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let result = unsafe { DefSubclassProc(window, message, wparam, lparam) };
    let recovery = TOOLTIP_RECOVERY.with(|state| {
        state
            .borrow()
            .as_ref()
            .filter(|state| state.window == window && state.taskbar_created == message)
            .map(|state| (state.tip, state.sink.clone()))
    });
    if let Some((tip, sink)) = recovery
        && let Err(error) = modify_tooltip(window, tip)
        && let Some(sink) = sink.upgrade()
    {
        sink.status_changed(Err(error));
    }
    result
}

struct Dispatch {
    sink: Weak<dyn TraySink>,
    actions: BTreeMap<String, TrayAction>,
}

struct Shared {
    snapshot: Mutex<Option<TraySnapshot>>,
    queued: AtomicBool,
    thread_id: AtomicU32,
    stopped: AtomicBool,
}

struct Registration {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}
impl TrayRegistration for Registration {
    fn update(&self, snapshot: TraySnapshot) -> DomainResult<()> {
        if self.shared.stopped.load(Ordering::Acquire) {
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        *lock_unpoisoned(&self.shared.snapshot) = Some(snapshot);
        let id = self.shared.thread_id.load(Ordering::Acquire);
        if id != 0
            && !self.shared.queued.swap(true, Ordering::AcqRel)
            && unsafe { PostThreadMessageW(id, UPDATE_SNAPSHOT, WPARAM(0), LPARAM(0)) }.is_err()
        {
            self.shared.queued.store(false, Ordering::Release);
            return Err(DomainError::new(ErrorKind::CommandFailed));
        }
        Ok(())
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        let id = self.shared.thread_id.load(Ordering::Acquire);
        if id != 0 {
            unsafe {
                let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct LoopGuard(Arc<Shared>);
impl Drop for LoopGuard {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::Release);
        *lock_unpoisoned(&DISPATCH) = None;
        ACTIVE.store(false, Ordering::Release);
    }
}

pub(super) fn start(
    snapshot: TraySnapshot,
    sink: Arc<dyn TraySink>,
) -> DomainResult<Box<dyn TrayRegistration>> {
    if ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(DomainError::new(ErrorKind::CommandFailed));
    }
    let shared = Arc::new(Shared {
        snapshot: Mutex::new(Some(snapshot)),
        queued: AtomicBool::new(false),
        thread_id: AtomicU32::new(0),
        stopped: AtomicBool::new(false),
    });
    let owned = shared.clone();
    let worker = std::thread::Builder::new()
        .name("wsldesktop-tray".into())
        .spawn(move || {
            let _guard = LoopGuard(owned.clone());
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&owned, &sink)))
                    .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::CommandFailed)));
            if let Err(error) = result {
                sink.status_changed(Err(error));
            }
        })
        .map_err(|_| {
            ACTIVE.store(false, Ordering::Release);
            DomainError::new(ErrorKind::CommandFailed)
        })?;
    Ok(Box::new(Registration {
        shared,
        worker: Some(worker),
    }))
}

fn run(shared: &Shared, sink: &Arc<dyn TraySink>) -> DomainResult<()> {
    let taskbar_created = unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarCreated")) };
    if taskbar_created == 0 {
        return Err(DomainError::new(ErrorKind::CommandFailed));
    }
    let mut message = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
    shared
        .thread_id
        .store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    if shared.stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    INSTALL_HANDLERS.call_once(|| {
        MenuEvent::set_event_handler(Some(Arc::new(menu_event)));
        TrayIconEvent::set_event_handler(Some(tray_event));
    });
    let snapshot = lock_unpoisoned(&shared.snapshot)
        .take()
        .ok_or_else(|| DomainError::new(ErrorKind::CommandFailed))?;
    let (menu, actions) = menu(&snapshot)?;
    set_dispatch(sink, actions);
    let tray = TrayIconBuilder::new()
        .with_id(TRAY_ID)
        .with_guid(TRAY_GUID)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(&snapshot.tooltip)
        .with_icon(icon()?)
        .build()
        .map_err(cmd_err)?;
    let _tooltip_recovery = TooltipRecoveryGuard::install(&tray, taskbar_created, sink)?;
    set_tooltip(&tray, &snapshot.tooltip)?;
    sink.status_changed(Ok(()));
    let mut current = snapshot;
    while !shared.stopped.load(Ordering::Acquire) {
        let status = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if status.0 == 0 {
            if !shared.stopped.load(Ordering::Acquire) {
                return Err(DomainError::new(ErrorKind::CommandFailed));
            }
            break;
        }
        if status.0 < 0 {
            return Err(DomainError::new(ErrorKind::CommandFailed));
        }
        if message.message != UPDATE_SNAPSHOT || !message.hwnd.0.is_null() {
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if shared.queued.swap(false, Ordering::AcqRel)
            && let Some(snapshot) = lock_unpoisoned(&shared.snapshot).take()
            && snapshot != current
        {
            apply_snapshot(&tray, &snapshot, sink)?;
            current = snapshot;
        }
    }
    Ok(())
}

fn apply_snapshot(
    tray: &TrayIcon,
    snapshot: &TraySnapshot,
    sink: &Arc<dyn TraySink>,
) -> DomainResult<()> {
    let (menu, actions) = menu(snapshot)?;
    tray.set_menu(Some(Box::new(menu)));
    set_tooltip(tray, &snapshot.tooltip)?;
    set_dispatch(sink, actions);
    Ok(())
}

fn set_tooltip(tray: &TrayIcon, text: &str) -> DomainResult<()> {
    let mut tip = [0_u16; 128];
    let mut length = 0;
    for value in text.encode_utf16().take(127) {
        tip[length] = value;
        length += 1;
    }
    if length > 0 && (0xd800..=0xdbff).contains(&tip[length - 1]) {
        tip[length - 1] = 0;
    }
    let window = HWND(tray.window_handle());
    TOOLTIP_RECOVERY.with(|state| {
        if let Some(state) = state.borrow_mut().as_mut()
            && state.window == window
        {
            state.tip = tip;
        }
    });
    modify_tooltip(window, tip)
}

fn modify_tooltip(window: HWND, tip: [u16; 128]) -> DomainResult<()> {
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uFlags: NIF_GUID | NIF_TIP,
        guidItem: windows::core::GUID::from_u128(TRAY_GUID),
        szTip: tip,
        ..Default::default()
    };
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
        Ok(())
    } else {
        Err(DomainError::new(ErrorKind::CommandFailed))
    }
}

fn menu(snapshot: &TraySnapshot) -> DomainResult<(Menu, BTreeMap<String, TrayAction>)> {
    let menu = Menu::new();
    let mut actions = BTreeMap::new();
    let add = |label: &str, action: TrayAction, disabled: bool, actions: &mut _| {
        menu.append(&item(label, action, disabled, actions))
            .map_err(cmd_err)
    };
    add(
        &snapshot.show_label,
        TrayAction::ShowMainWindow,
        false,
        &mut actions,
    )?;
    add(
        &snapshot.refresh_label,
        TrayAction::Refresh,
        false,
        &mut actions,
    )?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(cmd_err)?;
    let wsl = submenu(&snapshot.wsl_label, &snapshot.wsl_entries, &mut actions)?;
    if !snapshot.wsl_entries.is_empty() {
        wsl.append(&PredefinedMenuItem::separator())
            .map_err(cmd_err)?;
    }
    wsl.append(&item(
        &snapshot.shutdown_label,
        TrayAction::ShutdownWsl,
        snapshot.shutdown_disabled,
        &mut actions,
    ))
    .map_err(cmd_err)?;
    menu.append(&wsl).map_err(cmd_err)?;
    if !snapshot.wslc_entries.is_empty() {
        let wslc = submenu(&snapshot.wslc_label, &snapshot.wslc_entries, &mut actions)?;
        menu.append(&wslc).map_err(cmd_err)?;
    }
    menu.append(&PredefinedMenuItem::separator())
        .map_err(cmd_err)?;
    add(
        &snapshot.quit_label,
        TrayAction::RequestQuit,
        false,
        &mut actions,
    )?;
    Ok((menu, actions))
}

fn submenu(
    label: &str,
    entries: &[TrayEntry],
    actions: &mut BTreeMap<String, TrayAction>,
) -> DomainResult<Submenu> {
    let submenu = Submenu::new(label.replace('&', "&&"), true);
    for entry in entries.iter().take(10) {
        submenu
            .append(&item(
                entry.label(),
                entry.action().clone(),
                entry.is_disabled(),
                actions,
            ))
            .map_err(cmd_err)?;
    }
    Ok(submenu)
}

fn item(
    label: &str,
    action: TrayAction,
    disabled: bool,
    actions: &mut BTreeMap<String, TrayAction>,
) -> MenuItem {
    let id = match &action {
        TrayAction::ShowMainWindow => "show".into(),
        TrayAction::RequestQuit => "quit".into(),
        TrayAction::Refresh => "refresh".into(),
        TrayAction::ShutdownWsl => "shutdown-wsl".into(),
        TrayAction::OpenDistro(name) => format!("distro:{name}"),
        TrayAction::OpenContainer(target) => format!("container:{}:{}", target.session, target.id),
    };
    actions.insert(id.clone(), action);
    MenuItem::with_id(id, label.replace('&', "&&"), !disabled, None)
}

fn menu_event(event: MenuEvent) {
    let target = lock_unpoisoned(&DISPATCH).as_ref().and_then(|dispatch| {
        dispatch
            .actions
            .get(&event.id.0)
            .cloned()
            .zip(dispatch.sink.upgrade())
    });
    if let Some((action, sink)) = target {
        sink.action(action);
    }
}
fn tray_event(event: TrayIconEvent) {
    if event.id().as_ref() != TRAY_ID {
        return;
    }
    if matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    ) && let Some(sink) = lock_unpoisoned(&DISPATCH)
        .as_ref()
        .and_then(|dispatch| dispatch.sink.upgrade())
    {
        sink.action(TrayAction::ShowMainWindow);
    }
}

fn icon() -> DomainResult<Icon> {
    if let Ok(icon) = Icon::from_resource(1, None) {
        return Ok(icon);
    }
    fallback_icon()
}

fn fallback_icon() -> DomainResult<Icon> {
    const SIZE: usize = 32;
    const CENTER: f32 = 15.5;
    const GOLD: [u8; 4] = [0xD4, 0xA2, 0x4C, 0xFF];
    const TEAL: [u8; 4] = [0x0F, 0x3D, 0x3E, 0xFF];
    let mut pixels = vec![0; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dist = (x as f32 - CENTER).hypot(y as f32 - CENTER);
            let color = if dist <= 1.2 {
                Some(GOLD)
            } else if dist <= 3.0 {
                Some(TEAL)
            } else if dist <= 4.4 || (11.5..=13.0).contains(&dist) {
                Some(GOLD)
            } else {
                None
            };
            if let Some(color) = color {
                pixels[(y * SIZE + x) * 4..(y * SIZE + x + 1) * 4].copy_from_slice(&color);
            }
        }
    }
    Icon::from_rgba(pixels, SIZE as u32, SIZE as u32).map_err(cmd_err)
}
