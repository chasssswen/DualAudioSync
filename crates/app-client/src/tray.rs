//! System tray icon, async tray command worker, UI repaint anti-latch watchdog,
//! and single-instance guard.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows::Win32::Graphics::Gdi::{
    InvalidateRect, RedrawWindow, HRGN, RDW_INTERNALPAINT, RDW_INVALIDATE,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindowAsync, SW_HIDE,
    SW_RESTORE, SW_SHOW,
};

use crate::controller::{lock, SharedCore};
use crate::{theme, APP_TITLE};

pub type SharedHwnd = Arc<AtomicIsize>;

#[derive(Debug, Clone, Copy)]
pub enum TrayCommand {
    Show,
    Hide,
    ToggleSync,
    Quit,
}

/// Shared lock-free state between the UI thread and the background tray/watchdog thread.
pub struct UiHeartbeat {
    epoch: Instant,
    pub hwnd: SharedHwnd,
    engine_running: AtomicBool,
    last_frame_ms: AtomicU64,
    tray_dirty: AtomicBool,
}

impl UiHeartbeat {
    pub fn new(init_hwnd: isize) -> Arc<Self> {
        Arc::new(Self {
            epoch: Instant::now(),
            hwnd: Arc::new(AtomicIsize::new(init_hwnd)),
            engine_running: AtomicBool::new(false),
            last_frame_ms: AtomicU64::new(0),
            tray_dirty: AtomicBool::new(true),
        })
    }

    #[inline]
    pub fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    #[inline]
    pub fn mark_frame(&self, running: bool) {
        self.engine_running.store(running, Ordering::Relaxed);
        self.last_frame_ms.store(self.now_ms(), Ordering::Relaxed);
    }

    #[inline]
    pub fn take_tray_dirty(&self) -> bool {
        self.tray_dirty.swap(false, Ordering::Relaxed)
    }
}

pub struct TrayHandle {
    _icon: TrayIcon,
    sync_item: CheckMenuItem,
    tx: Sender<TrayCommand>,
    last_checked: Option<bool>,
}

impl TrayHandle {
    /// Updates the Win32 menu checkmark ONLY on state transitions (never 20x/sec).
    pub fn sync_running(&mut self, running: bool, force: bool) {
        if force || self.last_checked != Some(running) {
            if self.sync_item.is_checked() != running {
                self.sync_item.set_checked(running);
            }
            self.last_checked = Some(running);
        }
    }

    pub fn send(&self, cmd: TrayCommand) {
        let _ = self.tx.send(cmd);
    }
}

pub fn create_tray(
    core: SharedCore,
    ctx: egui::Context,
    heartbeat: Arc<UiHeartbeat>,
) -> Result<TrayHandle> {
    let running = lock(&core).is_running();
    let show_item = MenuItem::new("打开主界面", true, None);
    let sync_item = CheckMenuItem::new("同步输出", true, running, None);
    let quit_item = MenuItem::new("退出", true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &show_item,
        &sync_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ])?;

    let show_id = show_item.id().clone();
    let sync_id = sync_item.id().clone();
    let quit_id = quit_item.id().clone();

    let icon = Icon::from_rgba(theme::TRAY_RGBA.to_vec(), 32, 32)?;
    let tray = TrayIconBuilder::new()
        .with_tooltip("DualAudio Sync")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;

    let (tx, rx) = mpsc::channel::<TrayCommand>();

    // IMPORTANT: `TrayIconEvent` and `MenuEvent` callbacks execute directly inside Win32 `WndProc`.
    // Never lock Mutexes, join threads, call `ShowWindow`, or touch `egui::Context` inside `WndProc`,
    // as synchronous Win32 message dispatch can re-enter `eframe`'s `EventLoopGuard` and freeze the UI.
    let tx_click = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = tx_click.send(TrayCommand::Show);
        }
    }));

    let tx_menu = tx.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id == show_id {
            let _ = tx_menu.send(TrayCommand::Show);
        } else if event.id == sync_id {
            let _ = tx_menu.send(TrayCommand::ToggleSync);
        } else if event.id == quit_id {
            let _ = tx_menu.send(TrayCommand::Quit);
        }
    }));

    let _ = thread::Builder::new()
        .name("tray-and-ui-watchdog".to_string())
        .spawn(move || {
            tray_worker_loop(rx, core, ctx, heartbeat);
        });

    Ok(TrayHandle {
        _icon: tray,
        sync_item,
        tx,
        last_checked: Some(running),
    })
}

