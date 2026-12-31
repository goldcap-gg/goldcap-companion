//! Every WoW game folder under the install root (`_retail_`, `_forever_`, …) and which game
//! wrote the GoldCap files in it. At sync time a folder is Forever only by the passport the addon
//! stamps into `GoldCapDB.client` (docs/companion/AGENTS.md "Client passport"). Onboarding also
//! goes by name: the live Forever client installs into `_forever_` (seen 2026-11-04), the beta
//! into `_classic_beta_`.

use crate::config::Config;
use crate::forever::{is_forever_interface, read_passport};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameKind {
    Retail,
    Forever,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GameInstall {
    pub dir: PathBuf,
    pub folder: String,
    pub kind: GameKind,
    /// The Forever passport's interface, else the first passport's, else None. The configured
    /// retail folder is never opened, so it has none.
    pub interface: Option<i64>,
    pub saved_vars: Vec<PathBuf>,
}

/// `_name_`: Blizzard's own shape for a game folder under the WoW root. `pub(crate)` so
/// `config.rs`'s Battle.net-derived candidates (product.db paths, uninstall entries) can
/// recognize the same shape rather than re-deriving it.
pub(crate) fn is_game_folder(name: &str) -> bool {
    name.len() > 2 && name.starts_with('_') && name.ends_with('_')
}

pub fn has_game_folder(root: &Path) -> bool {
    std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.path().is_dir() && is_game_folder(&e.file_name().to_string_lossy()))
        })
        .unwrap_or(false)
}

/// A candidate that is a game folder itself (`…/_retail_`, `…/_forever_`: Blizzard's
/// `InstallPath` or an uninstall entry may point straight at one, and a player may pick one)
/// normalized to its parent — the shape every root-hunting function here wants, since a folder
/// is classified by what lives *under* it. A folder that holds game folders is a root whatever
/// its own name.
fn normalize_root_candidate(c: PathBuf) -> PathBuf {
    let is_game_dir = c.file_name().is_some_and(|n| is_game_folder(&n.to_string_lossy()));
    match c.parent() {
        Some(parent) if is_game_dir && !has_game_folder(&c) => parent.to_path_buf(),
        _ => c,
    }
}

/// The Forever root for a folder the player picked (`pick_forever_root`): the folder itself when
/// it holds a game folder, its parent when it is one (`…/_forever_`). None when neither is, and
/// when Retail or Classic Era is all it holds: saved as Forever's, that folder would never bring
/// a scan. A folder name no rule here knows is taken, it may be a client that has not run yet.
pub fn picked_forever_root(picked: &Path) -> Option<PathBuf> {
    let root = normalize_root_candidate(picked.to_path_buf());
    detect_games(&root)
        .iter()
        .any(|g| matches!(g.kind, DetectedKind::Forever | DetectedKind::Other))
        .then_some(root)
}

/// The names WoW: Forever installs under: the live client's and the beta's.
fn is_forever_folder(name: &str) -> bool {
    name.eq_ignore_ascii_case("_forever_") || name.eq_ignore_ascii_case("_classic_beta_")
}

/// The WoW: Forever game folders under `root` by name alone, played or not. Opens no file, so the
/// Status screen can ask on every poll.
pub fn forever_folders(root: &Path) -> Vec<String> {
    let mut folders: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| is_forever_folder(name))
        .collect();
    folders.sort();
    folders
}

/// Whether GoldCap has saved in any of `folders` under `root`, whatever the save says.
pub fn any_saved(root: &Path, folders: &[String]) -> bool {
    folders.iter().any(|f| !crate::savedvars::saved_variables_paths(&root.join(f)).is_empty())
}

/// WoW: Forever's own root: exactly `config.forever_root_path`, the way `sync_once` (sync.rs)
/// reads `config.wow_retail_path` directly for Retail — no live re-detection at sync time, and
/// deliberately never a fallback through `wow_retail_path` either: Retail and Forever are
/// searched, configured, and found independently, since a player can have one on each of two
/// different drives. Auto-detect (`detect_forever_root`) is offered only where the player asks
/// for it — the wizard's "Which WoW do you play?" step and Settings' "Detect" — never silently
/// behind this getter, or a tick on a machine that also happens to have some *other* Forever
/// install lying around (a second account, a leftover from testing) would start syncing it the
/// moment the configured root went briefly missing.
pub fn forever_root(config: &Config) -> Option<PathBuf> {
    let explicit = config.forever_root_path.trim();
    (!explicit.is_empty()).then(|| PathBuf::from(explicit))
}

