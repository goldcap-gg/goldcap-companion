//! Assembles the Status screen's view of the whole pipeline:
//! `goldcap.gg -> companion -> addon` for prices, and `addon -> companion ->
//! goldcap.gg` for the ledger. Pure and time-injected so every state can be
//! tested without a running app.

use crate::config::Config;
use crate::forever::GameStatus;
use crate::health::GameHealth;
use crate::sync::{Missing, SyncErrorStage, SyncStatus};
use crate::upload::{UploadFailure, UploadStats};
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StageHealth {
    Ok,
    /// Nothing is wrong — this link simply is not hooked up yet. Not paired,
    /// or the game has never written a ledger. Must not read as an error.
    NotConnected,
    Broken,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageState {
    pub state: StageHealth,
    /// Unix seconds of this stage's last success. The UI formats it and keeps
    /// re-rendering, so the phrase in `detail` carries no time of its own.
    pub at: Option<i64>,
    pub detail: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusSnapshot {
    pub configured: bool,
    pub paired: bool,
    /// Which games this config has turned on — the Status screen shows one card per game that
    /// is both enabled AND (for Retail) actually configured; a disabled game gets no card at
    /// all rather than a broken-looking one.
    pub retail_enabled: bool,
    pub forever_enabled: bool,
    pub region: String,
    pub realm_slug: String,
    /// The realm follows the character played last (the Status plate says "Your last played
    /// realm" until a sync has named it).
    pub realm_auto: bool,
    /// The realm's own name, as the game or goldcap.gg writes it ("Tarren Mill"), for the
    /// last good Retail tick. `None` until one is known: the UI never shows the slug instead.
    pub realm_name: Option<String>,
    /// Paired, and goldcap.gg refused the token on the last try (the ledger upload, or any
    /// leg of an enabled WoW: Forever install). Settings must not say "Paired" then.
    pub pairing_refused: bool,
    /// Retail is on and its last tick could not reach goldcap.gg (no connection, 5xx, 429).
    pub site_unreachable: bool,
    pub syncing: bool,
    pub next_tick_at: Option<i64>,
    pub interval_minutes: u32,
    pub prices: StageState,
    pub addon: StageState,
    pub ledger: StageState,
    /// The whole-market payload the last good tick wrote: item count and snapshot
    /// time (unix seconds). The UI dates it itself, like the stage times.
    pub market_items: Option<u32>,
    pub market_ts: Option<i64>,
    /// The region the player's own files say they play on, when the saved one differs (auto
    /// realm mode, Retail on). The Status screen offers "Switch to <REGION>"; nothing switches
    /// by itself.
    pub region_hint: Option<String>,
    pub version: String,
    /// The paired account's plan as goldcap.gg last named it to this pairing, `None` while it
    /// has not (unpaired, or no answer yet). Filled by `get_status` from `account::plan_store`.
    pub account_plan: Option<crate::account::Plan>,
    /// The player's own auction house as goldcap.gg last answered it, passed on as it came;
    /// `None` until it has. Filled by `get_status` from `home::look`.
    pub home: Option<serde_json::Value>,
    pub games: Vec<crate::forever::GameStatus>,
    /// The WoW: Forever folder the player set, when the game is not in it. Filled by
    /// `fill_forever`.
    pub forever_missing: Option<String>,
    /// That folder when the game is in it, but GoldCap has saved nothing there yet: a copy nobody
    /// has played, or the wrong one of two. Filled by `fill_forever`.
    pub forever_unsaved: Option<String>,
    /// Who looks after the GoldCap addon in each game install; filled from the
    /// addon install's state file by `get_status`.
    pub addons: Vec<crate::addon_install::AddonLine>,
}

fn unix(at: SystemTime) -> Option<i64> {
    at.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

fn stage(state: StageHealth, at: Option<i64>, detail: &str, error: Option<String>) -> StageState {
    StageState { state, at, detail: detail.to_string(), error }
}

pub fn build(
    config: &Config,
    status: &SyncStatus,
    health: &GameHealth,
    _now: i64,
) -> StatusSnapshot {
    let configured = config.is_complete();
    let paired = !config.companion_token.trim().is_empty();

    // A player who turned Retail off entirely reads as "quiet off", never as a broken stage —
    // the Status screen skips these rows outright when `retailEnabled` is false, but the
    // snapshot itself must already say something harmless in case anything ever reads them
    // without checking that flag first (fixtures, a future screen).
    let last_good = status.last_success_at.and_then(unix);
    let region_upper = config.region.to_string().to_uppercase();
    let prices = if !config.retail_enabled {
        stage(StageHealth::NotConnected, None, "Retail is off", None)
    } else if !configured {
        stage(StageHealth::NotConnected, None, "Waiting for setup", None)
    } else if let Some(SyncErrorStage::Setup(missing)) = status.last_error_stage {
        // The tick never asked goldcap.gg: say what is missing and where it is set, never that
        // the site could not be reached.
        let (detail, what) = match missing {
            Missing::Folder => ("No Retail folder set".to_string(), "Pick your Retail folder in Settings."),
            Missing::Realm if config.realm_auto => (
                format!("No {region_upper} realm to fetch"),
                "Log in to a character once, or pick your realm in Settings.",
            ),
            Missing::Realm => (format!("No {region_upper} realm to fetch"), "Pick your realm in Settings."),
        };
        stage(StageHealth::Broken, last_good, &detail, Some(what.to_string()))
    } else if status.last_error_stage == Some(SyncErrorStage::Unreachable) {
        // A broken link is still a link that worked at some point: keep
        // showing when, the same way the ledger stage below does, rather
        // than dropping it the moment this tick fails.
        stage(StageHealth::Broken, last_good, "Could not reach goldcap.gg", status.last_error.clone())
    } else if status.last_error_stage == Some(SyncErrorStage::Prices) {
        stage(StageHealth::Broken, last_good, "goldcap.gg sent no prices", status.last_error.clone())
    } else if let Some(at) = last_good {
        stage(StageHealth::Ok, Some(at), "Fetched from goldcap.gg", None)
    } else {
        stage(StageHealth::NotConnected, None, "No sync yet", None)
    };

    let addon = if !config.retail_enabled {
        stage(StageHealth::NotConnected, None, "Retail is off", None)
    } else if !configured {
        stage(StageHealth::NotConnected, None, "Waiting for setup", None)
    } else if !health.addon_installed {
        stage(
            StageHealth::Broken,
            None,
            "The GoldCap addon is not installed",
            None,
        )
    } else if status.last_error_stage == Some(SyncErrorStage::Addon) {
        // The fetch worked (that is exactly what puts an error in this
        // stage instead of Prices) — this is a write problem specifically.
        // `install_ok` (WTF/Account exists) separates a real, played
        // install that just failed to write from a folder that was never
        // actually run: the former is worth troubleshooting as a broken
        // link, the latter is more likely the wrong folder entirely.
        let detail = if health.install_ok {
            "Could not write price data"
        } else {
            "This doesn't look like a played WoW install"
        };
        stage(
            StageHealth::Broken,
            health.app_data_written_at,
            detail,
            status.last_error.clone(),
        )
    } else if let Some(at) = health.app_data_written_at {
        stage(StageHealth::Ok, Some(at), "Written to GoldCap_AppData", None)
    } else {
        stage(StageHealth::NotConnected, None, "No price file written yet", None)
    };

    let ledger = if !config.retail_enabled {
        stage(StageHealth::NotConnected, None, "Retail is off", None)
    } else if !configured {
        stage(StageHealth::NotConnected, None, "Waiting for setup", None)
    } else if !paired {
        stage(
            StageHealth::NotConnected,
            None,
            "Not paired, nothing is uploaded",
            None,
        )
    } else if let Some(text) = status.upload.last_error.clone() {
        let at = status.upload.last_upload_at;
        // A kind is saved with every error since it existed; one without is read as a refusal.
        match status.upload.last_error_kind.unwrap_or(UploadFailure::Refused) {
            UploadFailure::Unauthorized => stage(
                StageHealth::Broken,
                at,
                "Pairing refused",
                Some("Your sales wait on this computer until you pair again.".into()),
            ),
            // Not a refusal: the rows wait and go with a later sync.
            UploadFailure::Unreachable => {
                let detail = match status.upload.pending {
                    0 => "Waiting for goldcap.gg".to_string(),
                    1 => "1 row waits for goldcap.gg".to_string(),
                    n => format!("{n} rows wait for goldcap.gg"),
                };
                stage(StageHealth::NotConnected, at, &detail, None)
            }
            UploadFailure::Refused => stage(
                StageHealth::Broken,
                at,
                "Upload was refused",
                Some(format!("{text}. The Companion tries again with the next sync.")),
            ),
            UploadFailure::Unreadable => stage(StageHealth::Broken, at, "Could not read the ledger", Some(text)),
        }
    } else if health.saved_vars_written_at.is_none() {
        stage(
            StageHealth::NotConnected,
            None,
            "No ledger yet: launch WoW with GoldCap",
            None,
        )
    } else {
        // The window adds when; rows still to go are named, an empty queue goes without saying.
        let detail = match status.upload.pending {
            0 => format!("{} rows sent", status.upload.total_sent),
            n => format!("{} rows sent · {n} queued", status.upload.total_sent),
        };
        stage(StageHealth::Ok, status.upload.last_upload_at, &detail, None)
    };

    StatusSnapshot {
        configured,
        paired,
        retail_enabled: config.retail_enabled,
        forever_enabled: config.forever_enabled,
        region: config.region.to_string(),
        realm_slug: config.realm_slug.clone(),
        realm_auto: config.realm_auto,
        realm_name: status.realm_name.clone().filter(|_| config.retail_enabled),
        pairing_refused: pairing_refused(config, &status.upload, &[]),
        site_unreachable: config.retail_enabled && status.last_error_stage == Some(SyncErrorStage::Unreachable),
        syncing: status.syncing,
        next_tick_at: status.next_tick_at.and_then(unix),
        interval_minutes: config.interval_minutes,
        prices,
        addon,
        ledger,
        market_items: status.region.map(|r| r.items),
        market_ts: status.region.map(|r| r.ts),
        // Dropped once it matches the saved region: the switch is saved before the next tick
        // has had its say.
        region_hint: status
            .region_hint
            .filter(|r| config.retail_enabled && config.realm_auto && *r != config.region)
            .map(|r| r.to_string()),
        version: env!("CARGO_PKG_VERSION").to_string(),
        account_plan: None,
        home: None,
        games: Vec::new(),
        forever_missing: None,
        forever_unsaved: None,
        addons: Vec::new(),
    }
}

/// `games` lists the installs whose GoldCap has saved something. Before that, a WoW: Forever that
/// is on had no card at all, so the window waited for a first scan with nothing under it, whether
/// the game had yet to save or was not in that folder. This gives each client found there its
/// card, and names the folder when there is none.
///
/// A client missing from Retail's own folder is not named (`Config::forever_root_is_retails`).
/// Runs on every poll of the window, so it only lists folders and opens no save.
pub fn fill_forever(snapshot: &mut StatusSnapshot, config: &Config) {
    use crate::games::GameKind;
    if !config.forever_enabled || snapshot.games.iter().any(|g| g.game == GameKind::Forever) {
        return;
    }
    let Some(root) = crate::games::forever_root(config) else { return };
    let folders = crate::games::forever_folders(&root);
    let shown = Some(root.to_string_lossy().into_owned());
    if folders.is_empty() {
        snapshot.forever_missing = shown.filter(|_| !config.forever_root_is_retails());
    } else if !crate::games::any_saved(&root, &folders) {
        snapshot.forever_unsaved = shown;
    }
    snapshot.games.extend(folders.into_iter().map(|folder| GameStatus {
        folder,
        game: GameKind::Forever,
        state: Default::default(),
    }));
}

/// Paired, and goldcap.gg refused the token on its last try: the Retail ledger upload (while
/// Retail is on), or any leg of an enabled WoW: Forever install. Unpaired is never refused.
pub fn pairing_refused(config: &Config, upload: &UploadStats, games: &[GameStatus]) -> bool {
    let paired = !config.companion_token.trim().is_empty();
    let retail = config.retail_enabled
        && upload.last_error.is_some()
        && upload.last_error_kind == Some(UploadFailure::Unauthorized);
    // A Forever refusal belongs to the token it was made with: a pairing made since then has not
    // been refused, even before the next sync has tried it. A refusal saved before the token was
    // noted with it still counts.
    let print = crate::forever::token_print(&config.companion_token);
    let forever = config.forever_enabled
        && games.iter().any(|g| {
            g.game == crate::games::GameKind::Forever
                && g.state.unauthorized
                && g.state.refused_token.as_deref().map_or(true, |p| p == print)
        });
    paired && (retail || forever)
}

/// "just now", "4 min ago", "3 h ago", "2 d ago": the words the window uses too.
fn ago(at: i64, now: i64) -> String {
    let elapsed = (now - at).max(0);
    if elapsed < 60 {
        "just now".to_string()
    } else if elapsed < 3600 {
        format!("{} min ago", elapsed / 60)
    } else if elapsed < 86_400 {
        format!("{} h ago", elapsed / 3600)
    } else {
        format!("{} d ago", elapsed / 86_400)
    }
}

/// The tray's one status line, for whichever games are on: the first thing the player has to
/// act on, else when the Companion last brought anything in. Short, whole and in plain words;
/// the menu never cuts it. `games` are the Forever installs from `forever.json`.
pub fn tray_line(config: &Config, status: &SyncStatus, games: &[GameStatus], now: i64) -> String {
    if !config.is_complete() {
        return "Not set up yet".to_string();
    }
    if pairing_refused(config, &status.upload, games) {
        return "Pairing refused: open the Companion to pair again".to_string();
    }
    if config.retail_enabled {
        match status.last_error_stage {
            Some(SyncErrorStage::Setup(Missing::Folder)) => return "Prices are not updating: no Retail folder set".to_string(),
            Some(SyncErrorStage::Setup(Missing::Realm)) => return "Prices are not updating: no realm set".to_string(),
            Some(SyncErrorStage::Unreachable) => return "Prices are not updating: goldcap.gg can't be reached".to_string(),
            Some(SyncErrorStage::Prices) => return "Prices are not updating".to_string(),
            Some(SyncErrorStage::Addon) => return "Prices could not be written to the addon".to_string(),
            None => {}
        }
    }
    let forever: Vec<&GameStatus> = if config.forever_enabled {
        games.iter().filter(|g| g.game == crate::games::GameKind::Forever).collect()
    } else {
        Vec::new()
    };
    if forever.iter().any(|g| g.state.skipped.is_some()) {
        return "Your last WoW: Forever scan was not sent".to_string();
    }
    if forever.iter().any(|g| g.state.scan_waits) {
        return "Your WoW: Forever scan waits for goldcap.gg".to_string();
    }
    let retail_at = status.last_success_at.and_then(unix).filter(|_| config.retail_enabled);
    let forever_at = forever.iter().flat_map(|g| [g.state.crowd_written_at, g.state.last_sent_at]).flatten().max();
    match retail_at.max(forever_at) {
        Some(at) => format!("Everything works, synced {}", ago(at, now)),
        None if config.retail_enabled => "Not synced yet".to_string(),
        None if forever.iter().any(|g| g.state.last_scan_at.is_some()) => {
            "Waiting for prices for your auction house".to_string()
        }
        None => "Waiting for your first scan".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Region};
    use crate::health::GameHealth;
    use crate::sync::{SyncErrorStage, SyncStatus};
    use std::time::{Duration, SystemTime};

    const NOW: i64 = 1_785_600_000;

    fn configured() -> Config {
        Config {
            region: Region::Eu,
            realm_slug: "dentarg".into(),
            wow_retail_path: "/tmp/wow/_retail_".into(),
            forever_root_path: "/tmp/wow".into(),
            retail_enabled: true,
            ..Config::default()
        }
    }

    fn healthy() -> GameHealth {
        GameHealth {
            install_ok: true,
            addon_installed: true,
            app_data_written_at: Some(NOW - 240),
            saved_vars_written_at: Some(NOW - 3600),
        }
    }

    #[test]
    fn the_region_hint_shows_only_in_auto_mode_and_only_while_it_differs() {
        let status = SyncStatus { region_hint: Some(Region::Us), ..SyncStatus::default() };
        let auto = Config { realm_auto: true, ..configured() };
        assert_eq!(build(&auto, &status, &healthy(), NOW).region_hint.as_deref(), Some("us"));
        // Switched, and the next tick has not run yet.
        let switched = Config { region: Region::Us, ..auto.clone() };
        assert_eq!(build(&switched, &status, &healthy(), NOW).region_hint, None);
        let pinned = Config { realm_auto: false, ..auto.clone() };
        assert_eq!(build(&pinned, &status, &healthy(), NOW).region_hint, None);
        let retail_off = Config { retail_enabled: false, ..auto };
        assert_eq!(build(&retail_off, &status, &healthy(), NOW).region_hint, None);
    }

    #[test]
    fn an_unconfigured_companion_reports_every_stage_as_not_connected() {
        let snap = build(&Config::default(), &SyncStatus::default(), &GameHealth::default(), NOW);
        assert!(!snap.configured);
        assert_eq!(snap.prices.state, StageHealth::NotConnected);
        assert_eq!(snap.addon.state, StageHealth::NotConnected);
        assert_eq!(snap.ledger.state, StageHealth::NotConnected);
    }

    #[test]
    fn a_healthy_paired_companion_reports_three_green_stages() {
        let mut config = configured();
        config.companion_token = "tok".into();
        let status = SyncStatus {
            last_success_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(NOW as u64 - 240)),
            last_success_realm: Some("dentarg".into()),
            upload: crate::upload::UploadStats {
                total_sent: 142,
                last_upload_at: Some(NOW - 240),
                pending: 0,
                last_error: None,
                last_error_kind: None,
            },
            ..SyncStatus::default()
        };

        let snap = build(&config, &status, &healthy(), NOW);
        assert!(snap.configured);
        assert!(snap.paired);
        assert_eq!(snap.prices.state, StageHealth::Ok);
        assert_eq!(snap.addon.state, StageHealth::Ok);
        assert_eq!(snap.ledger.state, StageHealth::Ok);
        assert_eq!(snap.prices.at, Some(NOW - 240));
        assert_eq!(snap.addon.at, Some(NOW - 240));
        assert!(snap.ledger.detail.contains("142"));
    }

    #[test]
    fn a_fetch_error_breaks_only_the_prices_stage() {
        let mut config = configured();
        config.companion_token = "tok".into();
        let status = SyncStatus {
            last_error: Some("unexpected status 500".into()),
            last_error_stage: Some(SyncErrorStage::Prices),
            upload: crate::upload::UploadStats { total_sent: 1, ..Default::default() },
            ..SyncStatus::default()
        };

        let snap = build(&config, &status, &healthy(), NOW);
        assert_eq!(snap.prices.state, StageHealth::Broken);
        assert_eq!(snap.prices.error.as_deref(), Some("unexpected status 500"));
        assert_eq!(snap.addon.state, StageHealth::Ok, "a stale file is still a written file");
        assert_eq!(snap.ledger.state, StageHealth::Ok);
    }

    #[test]
    fn a_write_failure_attributes_to_the_addon_stage_not_prices() {
        // The fetch succeeded this tick — apply_import_string is what threw
        // — so prices must read as fine and the failure must land on addon.
        let mut config = configured();
        config.companion_token = "tok".into();
        let status = SyncStatus {
            last_success_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(NOW as u64 - 30)),
            last_success_realm: Some("dentarg".into()),
            last_error: Some("failed to write addon files: permission denied".into()),
            last_error_stage: Some(SyncErrorStage::Addon),
            ..SyncStatus::default()
        };

        let snap = build(&config, &status, &healthy(), NOW);
        assert_eq!(
            snap.prices.state,
            StageHealth::Ok,
            "the site was reached fine, only the addon write failed"
        );
        assert_eq!(snap.addon.state, StageHealth::Broken);
        assert!(snap.addon.error.as_deref().unwrap().contains("permission denied"));
    }

    #[test]
    fn a_write_failure_on_a_never_played_folder_says_so() {
        let mut config = configured();
        config.companion_token = "tok".into();
        let health = GameHealth { install_ok: false, ..healthy() };
        let status = SyncStatus {
            last_success_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(NOW as u64 - 30)),
            last_error: Some("failed to write addon files: not found".into()),
            last_error_stage: Some(SyncErrorStage::Addon),
            ..SyncStatus::default()
        };

        let snap = build(&config, &status, &health, NOW);
        assert_eq!(snap.addon.state, StageHealth::Broken);
        assert!(snap.addon.detail.contains("played"));
    }

    #[test]
    fn a_broken_prices_stage_still_reports_its_last_good_timestamp() {
        let config = configured();
        let last_good = NOW - 5_000;
        let status = SyncStatus {
            last_success_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(last_good as u64)),
            last_success_realm: Some("dentarg".into()),
            last_error: Some("request failed: connection refused".into()),
            last_error_stage: Some(SyncErrorStage::Prices),
            ..SyncStatus::default()
        };

        let snap = build(&config, &status, &healthy(), NOW);
        assert_eq!(snap.prices.state, StageHealth::Broken);
        assert_eq!(
            snap.prices.at,
            Some(last_good),
            "a broken link should still show when it last worked, same as the ledger stage does"
        );
    }

    #[test]
    fn a_missing_addon_breaks_the_addon_stage_even_when_prices_arrive() {
        let health = GameHealth { addon_installed: false, ..healthy() };
        let snap = build(&configured(), &SyncStatus::default(), &health, NOW);
        assert_eq!(snap.addon.state, StageHealth::Broken);
        assert!(snap.addon.detail.contains("not installed"));
    }

    #[test]
    fn an_unpaired_ledger_is_not_connected_rather_than_broken() {
        let snap = build(&configured(), &SyncStatus::default(), &healthy(), NOW);
        assert_eq!(
            snap.ledger.state,
            StageHealth::NotConnected,
            "choosing not to pair is not a failure"
        );
        assert!(!snap.paired);
    }

    #[test]
    fn a_paired_companion_that_has_never_seen_the_game_says_so() {
        let mut config = configured();
        config.companion_token = "tok".into();
        let health = GameHealth { saved_vars_written_at: None, ..healthy() };

        let snap = build(&config, &SyncStatus::default(), &health, NOW);
        assert_eq!(snap.ledger.state, StageHealth::NotConnected);
        assert!(snap.ledger.detail.contains("launch WoW"));
    }

    fn upload_failed(kind: UploadFailure, text: &str, pending: u64) -> SyncStatus {
        SyncStatus {
            upload: crate::upload::UploadStats {
                total_sent: 10,
                pending,
                last_error: Some(text.into()),
                last_error_kind: Some(kind),
                ..Default::default()
            },
            ..SyncStatus::default()
        }
    }

    fn paired() -> Config {
        Config { companion_token: "tok".into(), ..configured() }
    }

    #[test]
    fn the_ledger_line_names_rows_still_to_go_and_leaves_an_empty_queue_unsaid() {
        let mut status = SyncStatus::default();
        status.upload.total_sent = 142;
        status.upload.last_upload_at = Some(NOW - 240);
        assert_eq!(build(&paired(), &status, &healthy(), NOW).ledger.detail, "142 rows sent");
        status.upload.pending = 8;
        assert_eq!(build(&paired(), &status, &healthy(), NOW).ledger.detail, "142 rows sent · 8 queued");
    }

    #[test]
    fn an_upload_the_site_answered_with_another_status_breaks_the_ledger_stage() {
        let snap = build(&paired(), &upload_failed(UploadFailure::Refused, "goldcap.gg answered 400", 4), &healthy(), NOW);
        assert_eq!(snap.ledger.state, StageHealth::Broken);
        assert_eq!(snap.ledger.detail, "Upload was refused");
        assert_eq!(
            snap.ledger.error.as_deref(),
            Some("goldcap.gg answered 400. The Companion tries again with the next sync.")
        );
        assert!(!snap.pairing_refused);
    }

    #[test]
    fn a_refused_pairing_says_so_in_plain_words_and_flags_the_snapshot() {
        let snap = build(&paired(), &upload_failed(UploadFailure::Unauthorized, "goldcap.gg answered 401", 4), &healthy(), NOW);
        assert_eq!(snap.ledger.state, StageHealth::Broken);
        assert_eq!(snap.ledger.detail, "Pairing refused");
        let error = snap.ledger.error.unwrap();
        assert!(!error.contains("401") && !error.contains("Unauthorized"), "{error}");
        assert!(snap.pairing_refused);
    }

    #[test]
    fn a_site_that_cannot_be_reached_is_rows_waiting_not_a_refusal() {
        let snap = build(&paired(), &upload_failed(UploadFailure::Unreachable, "request failed: timed out after 20 s", 8), &healthy(), NOW);
        assert_eq!(snap.ledger.state, StageHealth::NotConnected);
        assert_eq!(snap.ledger.detail, "8 rows wait for goldcap.gg");
        assert_eq!(snap.ledger.error, None);
        assert!(!snap.pairing_refused);
        let one = build(&paired(), &upload_failed(UploadFailure::Unreachable, "x", 1), &healthy(), NOW);
        assert_eq!(one.ledger.detail, "1 row waits for goldcap.gg");
    }

    #[test]
    fn an_error_saved_without_a_kind_still_breaks_the_ledger_stage() {
        let mut status = upload_failed(UploadFailure::Refused, "goldcap.gg answered 400", 1);
        status.upload.last_error_kind = None;
        assert_eq!(build(&paired(), &status, &healthy(), NOW).ledger.state, StageHealth::Broken);
    }

    #[test]
    fn a_missing_realm_or_folder_is_named_never_blamed_on_the_site() {
        for (missing, auto, detail, hint) in [
            (Missing::Realm, true, "No EU realm to fetch", "Log in to a character once"),
            (Missing::Realm, false, "No EU realm to fetch", "Pick your realm in Settings."),
            (Missing::Folder, false, "No Retail folder set", "Pick your Retail folder"),
        ] {
            let config = Config { realm_auto: auto, ..configured() };
            let status = SyncStatus {
                last_error: Some("no realm to fetch".into()),
                last_error_stage: Some(SyncErrorStage::Setup(missing)),
                ..SyncStatus::default()
            };
            let snap = build(&config, &status, &healthy(), NOW);
            assert_eq!(snap.prices.state, StageHealth::Broken);
            assert_eq!(snap.prices.detail, detail);
            assert!(snap.prices.error.as_deref().unwrap().starts_with(hint), "{:?}", snap.prices.error);
            assert!(!snap.prices.detail.contains("reach"));
            assert!(!snap.site_unreachable);
        }
    }

    #[test]
    fn a_site_that_cannot_be_reached_says_so_and_flags_the_snapshot() {
        let status = SyncStatus {
            last_error: Some("timed out after 60 s".into()),
            last_error_stage: Some(SyncErrorStage::Unreachable),
            ..SyncStatus::default()
        };
        let snap = build(&configured(), &status, &healthy(), NOW);
        assert_eq!(snap.prices.detail, "Could not reach goldcap.gg");
        assert_eq!(snap.prices.error.as_deref(), Some("timed out after 60 s"));
        assert!(snap.site_unreachable);
        let off = build(&Config { retail_enabled: false, forever_enabled: true, ..configured() }, &status, &healthy(), NOW);
        assert!(!off.site_unreachable, "Retail off never reports Retail's site trouble");
    }

    #[test]
    fn the_realm_name_reaches_the_snapshot_and_the_slug_is_never_dressed_up_as_one() {
        let named = SyncStatus { realm_name: Some("Tarren Mill".into()), ..SyncStatus::default() };
        assert_eq!(build(&configured(), &named, &healthy(), NOW).realm_name.as_deref(), Some("Tarren Mill"));
        let snap = build(&configured(), &SyncStatus::default(), &healthy(), NOW);
        assert_eq!(snap.realm_name, None);
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("\"realmName\":null"), "{json}");
    }

    fn forever_game(state: crate::forever::InstallState) -> GameStatus {
        GameStatus { folder: "_forever_".into(), game: crate::games::GameKind::Forever, state }
    }

    #[test]
    fn a_forever_install_whose_token_was_refused_is_a_refused_pairing_while_forever_is_on() {
        let refused = forever_game(crate::forever::InstallState { unauthorized: true, ..Default::default() });
        let both = Config { forever_enabled: true, ..paired() };
        assert!(pairing_refused(&both, &UploadStats::default(), std::slice::from_ref(&refused)));
        let forever_off = Config { forever_enabled: false, ..paired() };
        assert!(!pairing_refused(&forever_off, &UploadStats::default(), std::slice::from_ref(&refused)));
        let unpaired = Config { companion_token: String::new(), ..both };
        assert!(!pairing_refused(&unpaired, &UploadStats::default(), &[refused]), "no token, nothing to refuse");
    }

    #[test]
    fn a_forever_refusal_belongs_to_the_pairing_it_refused() {
        let config = Config { forever_enabled: true, ..paired() };
        let print = crate::forever::token_print(&config.companion_token);
        let this_token = forever_game(crate::forever::InstallState { unauthorized: true, refused_token: Some(print), ..Default::default() });
        assert!(pairing_refused(&config, &UploadStats::default(), &[this_token]));
        let old_token = forever_game(crate::forever::InstallState {
            unauthorized: true,
            refused_token: Some(crate::forever::token_print("old")),
            ..Default::default()
        });
        assert!(!pairing_refused(&config, &UploadStats::default(), &[old_token]), "paired again since");
    }

    // ---- the tray line ----

    fn forever_only() -> Config {
        Config {
            retail_enabled: false,
            forever_enabled: true,
            forever_root_path: "/tmp/wow".into(),
            ..Config::default()
        }
    }

    #[test]
    fn a_forever_only_player_is_told_when_the_companion_last_brought_prices_in() {
        let game = forever_game(crate::forever::InstallState {
            last_scan_at: Some(NOW - 3600),
            last_sent_at: Some(NOW - 720),
            crowd_written_at: Some(NOW - 240),
            ..Default::default()
        });
        assert_eq!(tray_line(&forever_only(), &SyncStatus::default(), &[game], NOW), "Everything works, synced 4 min ago");
    }

    #[test]
    fn a_forever_only_player_before_anything_came_is_told_what_it_waits_for() {
        let config = forever_only();
        assert_eq!(tray_line(&config, &SyncStatus::default(), &[], NOW), "Waiting for your first scan");
        let scanned = forever_game(crate::forever::InstallState { last_scan_at: Some(NOW - 60), ..Default::default() });
        assert_eq!(tray_line(&config, &SyncStatus::default(), &[scanned], NOW), "Waiting for prices for your auction house");
        let skipped = forever_game(crate::forever::InstallState { skipped: Some("x".into()), crowd_written_at: Some(NOW), ..Default::default() });
        assert_eq!(tray_line(&config, &SyncStatus::default(), &[skipped], NOW), "Your last WoW: Forever scan was not sent");
        let waits = forever_game(crate::forever::InstallState { scan_waits: true, crowd_written_at: Some(NOW), ..Default::default() });
        assert_eq!(tray_line(&config, &SyncStatus::default(), &[waits], NOW), "Your WoW: Forever scan waits for goldcap.gg");
    }

    #[test]
    fn forever_turned_off_never_speaks_in_the_tray() {
        let game = forever_game(crate::forever::InstallState { crowd_written_at: Some(NOW - 60), ..Default::default() });
        let retail_only = Config { forever_enabled: false, ..configured() };
        assert_eq!(tray_line(&retail_only, &SyncStatus::default(), &[game], NOW), "Not synced yet");
    }

    #[test]
    fn the_tray_names_the_newest_sync_across_both_games() {
        let config = Config { forever_enabled: true, ..configured() };
        let status = SyncStatus {
            last_success_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(NOW as u64 - 7200)),
            ..SyncStatus::default()
        };
        let game = forever_game(crate::forever::InstallState { crowd_written_at: Some(NOW - 30), ..Default::default() });
        assert_eq!(tray_line(&config, &status, &[game], NOW), "Everything works, synced just now");
        assert_eq!(tray_line(&config, &status, &[], NOW), "Everything works, synced 2 h ago");
    }

    #[test]
    fn the_tray_says_what_stops_prices_first_in_plain_words_and_whole() {
        let config = configured();
        for (stage, line) in [
            (SyncErrorStage::Setup(Missing::Realm), "Prices are not updating: no realm set"),
            (SyncErrorStage::Setup(Missing::Folder), "Prices are not updating: no Retail folder set"),
            (SyncErrorStage::Unreachable, "Prices are not updating: goldcap.gg can't be reached"),
            (SyncErrorStage::Addon, "Prices could not be written to the addon"),
        ] {
            let status = SyncStatus {
                last_error: Some("x".repeat(400)),
                last_error_stage: Some(stage),
                ..SyncStatus::default()
            };
            let got = tray_line(&config, &status, &[], NOW);
            assert_eq!(got, line);
            assert!(!got.contains('\u{2026}') && !got.contains('\u{2014}') && !got.contains('\u{2013}'));
        }
    }

    #[test]
    fn a_refused_pairing_comes_first_in_the_tray() {
        let status = upload_failed(UploadFailure::Unauthorized, "goldcap.gg answered 401", 3);
        assert_eq!(tray_line(&paired(), &status, &[], NOW), "Pairing refused: open the Companion to pair again");
        let unfinished = Config { realm_slug: String::new(), realm_auto: false, ..paired() };
        assert_eq!(tray_line(&unfinished, &status, &[], NOW), "Not set up yet");
    }

    #[test]
    fn the_in_flight_flag_and_schedule_survive_serialization() {
        let status = SyncStatus {
            syncing: true,
            next_tick_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(NOW as u64 + 1560)),
            ..SyncStatus::default()
        };
        let snap = build(&configured(), &status, &healthy(), NOW);
        assert!(snap.syncing);
        assert_eq!(snap.next_tick_at, Some(NOW + 1560));

        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("\"realmSlug\":\"dentarg\""));
        assert!(json.contains("\"nextTickAt\""));
        assert!(json.contains("\"notConnected\"") || json.contains("\"ok\""));
    }

    /// The window (ui/lib/format.js) reads these names; a rename here would empty a row while
    /// every Rust test stays green.
    #[test]
    fn the_snapshot_spells_every_field_the_window_reads_the_way_it_reads_it() {
        let status = SyncStatus { realm_name: Some("Tarren Mill".into()), ..SyncStatus::default() };
        let mut snap = build(&Config { forever_enabled: true, realm_auto: true, ..paired() }, &status, &healthy(), NOW);
        snap.games = vec![forever_game(crate::forever::InstallState {
            market: Some("eu-thunderfury-horde".into()),
            realm: Some("Thunderfury".into()),
            faction: Some("Horde".into()),
            last_scan_at: Some(NOW),
            last_sent_at: Some(NOW),
            sent_items: Some(2310),
            note: Some("a note".into()),
            crowd_written_at: Some(NOW),
            unauthorized: true,
            skipped: Some("why".into()),
            scan_waits: true,
            reload_for_prices: true,
            gear: Some(crate::forever::GearStatus {
                state: crate::forever::GearState::NotPro,
                items: Some(37),
                written_at: Some(NOW),
                fetched_at: Some(NOW),
            }),
            ..Default::default()
        })];
        let json = serde_json::to_value(&snap).unwrap();
        for key in [
            "configured", "paired", "retailEnabled", "foreverEnabled", "region", "realmSlug", "realmAuto", "realmName",
            "pairingRefused", "siteUnreachable", "syncing", "nextTickAt", "prices", "addon", "ledger", "marketItems",
            "regionHint", "version", "accountPlan", "games", "addons",
        ] {
            assert!(json.get(key).is_some(), "snapshot has no {key}: {json}");
        }
        assert_eq!(json["realmName"], "Tarren Mill");
        assert_eq!(json["realmAuto"], true);
        let game = &json["games"][0];
        for key in [
            "folder", "game", "market", "realm", "faction", "lastScanAt", "lastSentAt", "sentItems", "note", "waiting",
            "crowdWrittenAt", "unauthorized", "skipped", "scanWaits", "reloadForPrices", "gear",
        ] {
            assert!(game.get(key).is_some(), "a game has no {key}: {game}");
        }
        assert_eq!(game["game"], "forever");
        assert_eq!(game["gear"]["state"], "notPro");
        for key in ["items", "writtenAt", "fetchedAt"] {
            assert!(game["gear"].get(key).is_some(), "the gear line has no {key}: {game}");
        }
    }

    #[test]
    fn the_region_payload_count_and_age_reach_the_snapshot() {
        let status = SyncStatus {
            last_success_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(NOW as u64 - 60)),
            region: Some(crate::region::RegionSummary {
                items: 9439,
                ts: NOW - 2400,
            }),
            ..SyncStatus::default()
        };
        let snap = build(&configured(), &status, &healthy(), NOW);
        assert_eq!(snap.market_items, Some(9439));
        assert_eq!(snap.market_ts, Some(NOW - 2400));
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("\"marketItems\":9439"), "{json}");
        assert!(json.contains("\"marketTs\""), "{json}");
    }

    #[test]
    fn no_region_payload_leaves_the_market_fields_empty() {
        let snap = build(&configured(), &SyncStatus::default(), &healthy(), NOW);
        assert_eq!(snap.market_items, None);
        assert_eq!(snap.market_ts, None);
    }

    #[test]
    fn the_enabled_flags_reach_the_snapshot() {
        let mut config = configured();
        config.forever_enabled = true;
        let snap = build(&config, &SyncStatus::default(), &healthy(), NOW);
        assert!(snap.retail_enabled);
        assert!(snap.forever_enabled);
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("\"retailEnabled\":true"), "{json}");
        assert!(json.contains("\"foreverEnabled\":true"), "{json}");
    }

    // Retail off reads as quiet, not broken — a Forever-only player must never see "The GoldCap
    // addon is not installed" just because they never pointed the companion at a retail folder.
    #[test]
    fn retail_disabled_reports_every_retail_stage_as_off_not_broken() {
        let config = Config { retail_enabled: false, forever_enabled: true, ..Config::default() };
        let snap = build(&config, &SyncStatus::default(), &GameHealth::default(), NOW);
        assert_eq!(snap.prices.state, StageHealth::NotConnected);
        assert_eq!(snap.addon.state, StageHealth::NotConnected);
        assert_eq!(snap.ledger.state, StageHealth::NotConnected);
        assert!(snap.prices.detail.contains("off"));
    }

    fn forever_at(root: &std::path::Path) -> Config {
        Config {
            forever_enabled: true,
            forever_root_path: root.to_string_lossy().into_owned(),
            companion_token: "tok".into(),
            ..Config::default()
        }
    }

    fn snap_of(config: &Config) -> StatusSnapshot {
        let mut snap = build(config, &SyncStatus::default(), &GameHealth::default(), NOW);
        fill_forever(&mut snap, config);
        snap
    }

    // A Steam Deck, 31.12.2026: paired, "Waiting for your first scan" for as long as it ran, and
    // nothing under it. The window has to say the game is not where it looks.
    #[test]
    fn a_forever_folder_without_the_game_is_named() {
        let root = tempfile::tempdir().unwrap();
        let config = forever_at(root.path());
        std::fs::create_dir_all(root.path().join("_retail_")).unwrap();
        let snap = snap_of(&config);
        assert_eq!(snap.forever_missing.as_deref(), Some(config.forever_root_path.as_str()));
        assert_eq!(snap.forever_unsaved, None);
        assert!(snap.games.is_empty());
        // Gone altogether: a card taken out, a prefix made anew.
        let gone = forever_at(&root.path().join("gone"));
        assert_eq!(snap_of(&gone).forever_missing.as_deref(), Some(gone.forever_root_path.as_str()));
    }

    #[test]
    fn a_forever_client_that_has_saved_nothing_yet_still_gets_its_card() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("_forever_")).unwrap();
        let config = forever_at(root.path());
        let snap = snap_of(&config);
        assert_eq!(snap.forever_missing, None);
        assert_eq!(snap.forever_unsaved.as_deref(), Some(config.forever_root_path.as_str()));
        assert_eq!(snap.games.len(), 1);
        assert_eq!((snap.games[0].folder.as_str(), snap.games[0].game), ("_forever_", crate::games::GameKind::Forever));
        assert_eq!(snap.games[0].state, crate::forever::InstallState::default());
    }

    // The right folder was just found and its first sync still runs: it must not be called wrong.
    #[test]
    fn a_folder_goldcap_has_saved_in_is_never_called_unsaved() {
        let root = tempfile::tempdir().unwrap();
        let saves = root.path().join("_forever_/WTF/Account/A/SavedVariables");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(saves.join("GoldCap.lua"), "GoldCapDB = {}").unwrap();
        let snap = snap_of(&forever_at(root.path()));
        assert_eq!((snap.forever_missing, snap.forever_unsaved), (None, None));
        assert_eq!(snap.games.len(), 1);
    }

    // Every config from before Forever reads as Forever on, over Retail's own folder (`migrate`).
    #[test]
    fn a_retail_player_without_forever_is_told_nothing() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("_retail_")).unwrap();
        let retail = root.path().join("_retail_").to_string_lossy().into_owned();
        let config = Config { retail_enabled: true, wow_retail_path: retail, ..forever_at(root.path()) };
        let snap = snap_of(&config);
        assert_eq!((snap.forever_missing, snap.games.len()), (None, 0));
        // A folder of Forever's own was the player's choice: its game gone is said beside Retail too.
        let card = root.path().join("card");
        let both = Config { forever_root_path: card.to_string_lossy().into_owned(), ..config };
        assert_eq!(snap_of(&both).forever_missing, Some(both.forever_root_path.clone()));
        let off = Config { forever_enabled: false, ..forever_at(root.path()) };
        assert_eq!(snap_of(&off).forever_missing, None);
    }
}
