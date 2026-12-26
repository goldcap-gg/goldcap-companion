// Tray-only companion app: no console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod addon_files;
mod addon_folder;
mod addon_game;
mod addon_install;
mod addon_manifest;
mod autostart;
mod commands;
mod config;
mod forever;
mod forever_holdings;
mod forever_farm;
mod forever_ledger;
mod forever_loot;
mod forever_names;
mod forever_owned_lots;
mod forever_runs;
mod forever_sources;
mod games;
mod health;
mod holdings;
mod home;
mod ledger_summary;
mod open_lots;
#[cfg(target_os = "linux")]
mod linux_env;
mod logging;
mod luafile;
mod notify_feed;
mod realm_region;
mod region;
mod runs;
mod savedvars;
mod state;
mod status;
mod sync;
mod tray;
mod updater;
mod upload;
mod watcher;
mod wtf;

use config::Config;
use state::AppState;
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tokio::sync::{mpsc, watch};

fn main() {
    #[cfg(target_os = "linux")]
    linux_env::prepare();

    let builder = tauri::Builder::default();
    // One companion per user. Launching it again (Start menu, a second
    // shortcut, the AppImage a second time) used to start a second tray app
    // syncing the same files, and since 1.18.0 a player who installs the
    // .msi over a copy installed from the old NSIS .exe has two installs side
    // by side. The second launch now only brings the running one's window
    // forward. The plugin has to be registered first to see the launch before
    // anything else starts.
    #[cfg(any(windows, target_os = "linux"))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        tray::open_main_window(app);
    }));
    builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // A tray app with no window open has nowhere to put "there's an
        // update" — this is that place. Best-effort: see updater::announce.
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::save_config,
            commands::sync_now,
            commands::get_status,
            commands::setup_complete,
            commands::detect_wow_path,
            commands::pick_wow_path,
            commands::detect_installs,
            commands::pick_forever_root,
            commands::detect_games,
            commands::detect_game,
            commands::resolve_realm,
            commands::detect_region,
            commands::pair_with_code,
            commands::unpair,
            commands::open_account_page,
            commands::open_forever_list,
            commands::open_home_link,
            commands::list_region_realms,
            commands::update_ready,
            commands::check_for_updates,
            commands::install_update,
            addon_install::addon_check_now,
            addon_install::addon_take_over,
        ])
        .setup(|app| {
            let handle = app.handle().clone();

            let config_dir = handle.path().app_config_dir()?;
            std::fs::create_dir_all(&config_dir)?;
            let config_path = config_dir.join(config::CONFIG_FILE_NAME);

            let logger = Arc::new(logging::Logger::new(&config_dir)?);
            let initial_config = Config::load_or_init(&config_path)?;
            let config_for_first_run = initial_config.clone();
            logger.info("companion starting");

            // Registers (or unregisters) the OS-level login item on every
            // start, not just after a Settings save — a fresh install's
            // default config already says `launchAtStartup: true`, and
            // without this it would never actually be registered until the
            // user happened to open Settings and hit save once.
            autostart::apply(&handle, &logger, initial_config.launch_at_startup);

            let (config_tx, config_rx) = watch::channel(initial_config.clone());
            let notify_config_rx = config_tx.subscribe();
            let home_config_rx = config_tx.subscribe();
            let (trigger_tx, trigger_rx) = mpsc::channel::<()>(4);
            let status = Arc::new(Mutex::new(sync::SyncStatus::default()));

            // Counters live on disk next to the dedupe keys; without this the
            // Status screen would show "0 rows sent" until the first upload of
            // every session.
            {
                let persisted = upload::UploadState::load_from(
                    &config_dir.join(upload::STATE_FILE_NAME),
                );
                status.lock().unwrap_or_else(|p| p.into_inner()).upload =
                    persisted.stats().clone();
            }

            let tray_handles = tray::build(&handle)?;

            // Instant sync: fire the normal sync pipeline seconds after WoW
            // writes SavedVariables (logout//reload) instead of waiting for
            // the interval poll. The interval stays as the fallback.
            tauri::async_runtime::spawn(watcher::run_loop(
                config_tx.subscribe(),
                trigger_tx.clone(),
                logger.clone(),
            ));

            app.manage(AppState {
                config: Mutex::new(initial_config),
                config_path,
                status: status.clone(),
                logger: logger.clone(),
                trigger_tx,
                config_tx,
            });
            app.manage(tray_handles);
            app.manage(updater::UpdaterState::default());
            app.manage(addon_install::AddonControl::default());

            // Cloned now, before `logger` itself is moved into the sync
            // loop's spawn below — the updater loop's spawn further down
            // needs its own owned handle.
            let updater_logger = logger.clone();
            let logger_for_addon = logger.clone();

            // Notifications from goldcap.gg, once a minute while paired.
            tauri::async_runtime::spawn(notify_feed::run_loop(
                handle.clone(),
                sync::build_client(),
                notify_config_rx,
                config_dir.join(notify_feed::STATE_FILE_NAME),
                logger.clone(),
            ));

            // The player's own numbers from goldcap.gg, while the window is open.
            tauri::async_runtime::spawn(home::run_loop(
                sync::build_client(),
                home_config_rx,
                logger.clone(),
            ));

            let client = sync::build_client();
            let sync_refresh_handle = handle.clone();
            tauri::async_runtime::spawn(sync::run_loop(
                client,
                config_rx,
                trigger_rx,
                status,
                logger,
                config_dir.clone(),
                move || {
                    home::synced();
                    tray::refresh(&sync_refresh_handle);
                },
            ));

            // Cosmetic ticker: keeps the "Nm ago" status label advancing
            // between actual sync attempts.
            let cosmetic_refresh_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
                loop {
                    ticker.tick().await;
                    tray::refresh(&cosmetic_refresh_handle);
                }
            });

            // Silent auto-update: check shortly after startup, then every
            // few hours unless Settings turned it off; the tray offers the
            // restart when one is staged.
            tauri::async_runtime::spawn(updater::run_loop(
                handle.clone(),
                updater_logger,
            ));

            // Puts the addon into the game folders that have none, and keeps
            // the copy it installed current, while the game is closed.
            tauri::async_runtime::spawn(addon_install::run_loop(handle.clone(), logger_for_addon));

            // A tray-only app has nowhere to put a first-run wizard: without
            // this, a brand-new install shows an icon and nothing else.
            if !config_for_first_run.is_complete() {
                tray::open_main_window(&handle);
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building the goldcap companion app")
        .run(|#[cfg_attr(not(target_os = "macos"), allow(unused_variables))] app_handle, event| match event {
            // Tray-only app: closing the companion window must not quit the
            // process. A window-close exit request carries code None; an
            // explicit app.exit(0) (the tray's Quit item) carries Some(0)
            // and must be allowed through — blocking unconditionally here
            // is exactly the "Quit does nothing" bug.
            tauri::RunEvent::ExitRequested { api, code: None, .. } => api.prevent_exit(),
            // Relaunching the .app while it's already running (Dock,
            // Spotlight, `open`, clicking it again) delivers Reopen instead
            // of a second process start. The tray icon is the only other
            // way to reach the window, and on a notched MacBook the menu
            // bar often hides it behind the overflow chevron — without
            // this, "reopening" a tray-only app looks like nothing
            // happened. Deliberately unconditional: `has_visible_windows`
            // stays true for a window buried behind others or parked on
            // another Space — exactly the states the user is trying to
            // escape by relaunching — and open_main_window only focuses an
            // existing window, so the worst case is granting the focus the
            // relaunch was asking for.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                tray::open_main_window(app_handle);
            }
            _ => {}
        });
}
