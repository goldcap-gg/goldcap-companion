//! Tray icon and menu: a disabled status line, "Sync now", "Open Companion"
//! and "Quit", the entire visible surface of this app outside the companion
//! window itself.

use crate::state::AppState;
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIcon,
    tray::TrayIconBuilder,
    AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder,
};

const STATUS_ITEM_ID: &str = "status";
const SYNC_NOW_ITEM_ID: &str = "sync_now";
const SETTINGS_ITEM_ID: &str = "settings";
const QUIT_ITEM_ID: &str = "quit";
const UPDATE_ITEM_ID: &str = "apply_update";

/// Handles kept around so `refresh` can update the tray without re-querying
/// the menu tree every time.
pub struct TrayHandles {
    pub tray: TrayIcon,
    pub status_item: MenuItem<tauri::Wry>,
    pub menu: Menu<tauri::Wry>,
    /// Not in the menu until an update is staged; see `show_update_item`.
    pub update_item: MenuItem<tauri::Wry>,
}

pub fn build(app: &AppHandle) -> tauri::Result<TrayHandles> {
    let status_item =
        MenuItem::with_id(app, STATUS_ITEM_ID, "Not synced yet", false, None::<&str>)?;
    let sync_now_item = MenuItem::with_id(app, SYNC_NOW_ITEM_ID, "Sync now", true, None::<&str>)?;
    let settings_item =
        MenuItem::with_id(app, SETTINGS_ITEM_ID, "Open Companion", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, QUIT_ITEM_ID, "Quit", true, None::<&str>)?;
    let update_item = MenuItem::with_id(app, UPDATE_ITEM_ID, "", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;

    let menu = Menu::with_items(
        app,
        &[
            &status_item,
            &separator,
            &sync_now_item,
            &settings_item,
            &separator,
            &quit_item,
        ],
    )?;

    let mut builder = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("GoldCap Companion")
        .show_menu_on_left_click(true)
        .on_menu_event(on_menu_event);

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    let tray = builder.build(app)?;

    Ok(TrayHandles { tray, status_item, menu, update_item })
}

fn on_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    match event.id().as_ref() {
        SYNC_NOW_ITEM_ID => {
            let state: State<AppState> = app.state();
            let _ = state.trigger_tx.try_send(());
        }
        SETTINGS_ITEM_ID => open_main_window(app),
        QUIT_ITEM_ID => app.exit(0),
        UPDATE_ITEM_ID => crate::updater::apply_staged(app),
        _ => {}
    }
}

/// Opens the app window, or focuses it if it's already open.
pub fn open_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        // Neither of the two below brings back a minimized window.
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let result = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("GoldCap Companion")
        .inner_size(480.0, 660.0)
        .resizable(false)
        .build();
    match result {
        // `build()` alone leaves the window on-screen but not frontmost: for
        // a tray-only app with no Dock icon, macOS doesn't hand the new
        // window focus on its own, so it can end up sitting behind every
        // other window with nothing visibly happening (confirmed via
        // Accessibility — the window existed fully on-screen but needed an
        // explicit raise). The same show()+set_focus() as the "already
        // open" branch above fixes it.
        Ok(window) => {
            let _ = window.show();
            let _ = window.set_focus();
        }
        Err(e) => eprintln!("companion: failed to open the companion window: {e}"),
    }
}

/// Refreshes the tray tooltip and the disabled status menu line from the
/// shared `SyncStatus` and the WoW: Forever installs in `forever.json` (the
/// same file the Status window reads). Called right after every sync attempt
/// and on a cosmetic timer so "4 min ago" keeps advancing between syncs.
pub fn refresh(app: &AppHandle) {
    let state: State<AppState> = app.state();
    let config = state.config.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let status = state.status.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let games = match state.config_path.parent() {
        Some(dir) if config.forever_enabled => {
            crate::forever::ForeverState::load_from(&dir.join(crate::forever::STATE_FILE_NAME)).games
        }
        _ => Vec::new(),
    };
    let label = crate::status::tray_line(&config, &status, &games, crate::luafile::now_unix());
    let handles: State<TrayHandles> = app.state();
    let _ = handles.status_item.set_text(&label);
    let _ = handles
        .tray
        .set_tooltip(Some(format!("GoldCap Companion: {label}")));
}

/// Shows (or re-labels) the update entry, right below the status line.
/// Remove-then-insert keeps repeated calls from duplicating the item.
pub fn show_update_item(app: &AppHandle, label: &str) {
    let handles: State<TrayHandles> = app.state();
    let _ = handles.update_item.set_text(label);
    let _ = handles.menu.remove(&handles.update_item);
    let _ = handles.menu.insert(&handles.update_item, 1);
}
