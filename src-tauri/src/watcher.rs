//! Triggers a sync the moment WoW writes SavedVariables to disk, so ledger
//! rows reach the site seconds after a logout or `/reload` instead of
//! waiting out the interval poll. The interval loop stays as the fallback —
//! if the filesystem watcher dies or the platform never delivers events,
//! behavior degrades to exactly what it was before this module existed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::{mpsc, watch};

use crate::config::Config;
use crate::logging::Logger;

/// Quiet period after the last matching event before firing one sync. WoW
/// rewrites SavedVariables non-atomically (and per account), so syncing on
/// the first event would read a half-written file. Harmless — the Lua parse
/// fails and the interval retries — but pointless.
pub const DEBOUNCE: Duration = Duration::from_secs(3);

/// How often the watcher looks for a WoW: Forever install it does not watch yet: a first login
/// there writes its first passport, and that save must not wait out the interval poll.
const RESCAN: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(60) };

/// True for any path shaped `…/SavedVariables/GoldCap.lua`, the file
/// `savedvars::saved_variables_paths` enumerates per account.
pub fn is_goldcap_savedvars(path: &Path) -> bool {
    path.file_name().is_some_and(|f| f == "GoldCap.lua")
        && path
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|d| d == "SavedVariables")
}

/// True for a `…/SavedVariables` folder itself, whose creation counts as a write. Linux's inotify
/// watches each folder on its own, and on an account's first logout WoW creates its
/// SavedVariables folder and writes GoldCap.lua into it at once, before the new folder can be
/// watched: the file's own event never comes, but the folder's does.
fn is_savedvars_dir(path: &Path) -> bool {
    path.file_name().is_some_and(|f| f == "SavedVariables")
}

/// Whether an event can mean the file was written. Linux's inotify also reports every open of
/// the file, and each sync reads GoldCap.lua: counting opens made every sync start the next one,
/// three seconds later, for as long as the Companion ran.
fn is_write(kind: &EventKind) -> bool {
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        _ => true,
    }
}

/// Debounce state: every event pushes the deadline out; the deadline firing
/// resets the state. Pure so it can be tested without a runtime.
#[derive(Default)]
pub struct Debouncer {
    deadline: Option<Instant>,
}

impl Debouncer {
    pub fn on_event(&mut self, now: Instant) {
        self.deadline = Some(now + DEBOUNCE);
    }

    pub fn fire_at(&self) -> Option<Instant> {
        self.deadline
    }

    /// Returns true when the deadline has passed and a sync should fire;
    /// clears the state either way only when it fires.
    pub fn on_deadline(&mut self, now: Instant) -> bool {
        match self.deadline {
            Some(d) if now >= d => {
                self.deadline = None;
                true
            }
            _ => false,
        }
    }
}

/// Every `WTF/Account` whose SavedVariables writes should trigger a sync: the configured retail
/// one (exactly as before), then each WoW: Forever install's (games.rs). Other game folders are
/// not watched: nothing is uploaded from them.
pub fn account_roots(config: &Config) -> Vec<PathBuf> {
    let retail = config.wow_retail_path.trim();
    let mut roots = Vec::new();
    if !retail.is_empty() {
        roots.push(PathBuf::from(retail).join("WTF").join("Account"));
    }
    if let Some(root) = crate::games::forever_root(config) {
        let retail_dir = (!retail.is_empty()).then(|| PathBuf::from(retail));
        for g in crate::games::discover(&root, retail_dir.as_deref()) {
            if g.kind == crate::games::GameKind::Forever {
                roots.push(g.dir.join("WTF").join("Account"));
            }
        }
    }
    roots
}

/// (path, modified, length) of each GoldCap.lua in the game folders under the Forever root,
/// outside the configured `_retail_`. Cheap enough for every RESCAN: only a change here runs
/// `account_roots` again, which opens the files.
fn forever_stamps(config: &Config) -> Vec<(PathBuf, Option<std::time::SystemTime>, u64)> {
    let Some(root) = crate::games::forever_root(config) else { return Vec::new() };
    let retail = PathBuf::from(config.wow_retail_path.trim());
    let mut stamps: Vec<_> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| crate::games::is_game_folder(&e.file_name().to_string_lossy()) && e.path() != retail)
        .flat_map(|e| crate::savedvars::saved_variables_paths(&e.path()))
        .map(|f| {
            let meta = std::fs::metadata(&f).ok();
            let modified = meta.as_ref().and_then(|m| m.modified().ok());
            (f, modified, meta.map_or(0, |m| m.len()))
        })
        .collect();
    stamps.sort();
    stamps
}

