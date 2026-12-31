//! Tauri commands invoked from the companion window (Wizard, Status, and
//! Settings screens).

use crate::config::{self, Config};
use crate::state::AppState;
use crate::wtf;
use std::path::Path;
use tauri::{AppHandle, State};

#[tauri::command]
pub fn get_config(state: State<AppState>) -> Config {
    state
        .config
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// The one rule for whether setup is finished — `Config::is_complete` — exposed to the UI so
/// `ui/app.js` defers to it instead of keeping its own copy (which is how a Forever-only player
/// used to get stuck: the old JS check required a realm and a retail path unconditionally).
#[tauri::command]
pub fn setup_complete(state: State<AppState>) -> bool {
    state
        .config
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_complete()
}

/// Backs the wizard's "Which WoW do you play?" step: Retail's exact `_retail_` folder and
/// Forever's own root, found independently (they may sit on entirely different drives), plus
/// whether a Classic Era install was seen under either one — see `games::detect_installs`. Off
/// the main thread: it looks on every drive, and one that does not answer must not freeze the
/// window.
#[tauri::command(async)]
pub fn detect_installs(state: State<AppState>) -> crate::games::GameDetection {
    let current = state.config.lock().unwrap_or_else(|p| p.into_inner()).forever_root_path.clone();
    crate::games::detect_installs(&current)
}

/// Settings' "Change…" for the WoW: Forever folder and the wizard's own "Change…"/"Choose
/// folder…" for it: a native folder picker, accepting any folder that actually holds a WoW game
/// folder other than Retail or Classic Era, or such a game folder itself, which stands for its
/// parent (`games::picked_forever_root`). The name is not required to be `_forever_`, since
/// Forever's own client folder name isn't fixed.
#[tauri::command]
pub async fn pick_forever_root(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|e| e.to_string())?;

    let Some(folder) = picked else {
        return Ok(None); // cancelled
    };
    let path = folder.into_path().map_err(|e| e.to_string())?;
    match crate::games::picked_forever_root(&path) {
        Some(root) => Ok(Some(root.to_string_lossy().into_owned())),
        None => Err(format!(
            "No WoW: Forever found under {}. Pick the World of Warcraft folder that has _forever_ in it",
            path.display()
        )),
    }
}

/// Backs the wizard's and Settings' game lists for one already-known root: which games exist
/// under it — see `games::detect_games`.
#[tauri::command]
pub fn detect_games(root: String) -> Vec<crate::games::DetectedGame> {
    crate::games::detect_games(Path::new(&root))
}

/// Backs the Settings screen's "Detect" button — re-runs the same
/// auto-detect used on first run, without touching the saved config.
#[tauri::command]
pub fn detect_wow_path() -> String {
    config::detect_wow_retail_path()
}

/// Backs the Settings screen's "Browse…" button: a native folder picker.
/// Accepts either the WoW base dir or `_retail_` itself and hands back the
/// normalized `_retail_` path (empty answer = user cancelled; an error =
/// the picked folder is not a WoW retail install).
#[tauri::command]
pub async fn pick_wow_path(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    // Folder pickers must not block the main thread — run the blocking
    // variant on the runtime's blocking pool.
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|e| e.to_string())?;

    let Some(folder) = picked else {
        return Ok(None); // cancelled
    };
    let path = folder.into_path().map_err(|e| e.to_string())?;
    match config::normalize_retail_dir(&path) {
        Some(retail) => Ok(Some(retail.to_string_lossy().into_owned())),
        None => Err(format!(
            "No _retail_ folder found under {}. Pick the World of Warcraft install folder",
            path.display()
        )),
    }
}

/// Reads region + realm names out of the WoW client's own files (Config.wtf
/// portal cvar, WTF/Account realm folders) so Settings can prefill both.
#[tauri::command]
pub fn detect_game(wow_retail_path: String) -> wtf::GameSettings {
    wtf::read_game_settings(Path::new(&wow_retail_path))
}