/// Best-effort auto-detect of the WoW: Forever root, for the wizard's "Which WoW do you play?"
/// step and Settings' "Change…"/"Detect" for Forever — the same candidates `detect_wow_retail_path`
/// walks for Retail, but classified independently: a candidate qualifies the moment it holds a
/// `_forever_` or `_classic_beta_` folder or any folder carrying a Forever passport (see
/// `detect_games`), even when it holds no `_retail_` at all. With several, the copy that is played
/// (`best_forever_root`). Usable before any `Config` exists. Empty string when nothing is found.
pub fn detect_forever_root() -> String {
    best_forever_root(crate::config::wow_base_candidates())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `detect_forever_root` without the machine's own candidate list: of the roots that hold the
/// game, the one GoldCap saved in last, else the first. A second copy is common on Linux, where
/// adding Battle.net to Steam again makes a new prefix, and a copy nobody plays never brings a
/// scan.
fn best_forever_root(candidates: Vec<PathBuf>) -> Option<PathBuf> {
    // A game folder and its parent are often both listed: each root is read once.
    let roots = candidates.into_iter().map(normalize_root_candidate).collect();
    crate::config::dedupe_candidates(roots, cfg!(windows))
        .into_iter()
        .filter_map(|root| {
            // When GoldCap last saved in a WoW: Forever there. Retail's own files stay closed.
            let saved = discover(&root, Some(&root.join("_retail_")))
                .into_iter()
                .filter(|g| g.kind == GameKind::Forever)
                .flat_map(|g| g.saved_vars)
                .filter_map(|f| std::fs::metadata(f).ok()?.modified().ok())
                .max();
            (saved.is_some() || !forever_folders(&root).is_empty()).then_some((saved, root))
        })
        .rev() // `max_by_key` keeps the last of equals
        .max_by_key(|(saved, _)| *saved)
        .map(|(_, root)| root)
}

/// What the wizard's "Which WoW do you play?" step (and Settings' auto-detect) offer up front,
/// before the player has picked or confirmed anything: Retail's exact `_retail_` folder and
/// Forever's own root, found independently — plus whether a Classic Era install was seen under
/// either one, so the step can show it disabled rather than silently omitting it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameDetection {
    pub retail_path: String,
    pub forever_root_path: String,
    /// `forever_root_path` is the folder already set, however either is spelled (a link, another
    /// case).
    pub forever_unchanged: bool,
    pub classic_era_found: bool,
}