/// The pair of paths that decide which account folders are watched — Retail's and Forever's own
/// root, independently, since either can change without the other (the two-drives case). Used
/// only to detect "did anything `account_roots` cares about change", not persisted.
fn watch_key(config: &Config) -> (String, String) {
    (
        config.wow_retail_path.trim().to_string(),
        config.forever_root_path.trim().to_string(),
    )
}

/// Watches `<wow_retail_path>/WTF/Account` and every WoW: Forever install's own account folder,
/// and fires `trigger_tx` (the same channel as the tray's "Sync now") after a debounced
/// SavedVariables write. Rebuilds the watcher whenever the config's Retail path OR Forever root
/// changes, and when a Forever install it does not watch yet shows up (that one also syncs at
/// once). Lives for the whole app run.
pub async fn run_loop(
    mut config_rx: watch::Receiver<Config>,
    trigger_tx: mpsc::Sender<()>,
    logger: Arc<Logger>,
) {
    loop {
        let key = watch_key(&config_rx.borrow());
        let roots = account_roots(&config_rx.borrow());
        let mut stamps = forever_stamps(&config_rx.borrow());
        let mut rescan = tokio::time::interval_at(tokio::time::Instant::now() + RESCAN, RESCAN);
        let mut events_open = true;
        let (event_tx, mut event_rx) = mpsc::unbounded_channel::<PathBuf>();

        // Held for their Drop: dropping the watchers (on config change) stops
        // the notify threads watching the old paths.
        let _watchers: Vec<RecommendedWatcher> = roots
            .iter()
            .filter_map(|root| build_watcher(root.clone(), event_tx.clone(), &logger))
            .collect();
        // Each watcher above holds its own clone; this original must go too, or
        // `event_rx.recv()` never sees the channel close when every watch failed (or there was
        // nothing to watch at all), and the retry-on-next-config-save path below never fires.
        drop(event_tx);

        let mut debounce = Debouncer::default();
        loop {
            // A pending deadline bounds the select; otherwise wait forever.
            let sleep_until = debounce
                .fire_at()
                .unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
            tokio::select! {
                // Both senders drop together at shutdown, so config_rx.changed()
                // and event_rx.recv() can both be ready at once; unbiased select
                // would coin-flip between exiting and a useless rebuild pass.
                // Biased order (config change, then events, then the timer)
                // makes shutdown deterministic.
                biased;
                changed = config_rx.changed() => {
                    if changed.is_err() {
                        return; // config sender dropped — app shutting down
                    }
                    let new_key = watch_key(&config_rx.borrow());
                    if new_key == key && events_open {
                        // A settings save that didn't touch either game's WoW path must
                        // not tear down the watcher or discard a pending debounce.
                        continue;
                    }
                    break; // rebuild the watcher against the (new) paths
                }
                received = event_rx.recv(), if events_open => {
                    match received {
                        Some(_) => debounce.on_event(Instant::now()),
                        // notify thread died (or nothing is watched); interval remains as
                        // fallback. The next config save, or a new Forever install, rebuilds.
                        None => events_open = false,
                    }
                }
                _ = tokio::time::sleep_until(sleep_until.into()) => {
                    if debounce.on_deadline(Instant::now()) {
                        logger.info("savedvars changed, syncing");
                        let _ = trigger_tx.try_send(());
                    }
                }
                _ = rescan.tick() => {
                    let config = config_rx.borrow().clone();
                    let now = forever_stamps(&config);
                    if now != stamps {
                        stamps = now;
                        if account_roots(&config).iter().any(|r| !roots.contains(r)) {
                            logger.info("new WoW: Forever install, syncing");
                            let _ = trigger_tx.try_send(());
                            break; // rebuild, watching it too
                        }
                    }
                }
            }
        }
    }
}