/// The wizard's Region: the portal in Config.wtf, else the one region that knows the realm
/// played last (`realm_region::detect_at`). `None` means ask the player, never a guess.
#[tauri::command]
pub async fn detect_region(wow_retail_path: String) -> Option<String> {
    let client = crate::sync::build_client();
    crate::realm_region::detect_at(&client, crate::sync::API_BASE, Path::new(&wow_retail_path))
        .await
        .map(|r| r.to_string())
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedRealm {
    pub slug: String,
    pub name_en: String,
}

/// Resolves a realm display name (any locale, member or leader name) to the
/// connected-realm slug the sync loop needs, via the public
/// `/v1/addon/resolve-realm` endpoint.
#[tauri::command]
pub async fn resolve_realm(region: String, name: String) -> Result<ResolvedRealm, String> {
    let client = crate::sync::build_client();
    // Shared with the sync loop's auto-follow so the two can never disagree
    // about what a realm name means (and so both hit the same slug cache).
    let slug = crate::sync::resolve_realm_slug(&client, &region, &name).await?;
    Ok(ResolvedRealm { name_en: name, slug })
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionRealm {
    pub slug: String,
    pub name: String,
}

/// Every realm in a region, so the settings screen can OFFER the choice.
///
/// The old screen paired a dropdown of realms found in the game's folders
/// with a free-text slug box — and a typo there ("ss") is indistinguishable
/// from a realm, so it silently synced nothing until someone noticed. There
/// is nothing to type now.
#[tauri::command]
pub async fn list_region_realms(region: String) -> Result<Vec<RegionRealm>, String> {
    #[derive(serde::Deserialize)]
    struct Response {
        realms: Vec<RegionRealm2>,
    }
    #[derive(serde::Deserialize)]
    struct RegionRealm2 {
        slug: String,
        name: String,
    }

    let client = crate::sync::build_client();
    let resp = client
        .get("https://api.goldcap.gg/v1/addon/realms")
        .query(&[("region", region.as_str())])
        .send()
        .await
        .map_err(|e| crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT))?;
    if !resp.status().is_success() {
        return Err(format!("realm list failed: HTTP {}", resp.status().as_u16()));
    }
    let body = resp
        .json::<Response>()
        .await
        .map_err(|e| crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT))?;
    Ok(body
        .realms
        .into_iter()
        .map(|r| RegionRealm { slug: r.slug, name: r.name })
        .collect())
}

/// The whole pipeline as data, for the Status screen. The tray menu renders
/// its own single line straight from `SyncStatus::label`.
#[tauri::command]
pub fn get_status(state: State<AppState>) -> crate::status::StatusSnapshot {
    let config = state
        .config
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let status = state
        .status
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let health = crate::health::inspect(Path::new(&config.wow_retail_path));
    let mut snapshot = crate::status::build(&config, &status, &health, crate::luafile::now_unix());
    snapshot.account_plan = crate::account::plan_for(crate::account::plan_store(), &config.companion_token);
    snapshot.home = crate::home::look(&config.companion_token, crate::luafile::now_unix());
    if let Some(dir) = state.config_path.parent() {
        snapshot.games = crate::forever::ForeverState::load_from(&dir.join(crate::forever::STATE_FILE_NAME)).games;
        snapshot.pairing_refused = crate::status::pairing_refused(&config, &status.upload, &snapshot.games);
        crate::status::fill_forever(&mut snapshot, &config);
        snapshot.addons = crate::addon_install::AddonState::load_from(&dir.join(crate::addon_install::STATE_FILE_NAME))
            .lines
            .into_values()
            .collect();
    }
    snapshot
}

#[tauri::command]
pub fn sync_now(state: State<AppState>) -> Result<(), String> {
    state.trigger_tx.try_send(()).map_err(|e| e.to_string())
}