fn tray_worker_loop(
    rx: mpsc::Receiver<TrayCommand>,
    core: SharedCore,
    ctx: egui::Context,
    heartbeat: Arc<UiHeartbeat>,
) {
    let mut was_active = true;

    loop {
        match rx.recv_timeout(Duration::from_millis(120)) {
            Ok(TrayCommand::Show) => {
                if let Some(raw) = resolve_hwnd(&heartbeat.hwnd) {
                    show_window_async(raw);
                    thread::sleep(Duration::from_millis(15));
                    force_window_redraw(raw);
                }
                ctx.request_repaint();
                was_active = true;
            }
            Ok(TrayCommand::Hide) => {
                if let Some(raw) = resolve_hwnd(&heartbeat.hwnd) {
                    hide_window_async(raw);
                }
                was_active = false;
            }
            Ok(TrayCommand::ToggleSync) => {
                let running = {
                    let mut c = lock(&core);
                    c.toggle();
                    c.is_running()
                };
                heartbeat.engine_running.store(running, Ordering::Relaxed);
                heartbeat.tray_dirty.store(true, Ordering::Relaxed);
                if let Some(raw) = resolve_hwnd(&heartbeat.hwnd) {
                    if is_window_active(Some(raw)) {
                        force_window_redraw(raw);
                        ctx.request_repaint();
                    }
                }
            }
            Ok(TrayCommand::Quit) => {
                lock(&core).shutdown();
                std::process::exit(0);
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some(raw) = resolve_hwnd(&heartbeat.hwnd) {
                    let active_now = is_window_active(Some(raw));
                    // Force a clean OS WM_PAINT immediately whenever the window transitions
                    // from minimized/hidden back to visible (e.g. taskbar restore or monitor wake).
                    if active_now && !was_active {
                        force_window_redraw(raw);
                        ctx.request_repaint();
                    }
                    was_active = active_now;

                    // Anti-latch watchdog for `egui 0.29`:
                    // If a `WM_PAINT` was swallowed by Windows/winit (during window drag, tray menu
                    // modal loop, or DWM occlusion), `egui`'s `repaint_delay` can latch at
                    // `Duration::ZERO` (`0 < 0 == false`), ignoring future `request_repaint` calls
                    // until an OS-level `WM_PAINT` runs `begin_pass()`.
                    if active_now && heartbeat.engine_running.load(Ordering::Relaxed) {
                        let last = heartbeat.last_frame_ms.load(Ordering::Relaxed);
                        let age = heartbeat.now_ms().saturating_sub(last);
                        if age > 180 {
                            force_window_redraw(raw);
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn resolve_hwnd(shared: &SharedHwnd) -> Option<isize> {
    let raw = shared.load(Ordering::Relaxed);
    if raw != 0 {
        Some(raw)
    } else {
        let found = find_window(APP_TITLE);
        if let Some(h) = found {
            shared.store(h, Ordering::Relaxed);
        }
        found
    }
}

#[inline]
fn to_hwnd(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

/// Returns `true` only when the main window is visible on screen and not minimized.
/// When `false`, we pause OpenGL repaints completely (0% CPU/GPU in tray or taskbar).
pub fn is_window_active(hwnd: Option<isize>) -> bool {
    let Some(raw) = hwnd else { return true };
    let h = to_hwnd(raw);
    unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() }
}

pub fn show_window_async(raw: isize) {
    let hwnd = to_hwnd(raw);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindowAsync(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn hide_window_async(raw: isize) {
    unsafe {
        let _ = ShowWindowAsync(to_hwnd(raw), SW_HIDE);
    }
}

/// Directly posts an OS-level `WM_PAINT` invalidation to break any `egui` repaint latch.
pub fn force_window_redraw(raw: isize) {
    let hwnd = to_hwnd(raw);
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
        let _ = RedrawWindow(
            hwnd,
            None,
            HRGN::default(),
            RDW_INVALIDATE | RDW_INTERNALPAINT,
        );
    }
}

pub fn find_window(title: &str) -> Option<isize> {
    unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from(title)) }
        .ok()
        .filter(|h| !h.0.is_null())
        .map(|h| h.0 as isize)
}

/// Returns `false` if another instance is already running (and brings it to front asynchronously).
pub fn acquire_single_instance(title: &str) -> bool {
    unsafe {
        let handle = CreateMutexW(None, true, w!("Local\\DualAudioSync_SingleInstance"));
        let already = GetLastError() == ERROR_ALREADY_EXISTS;
        if already {
            if let Some(raw) = find_window(title) {
                show_window_async(raw);
                force_window_redraw(raw);
            }
            return false;
        }
        // Keep the mutex alive for the whole process lifetime.
        std::mem::forget(handle);
        true
    }
}