/// One recursive watcher on the account root. Filtering happens here, on
/// notify's own thread, so the async side only ever sees relevant events.
fn build_watcher(
    account_root: PathBuf,
    event_tx: mpsc::UnboundedSender<PathBuf>,
    logger: &Logger,
) -> Option<RecommendedWatcher> {
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
            if !is_write(&event.kind) {
                return;
            }
            let created = event.kind.is_create();
            for p in event
                .paths
                .iter()
                .filter(|p| is_goldcap_savedvars(p) || (created && is_savedvars_dir(p)))
            {
                let _ = event_tx.send(p.clone());
            }
        }
    });
    let mut watcher = match watcher {
        Ok(w) => w,
        Err(e) => {
            logger.error(&format!("savedvars watcher failed to start: {e}"));
            return None;
        }
    };
    if let Err(e) = watcher.watch(&account_root, RecursiveMode::Recursive) {
        // Normal on a fresh install with no WoW path yet, or a moved dir;
        // the interval fallback covers it and a config change retries.
        logger.error(&format!(
            "savedvars watcher cannot watch {}: {e}",
            account_root.display()
        ));
        return None;
    }
    logger.info(&format!(
        "watching {} for savedvars writes",
        account_root.display()
    ));
    Some(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn matches_the_savedvars_file() {
        let p = PathBuf::from("/wow/WTF/Account/ACC1/SavedVariables/GoldCap.lua");
        assert!(is_goldcap_savedvars(&p));
    }

    #[test]
    fn rejects_other_addons_and_other_dirs() {
        assert!(!is_goldcap_savedvars(Path::new(
            "/wow/WTF/Account/ACC1/SavedVariables/TSM.lua"
        )));
        assert!(!is_goldcap_savedvars(Path::new(
            "/wow/WTF/Account/ACC1/GoldCap.lua"
        )));
        assert!(!is_goldcap_savedvars(Path::new(
            "/wow/WTF/Account/ACC1/SavedVariables/GoldCap.lua.bak"
        )));
    }

    #[test]
    fn debouncer_waits_out_a_burst_then_fires_once() {
        let mut d = Debouncer::default();
        let t0 = Instant::now();
        d.on_event(t0);
        // A second event 1 s in pushes the deadline out.
        d.on_event(t0 + Duration::from_secs(1));
        assert_eq!(d.fire_at(), Some(t0 + Duration::from_secs(1) + DEBOUNCE));
        // Deadline not reached yet — must not fire.
        assert!(!d.on_deadline(t0 + Duration::from_secs(2)));
        // Reached — fires exactly once, then goes quiet.
        assert!(d.on_deadline(t0 + Duration::from_secs(4) + DEBOUNCE));
        assert!(!d.on_deadline(t0 + Duration::from_secs(9)));
        assert_eq!(d.fire_at(), None);
    }

    #[tokio::test]
    async fn watcher_reports_a_goldcap_write() {
        let dir = std::env::temp_dir().join(format!(
            "goldcap-watcher-test-{}",
            std::process::id()
        ));
        let sv = dir.join("Account").join("ACC1").join("SavedVariables");
        std::fs::create_dir_all(&sv).unwrap();

        let logger_dir = dir.join("log");
        std::fs::create_dir_all(&logger_dir).unwrap();
        let logger = crate::logging::Logger::new(&logger_dir).unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let w = build_watcher(dir.join("Account"), tx, &logger)
            .expect("watcher should start on an existing dir");

        // TSM.lua first: notify delivers events in order, so if the filter
        // let non-GoldCap writes through, TSM.lua's event would be the one
        // this recv sees (it would be ordered ahead of GoldCap.lua's).
        std::fs::write(sv.join("TSM.lua"), "TSM_DB = {}").unwrap();
        std::fs::write(sv.join("GoldCap.lua"), "GOLDCAP_DB = {}").unwrap();

        let got = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await;

        // Release the watch handle and clean up before asserting, so cleanup
        // still runs on assertion failure and the dir handle is free
        // (Windows holds it open while notify is watching).
        drop(w);
        std::fs::remove_dir_all(&dir).ok();

        assert!(got.is_ok(), "no event within 10s for a GoldCap.lua write");
        let mut paths: Vec<PathBuf> = vec![got.unwrap().expect("channel closed unexpectedly")];
        // Extra GoldCap.lua events (e.g. a create+modify pair) are legitimate
        // and tolerated; a TSM.lua path is not — that would mean the filter
        // let it through.
        while let Ok(p) = rx.try_recv() {
            paths.push(p);
        }
        for p in &paths {
            assert!(
                p.file_name().is_some_and(|f| f == "GoldCap.lua"),
                "filter let a non-GoldCap path through: {}",
                p.display()
            );
        }
    }

    #[test]
    fn opening_or_reading_the_file_is_not_a_write() {
        use notify::event::{CreateKind, DataChange, ModifyKind};
        assert!(!is_write(&EventKind::Access(AccessKind::Open(AccessMode::Any))));
        assert!(!is_write(&EventKind::Access(AccessKind::Read)));
        assert!(!is_write(&EventKind::Access(AccessKind::Close(AccessMode::Read))));
        assert!(is_write(&EventKind::Access(AccessKind::Close(AccessMode::Write))));
        assert!(is_write(&EventKind::Create(CreateKind::File)));
        assert!(is_write(&EventKind::Modify(ModifyKind::Data(DataChange::Any))));
        assert!(is_write(&EventKind::Any));
    }

    #[tokio::test]
    async fn reading_goldcap_lua_does_not_trigger_a_sync() {
        let dir = std::env::temp_dir().join(format!(
            "goldcap-watcher-read-{}",
            std::process::id()
        ));
        let sv = dir.join("Account").join("ACC1").join("SavedVariables");
        std::fs::create_dir_all(&sv).unwrap();
        let file = sv.join("GoldCap.lua");
        std::fs::write(&file, "GOLDCAP_DB = {}").unwrap();

        let logger_dir = dir.join("log");
        std::fs::create_dir_all(&logger_dir).unwrap();
        let logger = crate::logging::Logger::new(&logger_dir).unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let w = build_watcher(dir.join("Account"), tx, &logger)
            .expect("watcher should start on an existing dir");

        // What every sync does: read the file, and only read it.
        let _ = std::fs::read_to_string(&file).unwrap();
        let got = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;

        drop(w);
        std::fs::remove_dir_all(&dir).ok();

        assert!(got.is_err(), "a read of GoldCap.lua was taken for a write: {got:?}");
    }

    #[tokio::test]
    async fn a_new_savedvariables_folder_counts_as_a_write() {
        let dir = std::env::temp_dir().join(format!(
            "goldcap-watcher-new-folder-{}",
            std::process::id()
        ));
        let account = dir.join("Account").join("ACC1");
        std::fs::create_dir_all(&account).unwrap();

        let logger_dir = dir.join("log");
        std::fs::create_dir_all(&logger_dir).unwrap();
        let logger = crate::logging::Logger::new(&logger_dir).unwrap();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let w = build_watcher(dir.join("Account"), tx, &logger)
            .expect("watcher should start on an existing dir");

        // A realm folder first: any new folder passing the filter would be ordered ahead of
        // SavedVariables, the same way TSM.lua is in the test above.
        std::fs::create_dir_all(account.join("Tarren Mill")).unwrap();
        std::fs::create_dir_all(account.join("SavedVariables")).unwrap();

        let got = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await;

        drop(w);
        std::fs::remove_dir_all(&dir).ok();

        let first = got
            .expect("no event within 10s for a new SavedVariables folder")
            .expect("channel closed unexpectedly");
        assert!(is_savedvars_dir(&first), "filter let another folder through: {}", first.display());
    }

    #[test]
    fn the_watcher_watches_retail_as_before_plus_each_forever_install() {
        let root = std::env::temp_dir().join(format!("goldcap-watch-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (folder, lua) in [
            ("_retail_", r#"GoldCapDB = {}"#),
            ("_classic_beta_", r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70009" } }"#),
            ("_ptr_", r#"GoldCapDB = { client = { interface = 120100, build = "12.1.0.1" } }"#),
        ] {
            let sv = root.join(folder).join("WTF").join("Account").join("A").join("SavedVariables");
            std::fs::create_dir_all(&sv).unwrap();
            std::fs::write(sv.join("GoldCap.lua"), lua).unwrap();
        }
        let config = Config {
            wow_retail_path: root.join("_retail_").to_string_lossy().into_owned(),
            forever_root_path: root.to_string_lossy().into_owned(),
            ..Config::default()
        };
        assert_eq!(
            account_roots(&config),
            vec![root.join("_retail_").join("WTF").join("Account"), root.join("_classic_beta_").join("WTF").join("Account")]
        );
        // Retail alone configured and nothing else on disk: exactly the one root it always watched.
        std::fs::remove_dir_all(root.join("_classic_beta_")).unwrap();
        assert_eq!(account_roots(&config), vec![root.join("_retail_").join("WTF").join("Account")]);
        std::fs::remove_dir_all(&root).ok();
    }

    // Launch day: `_forever_` gets its first passport while the Companion runs (a first login).
    // That first save syncs without waiting out the interval, and later saves are watched. A
    // retail passport outside `_retail_` is still neither watched nor synced.
    #[tokio::test]
    async fn a_new_forever_install_is_synced_and_watched_without_a_restart() {
        let root = std::env::temp_dir().join(format!("goldcap-watcher-new-forever-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("_forever_")).unwrap();
        let ptr = root.join("_ptr_").join("WTF").join("Account").join("A").join("SavedVariables");
        std::fs::create_dir_all(&ptr).unwrap();
        let logger_dir = root.join("log");
        std::fs::create_dir_all(&logger_dir).unwrap();
        let logger = Arc::new(Logger::new(&logger_dir).unwrap());
        let config = Config { forever_root_path: root.to_string_lossy().into_owned(), ..Config::default() };
        let (_config_tx, config_rx) = watch::channel(config);
        let (trigger_tx, mut trigger_rx) = mpsc::channel(4);
        let handle = tokio::spawn(run_loop(config_rx, trigger_tx, logger));
        tokio::time::sleep(Duration::from_millis(300)).await;

        std::fs::write(ptr.join("GoldCap.lua"), r#"GoldCapDB = { client = { interface = 120100, build = "12.1.0.1" } }"#).unwrap();
        let other = tokio::time::timeout(Duration::from_secs(1), trigger_rx.recv()).await;

        let sv = root.join("_forever_").join("WTF").join("Account").join("A").join("SavedVariables");
        std::fs::create_dir_all(&sv).unwrap();
        let forever = r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70755" } }"#;
        std::fs::write(sv.join("GoldCap.lua"), forever).unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), trigger_rx.recv()).await;

        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::write(sv.join("GoldCap.lua"), format!("{forever}\n")).unwrap();
        let second = tokio::time::timeout(Duration::from_secs(10), trigger_rx.recv()).await;

        handle.abort();
        std::fs::remove_dir_all(&root).ok();
        assert!(other.is_err(), "a retail passport outside _retail_ must not sync");
        assert!(matches!(first, Ok(Some(()))), "the new Forever install's first save did not sync");
        assert!(matches!(second, Ok(Some(()))), "the new Forever install is not watched");
    }

    // I2: before this fix, `event_tx` stayed alive in `run_loop` after the watchers were built
    // (each watcher only held a clone), so a watch that failed at startup (WTF\Account not
    // created yet, a fresh WoW install) never made `event_rx.recv()` return None — the
    // park-until-config-change retry below it never ran, and only a WoW *path* change (never a
    // plain settings save) rebuilt the watcher. 1.13.0 retried on any config save.
    #[tokio::test]
    async fn a_failed_watch_rebuilds_on_the_next_config_save() {
        let dir = std::env::temp_dir().join(format!("goldcap-watcher-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // WTF/Account does not exist yet under this path: the first watch attempt must fail.
        let retail = dir.join("_retail_");
        let config = Config {
            wow_retail_path: retail.to_string_lossy().into_owned(),
            ..Config::default()
        };

        let logger_dir = dir.join("log");
        std::fs::create_dir_all(&logger_dir).unwrap();
        let logger = Arc::new(Logger::new(&logger_dir).unwrap());

        let (config_tx, config_rx) = watch::channel(config);
        let (trigger_tx, mut trigger_rx) = mpsc::channel(4);

        let handle = tokio::spawn(run_loop(config_rx, trigger_tx, logger));

        // Give the failed watch attempt time to run and park.
        tokio::time::sleep(Duration::from_millis(300)).await;

        // Now the path exists, so a retry would succeed — but nothing retries it yet. The
        // account's folders are made here too, before the rebuild: on Linux a folder made and
        // written into in one go races inotify (see is_savedvars_dir), and this test is about
        // the rebuild, not that race.
        let account_root = retail.join("WTF").join("Account");
        let sv = account_root.join("A").join("SavedVariables");
        std::fs::create_dir_all(&sv).unwrap();

        // A settings save that does not touch the WoW path at all — exactly what pairing or an
        // interval change looks like. This alone must be enough to rebuild the watcher.
        config_tx.send_modify(|c| c.interval_minutes = 45);
        tokio::time::sleep(Duration::from_millis(300)).await;

        std::fs::write(sv.join("GoldCap.lua"), "GoldCapDB = {}").unwrap();

        let got = tokio::time::timeout(Duration::from_secs(10), trigger_rx.recv()).await;

        handle.abort();
        std::fs::remove_dir_all(&dir).ok();

        assert!(
            got.is_ok() && got.unwrap().is_some(),
            "no trigger within 10s: the watcher never rebuilt after the failed initial watch"
        );
    }
}