/// Persists `config`, applies the launch-at-startup toggle, and republishes
/// it to the running sync loop so a new `intervalMinutes` (or realm/region)
/// takes effect without restarting the app.
#[tauri::command]
pub fn save_config(app: AppHandle, state: State<AppState>, config: Config) -> Result<(), String> {
    // wow_retail_path and forever_root_path are each set directly by the UI now (per-game
    // Change…/Detect — see detect_wow_path/pick_wow_path for Retail and
    // detect_installs/pick_forever_root for Forever), not derived from a shared root.
    config
        .save_to(&state.config_path)
        .map_err(|e| e.to_string())?;
    crate::autostart::apply(&app, &state.logger, config.launch_at_startup);

    *state.config.lock().unwrap_or_else(|p| p.into_inner()) = config.clone();
    let _ = state.config_tx.send(config);
    state.logger.info("config saved");
    Ok(())
}

/// Trades a pairing code from goldcap.gg/account for a long-lived upload
/// token and stores it in the config. Reuses save_config so the running sync
/// loop picks the token up on its next tick without a restart.
#[tauri::command]
pub async fn pair_with_code(
    app: AppHandle,
    state: State<'_, AppState>,
    code: String,
) -> Result<(), String> {
    let trimmed = code.trim().to_string();
    if trimmed.is_empty() {
        return Err("enter the code from goldcap.gg/account".into());
    }

    // Label the pairing with the machine name so a player with several PCs can
    // tell them apart when revoking one later.
    let label = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "companion".to_string());

    let client = crate::sync::build_client();
    let token = crate::upload::claim_code(&client, &trimmed, &label).await?;

    let mut config = state.config.lock().unwrap_or_else(|p| p.into_inner()).clone();
    config.companion_token = token;
    save_config(app, state.clone(), config)?;
    // goldcap.gg refused the old pairing, not this one: the window stops saying so now, and the
    // sync that follows tries the ledger with the new pairing.
    {
        let mut status = state.status.lock().unwrap_or_else(|p| p.into_inner());
        if status.upload.last_error_kind == Some(crate::upload::UploadFailure::Unauthorized) {
            status.upload.last_error = None;
            status.upload.last_error_kind = None;
        }
    }
    let _ = state.trigger_tx.try_send(());
    Ok(())
}

/// Drops the upload token. Goes through `save_config` so the running sync
/// loop stops uploading on its next tick without a restart. Also removes the
/// previously written `LedgerSummary.lua` and `Runs.lua`, best-effort:
/// otherwise "unpaired means no server data next login" would only hold for
/// a companion that was never paired in the first place.
#[tauri::command]
pub fn unpair(app: AppHandle, state: State<AppState>) -> Result<(), String> {
    let mut config = state
        .config
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    config.companion_token = String::new();

    if !config.wow_retail_path.trim().is_empty() {
        let dir = crate::luafile::addon_dir(Path::new(&config.wow_retail_path));
        if let Err(e) = crate::luafile::remove_ledger_summary(&dir) {
            state
                .logger
                .error(&format!("could not remove ledger summary on unpair: {e}"));
        }
        if let Err(e) = crate::luafile::remove_runs(&dir) {
            state
                .logger
                .error(&format!("could not remove runs on unpair: {e}"));
        }
    }

    // BUY 2.0: a Forever install's lists belong to the account just unpaired, too.
    if let Some(root) = crate::games::forever_root(&config) {
        let retail = config.wow_retail_path.trim();
        let retail_dir = (!retail.is_empty()).then(|| std::path::PathBuf::from(retail));
        for game in crate::games::discover(&root, retail_dir.as_deref())
            .into_iter()
            .filter(|g| g.kind == crate::games::GameKind::Forever)
        {
            if let Err(e) = crate::luafile::remove_runs(&crate::luafile::addon_dir(&game.dir)) {
                state
                    .logger
                    .error(&format!("could not remove Forever runs on unpair: {e}"));
            }
        }
    }

    save_config(app, state.clone(), config)?;
    // The open purchase lots in AppData.lua belong to the account just unpaired: the sync that
    // follows writes the file without them.
    let _ = state.trigger_tx.try_send(());
    Ok(())
}