/// `current_forever`: the WoW: Forever folder set now, empty when none is.
pub fn detect_installs(current_forever: &str) -> GameDetection {
    let retail_path = crate::config::detect_wow_retail_path();
    let forever_root_path = detect_forever_root();

    let mut roots: Vec<PathBuf> = Vec::new();
    if !retail_path.is_empty() {
        if let Some(parent) = Path::new(&retail_path).parent() {
            roots.push(parent.to_path_buf());
        }
    }
    if !forever_root_path.is_empty() {
        let root = PathBuf::from(&forever_root_path);
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    let classic_era_found = roots
        .iter()
        .any(|r| detect_games(r).iter().any(|g| g.kind == DetectedKind::ClassicEra));

    let forever_unchanged = same_dir(Path::new(&forever_root_path), Path::new(current_forever.trim()));
    GameDetection { retail_path, forever_root_path, forever_unchanged, classic_era_found }
}

/// What the wizard's "Which WoW do you play?" step offers for one game folder under the WoW
/// root: the folders `discover` would report at runtime, plus a `_forever_` (the live client) or
/// `_classic_beta_` (the beta) folder even before the addon inside it has ever written a Forever
/// passport (a fresh Forever install with no characters yet has nothing else to go on), and
/// `_classic_era_` named specifically so the step can show it disabled as "not supported" rather
/// than silently omitting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DetectedKind {
    Retail,
    Forever,
    ClassicEra,
    Other,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedGame {
    pub folder: String,
    pub kind: DetectedKind,
    /// The player-facing GoldCap addon (as opposed to GoldCap_AppData, which the companion
    /// writes itself) is installed under this folder's `Interface/AddOns`.
    pub addon_installed: bool,
}

/// Every game folder directly under `root`, classified for onboarding rather than for the sync
/// tick: unlike `discover`, a folder counts even when it has never been played (no
/// SavedVariables yet) — a fresh install is exactly the case the wizard needs to offer.
pub fn detect_games(root: &Path) -> Vec<DetectedGame> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    // The passport-based classification `discover` already does — folder name never decides,
    // only the passport — reused here for any Forever install that already has one, whatever
    // it's named.
    let passport_forever: std::collections::HashSet<String> = discover(root, None)
        .into_iter()
        .filter(|g| g.kind == GameKind::Forever)
        .map(|g| g.folder)
        .collect();

    let mut games: Vec<DetectedGame> = entries
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let folder = entry.file_name().to_string_lossy().into_owned();
            if !dir.is_dir() || !is_game_folder(&folder) {
                return None;
            }
            let addon_installed = dir
                .join("Interface")
                .join("AddOns")
                .join(crate::health::ADDON_DIR_NAME)
                .is_dir();
            let kind = if folder.eq_ignore_ascii_case("_retail_") {
                DetectedKind::Retail
            } else if folder.eq_ignore_ascii_case("_classic_era_") {
                DetectedKind::ClassicEra
            } else if passport_forever.contains(&folder)
                || is_forever_folder(&folder)
            {
                DetectedKind::Forever
            } else {
                DetectedKind::Other
            };
            Some(DetectedGame { folder, kind, addon_installed })
        })
        .collect();
    games.sort_by(|a, b| a.folder.cmp(&b.folder));
    games
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Every game folder under `root` that holds GoldCap SavedVariables, sorted by name.
/// `retail_dir` — the configured `_retail_` — is retail by configuration and none of its files is
/// opened here: retail behaves exactly as it did before this module existed (Decision E3). Any
/// other folder is Forever only when one of its files carries a Forever passport; a retail
/// passport there, or none at all, is Other and is uploaded nowhere.
pub fn discover(root: &Path, retail_dir: Option<&Path>) -> Vec<GameInstall> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut games: Vec<GameInstall> = entries
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let folder = entry.file_name().to_string_lossy().into_owned();
            if !dir.is_dir() || !is_game_folder(&folder) {
                return None;
            }
            let saved_vars = crate::savedvars::saved_variables_paths(&dir);
            if saved_vars.is_empty() {
                return None;
            }
            if retail_dir.is_some_and(|r| same_dir(r, &dir)) {
                return Some(GameInstall { dir, folder, kind: GameKind::Retail, interface: None, saved_vars });
            }
            let interfaces: Vec<i64> = saved_vars
                .iter()
                .filter_map(|p| std::fs::read_to_string(p).ok())
                .filter_map(|src| read_passport(&src).map(|p| p.interface))
                .collect();
            // The max, not the first found: `read_dir` order is arbitrary, and taking whichever
            // account happened to come first could report an older interface than the install
            // actually has (fix round 1 M3).
            let forever = interfaces.iter().copied().filter(|i| is_forever_interface(*i)).max();
            let kind = if forever.is_some() { GameKind::Forever } else { GameKind::Other };
            Some(GameInstall { dir, folder, kind, interface: forever.or(interfaces.first().copied()), saved_vars })
        })
        .collect();
    games.sort_by(|a, b| a.folder.cmp(&b.folder));
    games
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn root(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("goldcap-games-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn saved(root: &Path, folder: &str, account: &str, lua: &str) {
        let dir = root.join(folder).join("WTF").join("Account").join(account).join("SavedVariables");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("GoldCap.lua"), lua).unwrap();
    }

    const FOREVER: &str = r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70009", regionId = 90 } }"#;
    const RETAIL: &str = r#"GoldCapDB = { client = { interface = 120100, build = "12.1.0.69933", regionId = 3 } }"#;
    const UNSTAMPED: &str = r#"GoldCapDB = { ledger = {} }"#;

    #[test]
    fn a_retail_only_machine_lists_retail_alone_and_never_opens_its_files() {
        let r = root("retail-only");
        // A file the new code must never open: it is not even valid Lua.
        saved(&r, "_retail_", "A", "this is not lua {{{");
        let games = discover(&r, Some(&r.join("_retail_")));
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].kind, GameKind::Retail);
        assert_eq!(games[0].folder, "_retail_");
        assert_eq!(games[0].interface, None);
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn retail_and_forever_side_by_side() {
        let r = root("both");
        saved(&r, "_retail_", "A", RETAIL);
        saved(&r, "_classic_beta_", "A", FOREVER);
        let games = discover(&r, Some(&r.join("_retail_")));
        let kinds: Vec<(&str, GameKind, Option<i64>)> = games.iter().map(|g| (g.folder.as_str(), g.kind, g.interface)).collect();
        assert_eq!(kinds, vec![("_classic_beta_", GameKind::Forever, Some(16001)), ("_retail_", GameKind::Retail, None)]);
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn the_folder_name_never_decides_only_the_passport() {
        let r = root("names");
        saved(&r, "_forever_", "A", FOREVER); // the live client's folder: still the passport that decides
        saved(&r, "_ptr_", "A", RETAIL); // a retail passport outside the configured _retail_
        saved(&r, "_classic_era_", "A", UNSTAMPED); // no passport at all
        let games = discover(&r, None);
        let kinds: Vec<(&str, GameKind)> = games.iter().map(|g| (g.folder.as_str(), g.kind)).collect();
        assert_eq!(kinds, vec![("_classic_era_", GameKind::Other), ("_forever_", GameKind::Forever), ("_ptr_", GameKind::Other)]);
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn one_forever_account_is_enough_and_folders_without_goldcap_are_skipped() {
        let r = root("accounts");
        saved(&r, "_classic_beta_", "A", UNSTAMPED);
        saved(&r, "_classic_beta_", "B", FOREVER);
        fs::create_dir_all(r.join("_anniversary_").join("WTF")).unwrap(); // no GoldCap.lua anywhere
        fs::create_dir_all(r.join("Data")).unwrap(); // not a game folder
        let games = discover(&r, None);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].kind, GameKind::Forever);
        assert_eq!(games[0].saved_vars.len(), 2);
        fs::remove_dir_all(&r).ok();
    }

    // Forever's root must never be guessed from Retail's path, and must never fall back to
    // live-scanning the machine mid-sync (which would pick up an unrelated Forever install lying
    // around on the test/CI machine) — an unset forever_root_path is simply no root at all.
    #[test]
    fn forever_root_never_falls_back_through_the_retail_path_or_auto_detect() {
        let r = root("no-forever-fallback");
        fs::create_dir_all(r.join("_retail_")).unwrap();
        let config = Config { wow_retail_path: r.join("_retail_").to_string_lossy().into_owned(), ..Config::default() };
        assert_eq!(forever_root(&config), None);
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn is_game_folder_is_blizzards_underscore_shape() {
        for ok in ["_retail_", "_classic_beta_", "_ptr_", "_x_"] {
            assert!(is_game_folder(ok), "{ok}");
        }
        for no in ["_", "__", "retail", "_retail", "Data", "Interface"] {
            assert!(!is_game_folder(no), "{no}");
        }
    }

    // fix round 1 M3: read_dir order across two accounts is arbitrary, so whichever file parses
    // last must not decide the TOC's interface — the higher one, a later Forever patch, must win
    // regardless of order.
    #[test]
    fn the_forever_interface_is_the_max_seen_across_accounts() {
        let r = root("interfaces");
        saved(&r, "_classic_beta_", "A", r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70009" } }"#);
        saved(&r, "_classic_beta_", "B", r#"GoldCapDB = { client = { interface = 16002, build = "1.61.0.70100" } }"#);
        let games = discover(&r, None);
        assert_eq!(games[0].interface, Some(16002));
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn forever_root_prefers_the_explicit_root_path_over_auto_detect() {
        let r = root("explicit-forever-root");
        // A retail path pointed somewhere else entirely (a different drive, in the real case)
        // must have no bearing on which folder forever_root reports.
        let config = Config {
            forever_root_path: r.to_string_lossy().into_owned(),
            wow_retail_path: r.join("elsewhere").join("_retail_").to_string_lossy().into_owned(),
            ..Config::default()
        };
        assert_eq!(forever_root(&config), Some(r.clone()));
        fs::remove_dir_all(&r).ok();
    }

    // The two-drives case in miniature: Retail's own root (holding `_retail_`) and Forever's own
    // root (holding `_classic_beta_`) are two entirely separate temp trees, standing in for two
    // separate drive letters. Forever's root must be found from ITS tree alone.
    #[test]
    fn forever_root_is_found_independently_of_where_retail_lives() {
        let retail_drive = root("two-drives-retail");
        let forever_drive = root("two-drives-forever");
        fs::create_dir_all(retail_drive.join("_retail_")).unwrap();
        saved(&forever_drive, "_classic_beta_", "A", FOREVER);

        let config = Config {
            wow_retail_path: retail_drive.join("_retail_").to_string_lossy().into_owned(),
            forever_root_path: forever_drive.to_string_lossy().into_owned(),
            ..Config::default()
        };
        assert_eq!(forever_root(&config), Some(forever_drive.clone()));

        // And the games actually discovered under that root are Forever's alone — the retail
        // drive is never consulted.
        let games = discover(&forever_drive, None);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].kind, GameKind::Forever);

        fs::remove_dir_all(&retail_drive).ok();
        fs::remove_dir_all(&forever_drive).ok();
    }

    #[test]
    fn detect_games_offers_retail_only() {
        let r = root("detect-retail-only");
        saved(&r, "_retail_", "A", RETAIL);
        let games = detect_games(&r);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].folder, "_retail_");
        assert_eq!(games[0].kind, DetectedKind::Retail);
        fs::remove_dir_all(&r).ok();
    }

    // A fresh Forever install has no passport yet — nobody has logged in and had the addon write
    // one — but `_classic_beta_` must still be offered, or a first-time Forever player could
    // never turn it on.
    #[test]
    fn detect_games_offers_a_fresh_classic_beta_before_any_passport_exists() {
        let r = root("detect-beta-fresh");
        fs::create_dir_all(r.join("_classic_beta_")).unwrap(); // no WTF, no SavedVariables at all
        let games = detect_games(&r);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].folder, "_classic_beta_");
        assert_eq!(games[0].kind, DetectedKind::Forever);
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn detect_games_finds_a_forever_passport_under_any_folder_name() {
        let r = root("detect-passport-anywhere");
        saved(&r, "_forever_ptr_", "A", FOREVER); // a name no rule here knows
        let games = detect_games(&r);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].folder, "_forever_ptr_");
        assert_eq!(games[0].kind, DetectedKind::Forever);
        fs::remove_dir_all(&r).ok();
    }

    // Launch day: the live client's `_forever_` exists, nobody has logged in yet, so no addon has
    // written a passport. It must be offered all the same, beside an untouched `_retail_`.
    #[test]
    fn detect_games_offers_a_fresh_forever_folder_beside_retail() {
        let r = root("detect-forever-fresh");
        saved(&r, "_retail_", "A", RETAIL);
        fs::create_dir_all(r.join("_Forever_")).unwrap(); // no WTF, no SavedVariables; any case
        let games = detect_games(&r);
        let kinds: Vec<(&str, DetectedKind)> = games.iter().map(|g| (g.folder.as_str(), g.kind)).collect();
        assert_eq!(kinds, vec![("_Forever_", DetectedKind::Forever), ("_retail_", DetectedKind::Retail)]);
        fs::remove_dir_all(&r).ok();
    }

    // The name rule is for onboarding only: at sync time an unstamped file in `_forever_` is still
    // unknown and is uploaded nowhere.
    #[test]
    fn discover_still_needs_the_passport_in_the_forever_folder() {
        let r = root("discover-forever-unstamped");
        saved(&r, "_forever_", "A", UNSTAMPED);
        let games = discover(&r, None);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].kind, GameKind::Other);
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn the_forever_root_is_found_from_a_fresh_forever_folder_beside_retail() {
        let r = root("first-root-fresh-forever");
        fs::create_dir_all(r.join("_retail_")).unwrap();
        fs::create_dir_all(r.join("_forever_")).unwrap();
        let missing = r.join("not-here");
        assert_eq!(best_forever_root(vec![missing, r.clone()]), Some(r.clone()));
        // A candidate that names a game folder itself stands for its parent.
        assert_eq!(best_forever_root(vec![r.join("_retail_")]), Some(r.clone()));
        assert_eq!(best_forever_root(vec![r.join("_forever_")]), Some(r.clone()));
        fs::remove_dir_all(&r).ok();
    }

    // Two prefixes on a Steam Deck: the first one listed holds a copy that was never played.
    #[test]
    fn the_forever_root_is_the_copy_that_is_played_not_the_first_one_found() {
        let r = root("first-root-played");
        let (unplayed, old, played) = (r.join("a"), r.join("b"), r.join("c"));
        fs::create_dir_all(unplayed.join("_forever_")).unwrap();
        saved(&old, "_forever_", "A", FOREVER);
        saved(&played, "_forever_", "A", FOREVER);
        let save = old.join("_forever_/WTF/Account/A/SavedVariables/GoldCap.lua");
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        fs::File::options().write(true).open(save).unwrap().set_modified(long_ago).unwrap();
        let all = vec![unplayed.clone(), old.clone(), played.clone()];
        assert_eq!(best_forever_root(all), Some(played));
        assert_eq!(best_forever_root(vec![unplayed.clone(), old.clone()]), Some(old));
        // None played: the first one found, as ever.
        let other = r.join("d");
        fs::create_dir_all(other.join("_forever_")).unwrap();
        assert_eq!(best_forever_root(vec![unplayed.clone(), other]), Some(unplayed));
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn a_picked_forever_folder_stands_for_its_parent() {
        let r = root("picked-forever-root");
        fs::create_dir_all(r.join("_retail_")).unwrap();
        fs::create_dir_all(r.join("_forever_")).unwrap();
        fs::create_dir_all(r.join("Data")).unwrap();
        assert_eq!(picked_forever_root(&r), Some(r.clone()));
        assert_eq!(picked_forever_root(&r.join("_forever_")), Some(r.clone()));
        assert_eq!(picked_forever_root(&r.join("Data")), None);
        // A root that holds game folders is a root, whatever its own name.
        let named = r.join("_games_");
        fs::create_dir_all(named.join("_forever_")).unwrap();
        assert_eq!(picked_forever_root(&named), Some(named.clone()));
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn a_picked_folder_with_retail_alone_is_no_forever_root() {
        let r = root("picked-retail-only");
        fs::create_dir_all(r.join("_retail_")).unwrap();
        fs::create_dir_all(r.join("_classic_era_")).unwrap();
        assert_eq!(picked_forever_root(&r), None);
        assert_eq!(picked_forever_root(&r.join("_retail_")), None);
        // A game folder no rule here knows may be a Forever client that has not run yet.
        fs::create_dir_all(r.join("_new_")).unwrap();
        assert_eq!(picked_forever_root(&r), Some(r.clone()));
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn a_retail_only_root_is_no_forever_root() {
        let r = root("first-root-retail-only");
        saved(&r, "_retail_", "A", RETAIL);
        fs::create_dir_all(r.join("_ptr_")).unwrap();
        assert_eq!(best_forever_root(vec![r.clone(), r.join("_retail_")]), None);
        let kinds: Vec<DetectedKind> = detect_games(&r).iter().map(|g| g.kind).collect();
        assert_eq!(kinds, vec![DetectedKind::Other, DetectedKind::Retail]);
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn detect_games_names_classic_era_as_not_supported_rather_than_omitting_it() {
        let r = root("detect-classic-era");
        fs::create_dir_all(r.join("_classic_era_")).unwrap();
        let games = detect_games(&r);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].kind, DetectedKind::ClassicEra);
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn detect_games_reports_all_three_side_by_side_and_whether_the_addon_is_installed() {
        let r = root("detect-all-three");
        saved(&r, "_retail_", "A", RETAIL);
        fs::create_dir_all(r.join("_retail_").join("Interface").join("AddOns").join("GoldCap")).unwrap();
        fs::create_dir_all(r.join("_classic_beta_")).unwrap();
        fs::create_dir_all(r.join("_classic_era_")).unwrap();
        let games = detect_games(&r);
        let summary: Vec<(&str, DetectedKind, bool)> =
            games.iter().map(|g| (g.folder.as_str(), g.kind, g.addon_installed)).collect();
        assert_eq!(
            summary,
            vec![
                ("_classic_beta_", DetectedKind::Forever, false),
                ("_classic_era_", DetectedKind::ClassicEra, false),
                ("_retail_", DetectedKind::Retail, true),
            ]
        );
        fs::remove_dir_all(&r).ok();
    }

    #[test]
    fn detect_games_on_a_missing_root_is_empty() {
        assert!(detect_games(Path::new("/definitely/not/here/goldcap")).is_empty());
    }
}