/// Opens the page that issues pairing codes in the user's browser. The URL
/// is hard-coded and this command takes no argument, so nothing the webview
/// sends can change where it goes — that, not the capability scope, is what
/// makes it safe. `OpenerExt::open_url` is an in-process call and never
/// reaches Tauri's ACL; the scoped `opener:allow-open-url` entry in
/// capabilities/default.json constrains only direct frontend calls to the
/// plugin's own IPC command, which nothing here makes.
#[tauri::command]
pub fn open_account_page(app: AppHandle) -> Result<(), String> {
    open_in_browser(&app, "https://goldcap.gg/account")
}

/// The WoW: Forever card's "See the list on goldcap.gg": that region's strategies page, where the
/// Blue and purple gear list lives. The region is one of the site's own (a market slug's first
/// part); anything else opens the EU page, so nothing the webview sends can point elsewhere.
#[tauri::command]
pub fn open_forever_list(app: AppHandle, region: String) -> Result<(), String> {
    open_in_browser(&app, &forever_list_url(&region))
}

pub fn forever_list_url(region: &str) -> String {
    let region = match region {
        "us" | "eu" | "kr" | "tw" | "cn" => region,
        _ => "eu",
    };
    format!("https://goldcap.gg/forever/{region}/strategies")
}

/// Opens one of the links goldcap.gg sent with the player's own numbers, by its id (`home::link`).
#[tauri::command]
pub fn open_home_link(app: AppHandle, state: State<AppState>, id: String) -> Result<(), String> {
    let token = state.config.lock().unwrap_or_else(|p| p.into_inner()).companion_token.clone();
    let url = crate::home::link(&token, &id).ok_or("This link is no longer there.")?;
    open_in_browser(&app, &url)
}

/// Opens a page in the player's browser. On Linux a browser that is not running yet starts as
/// the companion's child, so it is started through xdg-open without what the companion's own
/// GTK runs with (see linux_env); the opener plugin, which passes all of it on, is the fallback.
pub fn open_in_browser(app: &AppHandle, url: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let mut cmd = std::process::Command::new("xdg-open");
        cmd.arg(url);
        crate::linux_env::for_child(&mut cmd);
        if let Ok(mut child) = cmd.spawn() {
            // xdg-open hands the page over and exits; reap it.
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
    }
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

/// What update, if any, is waiting — so a window that opens after the check
/// shows the same offer as one that was open when it landed.
#[tauri::command]
pub fn update_ready(app: AppHandle) -> Option<crate::updater::UpdateView> {
    use tauri::Manager;
    let state = app.state::<crate::updater::UpdaterState>();
    let staged = state.staged.lock().unwrap_or_else(|p| p.into_inner());
    staged.as_ref().map(|s| crate::updater::view(s.kind(), s.version()))
}

/// The Settings screen's "Check for updates" button: one check right now,
/// whether or not the background check is on. It is the same check the
/// background one runs, so a found update is downloaded, staged and offered
/// in exactly the same way. `None` means this is the latest version.
#[tauri::command]
pub async fn check_for_updates(
    app: AppHandle,
) -> Result<Option<crate::updater::UpdateView>, String> {
    use tauri::Manager;
    let logger = app.state::<AppState>().logger.clone();
    crate::updater::check_once(&app, &logger)
        .await
        .map_err(|e| crate::updater::explain(&e))
}

/// The button in that banner: apply whatever is staged (restart, run the
/// installer, or open the downloads page — see updater::apply_staged).
#[tauri::command]
pub fn install_update(app: AppHandle) {
    crate::updater::apply_staged(&app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gear_list_link_opens_a_known_region_and_nothing_else() {
        assert_eq!(forever_list_url("us"), "https://goldcap.gg/forever/us/strategies");
        assert_eq!(forever_list_url("cn"), "https://goldcap.gg/forever/cn/strategies");
        for odd in ["", "EU", "beta", "eu/../../account", "https://example.com"] {
            assert_eq!(forever_list_url(odd), "https://goldcap.gg/forever/eu/strategies", "{odd}");
        }
    }
}
