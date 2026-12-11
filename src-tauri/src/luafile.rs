//! Writes the `GoldCap_AppData` addon folder the sync loop hands to the
//! game: a static `.toc` plus a regenerated `AppData.lua` carrying the
//! latest GCS1 import string and, when the companion holds a fresh one, the
//! whole-market region payload (GCM1, `region.rs`) as `regionString`, and the cost of items
//! mailed between the install's WoW accounts as `transfers`, and the account's open purchase lots
//! on goldcap.gg as `openLots`. See
//! `docs/superpowers/plans/2026-07-12-goldcap-companion-v1.md`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::open_lots::OpenLot;
use crate::savedvars::TransferLot;

pub const ADDON_DIR_NAME: &str = "GoldCap_AppData";
pub const TOC_FILE_NAME: &str = "GoldCap_AppData.toc";
pub const LUA_FILE_NAME: &str = "AppData.lua";

/// Second data file in the same mini-addon: the ledger summary the in-game
/// Sold tab renders. Separate from `AppData.lua` on purpose — the price path
/// is never touched by summary writes, and a failed summary fetch leaves the
/// previous snapshot on disk (nothing rewrites this file on failure).
pub const LEDGER_FILE_NAME: &str = "LedgerSummary.lua";

/// Third data file in the same mini-addon: the "Buy runs" list. Same
/// separation as `LEDGER_FILE_NAME` — its own file, its own write path.
pub const RUNS_FILE_NAME: &str = "Runs.lua";

/// Static contents of `GoldCap_AppData.toc`. Never changes at runtime; the
/// companion only (re)writes it if it's missing or a game patch changed the
/// expected Interface version out from under an older build of this file.
/// It lists every retail interface the main GoldCap addon lists, so a patch
/// that bumps the interface needs a new entry here as well.
pub const TOC_CONTENTS: &str = "\
## Interface: 120007, 120100, 120105, 120107
## Title: GoldCap AppData
## Notes: Auto-synced market data for GoldCap. File is rewritten by the GoldCap companion app.
## LoadOnDemand: 0
AppData.lua
LedgerSummary.lua
Runs.lua
";

/// `{wowRetailPath}/Interface/AddOns/GoldCap_AppData`.
pub fn addon_dir(wow_retail_path: &Path) -> PathBuf {
    wow_retail_path
        .join("Interface")
        .join("AddOns")
        .join(ADDON_DIR_NAME)
}

/// A successful sync is any HTTP 200 body that starts with the GCS1 magic
/// prefix the addon's `ImportString.Parse` expects. Anything else — an
/// empty body, an HTML error page, or the API's own `realm_not_found` /
/// `no_data` plain-text error bodies — must never be written to disk.
pub fn is_valid_gcs1_body(body: &str) -> bool {
    body.starts_with("GCS1;")
}

/// Escapes a string for safe embedding inside a Lua single-quoted string
/// literal. The GCS1 alphabet is `[%w;:=,.-]`, so in practice nothing here
/// ever needs escaping — this exists as defense in depth against a
/// malformed or unexpected upstream payload ever breaking the Lua file.
pub fn escape_lua_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => {} // never valid inside a Lua short string; drop defensively
            _ => out.push(ch),
        }
    }
    out
}

/// Renders `AppData.lua`'s contents:
/// `GoldCap_AppData = { importString = '...', writtenAt = 1752345678 }`, plus
/// `regionString = '...'` between the two when the companion holds a region payload
/// (`region.rs`), then `transfers` (`render_transfers`) when there is a lot to carry, then
/// `openLots` (`render_open_lots`) when there is one. Without any of them the file is
/// byte-identical to a build that never had them.
pub fn render_app_data_lua(
    import_string: &str,
    region_string: Option<&str>,
    transfers: &[TransferLot],
    open_lots: &[OpenLot],
    written_at: i64,
) -> String {
    let mut fields = vec![format!("importString = '{}'", escape_lua_string(import_string))];
    if let Some(region) = region_string {
        fields.push(format!("regionString = '{}'", escape_lua_string(region)));
    }
    fields.extend(render_transfers(transfers, written_at));
    fields.extend(render_open_lots(open_lots));
    fields.push(format!("writtenAt = {written_at}"));
    format!("GoldCap_AppData = {{ {} }}\n", fields.join(", "))
}

/// A parked lot older than this by its mail time is not carried: the addon drops it then too.
pub const TRANSFER_MAX_AGE_SECS: i64 = 90 * 24 * 3600;

/// At most this many lots go into one `AppData.lua`, the newest; the oldest are dropped first.
/// A lot is about 250 bytes written, so this keeps the key near a quarter of a megabyte, and a
/// player mails far fewer lots than this in 90 days.
pub const MAX_TRANSFERS: usize = 1000;

/// `transfers = { { key = '...', from = '...', to = '...', region = '...', itemID = 1,
/// positionKey = '...', itemName = '...', qty = 1, total = 1, acquiredAt = 1, source = '...',
/// at = 1 } }`: lots mailed between WoW accounts of one game, for the receiving account's addon to
/// book (`savedvars::unclaimed_transfers`). Oldest first, none older than `TRANSFER_MAX_AGE_SECS`
/// by `written_at`, at most `MAX_TRANSFERS`. `itemName` only when known; every string escaped as
/// `foreverImpact`'s realm is. None (no key at all) when no lot is left.
fn render_transfers(lots: &[TransferLot], written_at: i64) -> Option<String> {
    let mut fresh: Vec<&TransferLot> = lots
        .iter()
        .filter(|l| written_at.saturating_sub(l.at) <= TRANSFER_MAX_AGE_SECS)
        .collect();
    if fresh.is_empty() {
        return None;
    }
    fresh.sort_by(|a, b| (a.at, &a.key).cmp(&(b.at, &b.key)));
    let over = fresh.len().saturating_sub(MAX_TRANSFERS);
    fresh.drain(..over);
    let entries: Vec<String> = fresh
        .iter()
        .map(|l| {
            let mut e = format!(
                "key = '{}', from = '{}', to = '{}', region = '{}', itemID = {}, positionKey = '{}'",
                escape_lua_string(&l.key),
                escape_lua_string(&l.from),
                escape_lua_string(&l.to),
                escape_lua_string(&l.region),
                l.item_id,
                escape_lua_string(&l.position_key)
            );
            if let Some(name) = &l.item_name {
                e.push_str(&format!(", itemName = '{}'", escape_lua_string(name)));
            }
            e.push_str(&format!(
                ", qty = {}, total = {}, acquiredAt = {}, source = '{}', at = {}",
                l.qty,
                l.total,
                l.acquired_at,
                escape_lua_string(&l.source),
                l.at
            ));
            format!("{{ {e} }}")
        })
        .collect();
    Some(format!("transfers = {{ {} }}", entries.join(", ")))
}

/// `openLots = { { k = { '...' }, c = '...', r = '...', i = 1, o = 1, t = 1, at = 1, s = '...' } }`:
/// the account's open purchase lots on goldcap.gg (`open_lots`), keys, character, region, itemId,
/// open units, their cost, bought-at time and source, in the order kept (oldest first). Every
/// string escaped as `transfers`' are. None (no key at all) without a lot.
fn render_open_lots(lots: &[OpenLot]) -> Option<String> {
    if lots.is_empty() {
        return None;
    }
    let entries: Vec<String> = lots
        .iter()
        .map(|l| {
            let keys: Vec<String> = l.keys.iter().map(|k| format!("'{}'", escape_lua_string(k))).collect();
            format!(
                "{{ k = {{ {} }}, c = '{}', r = '{}', i = {}, o = {}, t = {}, at = {}, s = '{}' }}",
                keys.join(", "),
                escape_lua_string(&l.character),
                escape_lua_string(&l.region),
                l.item_id,
                l.open,
                l.open_cost,
                l.bought_at,
                escape_lua_string(&l.source)
            )
        })
        .collect();
    Some(format!("openLots = {{ {} }}", entries.join(", ")))
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Writes `contents` to `path` atomically: a sibling `path.tmp` file is
/// written first, then renamed over `path`. Rename replaces the destination
/// in one filesystem operation on both NTFS and APFS/most POSIX
/// filesystems, so the game (or anything else) never observes a
/// partially-written file, and a crash mid-write leaves the previous good
/// file untouched.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    let tmp_path = tmp_path_for(path);
    fs::write(&tmp_path, contents)?;
    fs::rename(&tmp_path, path)?;
    Ok(())
}

fn tmp_path_for(path: &Path) -> PathBuf {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    PathBuf::from(tmp)
}

/// Ensures the static `.toc` exists with today's contents inside `dir`
/// (created if missing). Writes only when missing or different, so the
/// file's mtime doesn't churn on every sync tick. Returns whether it wrote.
pub fn ensure_toc(dir: &Path) -> io::Result<bool> {
    fs::create_dir_all(dir)?;
    let path = dir.join(TOC_FILE_NAME);
    let needs_write = match fs::read_to_string(&path) {
        Ok(existing) => existing != TOC_CONTENTS,
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => return Err(e),
    };
    if needs_write {
        fs::write(&path, TOC_CONTENTS)?;
    }
    Ok(needs_write)
}

/// Atomically (re)writes `AppData.lua` inside `dir`. Call `ensure_toc`
/// first (or otherwise guarantee `dir` exists) before calling this.
pub fn write_app_data_lua(
    dir: &Path,
    import_string: &str,
    region_string: Option<&str>,
    transfers: &[TransferLot],
    open_lots: &[OpenLot],
    written_at: i64,
) -> io::Result<()> {
    let contents = render_app_data_lua(import_string, region_string, transfers, open_lots, written_at);
    write_atomic(&dir.join(LUA_FILE_NAME), &contents)
}

/// Removes `LedgerSummary.lua` from `dir` if present. Called on unpair: the
/// previously written ledger snapshot must not survive an unpair, or "no
/// server data next login" only holds for a companion that was never paired.
/// A missing file is not an error -- there is nothing to remove.
pub fn remove_ledger_summary(dir: &Path) -> io::Result<()> {
    match fs::remove_file(dir.join(LEDGER_FILE_NAME)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Removes `Runs.lua` from `dir` if present. Same unpair rule as
/// `remove_ledger_summary`: a previously written buy-runs snapshot must not
/// survive an unpair. A missing file is not an error.
pub fn remove_runs(dir: &Path) -> io::Result<()> {
    match fs::remove_file(dir.join(RUNS_FILE_NAME)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// A WoW: Forever install's own toc for the mini-addon: the Forever client loads
/// `<Addon>_Camelot.toc` (spec, "The client"). Never written into `_retail_`.
pub const FOREVER_TOC_FILE_NAME: &str = "GoldCap_AppData_Camelot.toc";

/// The toc, with the interface the addon's passport reported, so it follows Forever patches. It
/// loads `Runs.lua` too (BUY 2.0): WoW skips a listed file that is not there, so a machine that
/// never pairs is unaffected.
pub fn forever_toc_contents(interface: i64) -> String {
    format!(
        "## Interface: {interface}\n## Title: GoldCap AppData\n## Notes: Auto-synced market data for GoldCap. File is rewritten by the GoldCap companion app.\n## LoadOnDemand: 0\nAppData.lua\nRuns.lua\n"
    )
}

/// At most this many scan results go to the addon: one per WoW account the install knows, and
/// an install rarely has more than a couple.
const MAX_IMPACTS: usize = 4;

/// `foreverImpact = { { at = …, updated = …, onlyYours = …, first = true, realm = '…', faction = '…' } }`
/// — the results of the players' own scans, newest send first, none older than
/// `CROWD_MAX_AGE_SECS` by `written_at`. `first` only when true and `faction` only when known.
/// Empty (nothing written) when no result is fresh. The addon prints the entry whose `at` is
/// one of its own account's folds.
fn render_impacts(impacts: &[crate::forever::ScanImpact], written_at: i64) -> Option<String> {
    let mut fresh: Vec<&crate::forever::ScanImpact> = impacts
        .iter()
        .filter(|i| written_at - i.sent_at <= crate::forever::CROWD_MAX_AGE_SECS)
        .collect();
    fresh.sort_by_key(|i| std::cmp::Reverse(i.sent_at));
    fresh.truncate(MAX_IMPACTS);
    if fresh.is_empty() {
        return None;
    }
    let entries: Vec<String> = fresh
        .iter()
        .map(|i| {
            let mut e = format!("at = {}, updated = {}, onlyYours = {}", i.at, i.updated, i.only_yours);
            if i.first {
                e.push_str(", first = true");
            }
            e.push_str(&format!(", realm = '{}'", escape_lua_string(&i.realm)));
            if let Some(f) = &i.faction {
                e.push_str(&format!(", faction = '{}'", escape_lua_string(f)));
            }
            format!("{{ {e} }}")
        })
        .collect();
    Some(format!("foreverImpact = {{ {} }}", entries.join(", ")))
}

/// `GoldCap_AppData = { foreverString = '…', foreverUpload = true, foreverImpact = { … }, writtenAt = … }`:
/// `foreverString` — every player's prices for this install's market (GCF1), when kept;
/// `foreverUpload` — this companion is paired and sends this install's scans (the addon says
/// "shared on your next /reload" only then); `foreverImpact` — what the player's own scans
/// changed (`render_impacts`), only while any is fresh; `transfers` (`render_transfers`) from
/// this install's own Forever saves, only while a lot is left to carry; `openLots`
/// (`render_open_lots`) from the Forever route only, while there is one; `stopList`,
/// `suggestedSettings` and `marketNotes` (`forever_advice::render`) while the account has them. No retail key is ever
/// written here.
pub fn render_forever_app_data_lua(
    forever_string: Option<&str>,
    uploads: bool,
    impacts: &[crate::forever::ScanImpact],
    transfers: &[TransferLot],
    open_lots: &[OpenLot],
    advice: &crate::forever_advice::Kept,
    written_at: i64,
) -> String {
    let mut fields = Vec::new();
    if let Some(s) = forever_string {
        fields.push(format!("foreverString = '{}'", escape_lua_string(s)));
    }
    if uploads {
        fields.push("foreverUpload = true".to_string());
    }
    fields.extend(render_impacts(impacts, written_at));
    fields.extend(render_transfers(transfers, written_at));
    fields.extend(render_open_lots(open_lots));
    fields.extend(crate::forever_advice::render(advice));
    fields.push(format!("writtenAt = {written_at}"));
    format!("GoldCap_AppData = {{ {} }}\n", fields.join(", "))
}

/// The Forever install's `GoldCap_AppData`: its `_Camelot.toc` (written only when it differs)
/// and `AppData.lua` (atomic). Nothing else: no retail toc, no LedgerSummary.lua; `Runs.lua` is written by the Forever leg
/// itself through `runs::apply_forever_fetch_result`.
#[allow(clippy::too_many_arguments)]
pub fn write_forever_app_data(
    dir: &Path,
    interface: i64,
    forever_string: Option<&str>,
    uploads: bool,
    impacts: &[crate::forever::ScanImpact],
    transfers: &[TransferLot],
    open_lots: &[OpenLot],
    advice: &crate::forever_advice::Kept,
    written_at: i64,
) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let toc = dir.join(FOREVER_TOC_FILE_NAME);
    let want = forever_toc_contents(interface);
    if fs::read_to_string(&toc).ok().as_deref() != Some(want.as_str()) {
        fs::write(&toc, &want)?;
    }
    write_atomic(
        &dir.join(LUA_FILE_NAME),
        &render_forever_app_data_lua(forever_string, uploads, impacts, transfers, open_lots, advice, written_at),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "goldcap-companion-lua-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn valid_gcs1_body_accepted() {
        assert!(is_valid_gcs1_body("GCS1;eu;dentarg;1752345678;..."));
    }

    #[test]
    fn non_gcs1_bodies_rejected() {
        assert!(!is_valid_gcs1_body(""));
        assert!(!is_valid_gcs1_body("realm_not_found"));
        assert!(!is_valid_gcs1_body("no_data"));
        assert!(!is_valid_gcs1_body("<html>502 Bad Gateway</html>"));
        assert!(!is_valid_gcs1_body("gcs1;lowercase-magic-does-not-count"));
    }

    #[test]
    fn escape_handles_backslash_and_quote() {
        assert_eq!(escape_lua_string(r"back\slash"), r"back\\slash");
        assert_eq!(escape_lua_string("it's"), r"it\'s");
        assert_eq!(escape_lua_string("a\nb"), r"a\nb");
        assert_eq!(
            escape_lua_string("plain-GCS1;eu:dentarg=1,2.3"),
            "plain-GCS1;eu:dentarg=1,2.3"
        );
    }

    #[test]
    fn escape_drops_nul_bytes_defensively() {
        assert_eq!(escape_lua_string("a\0b"), "ab");
    }

    #[test]
    fn render_app_data_lua_matches_expected_shape() {
        let rendered = render_app_data_lua("GCS1;eu;dentarg;1;abc", None, &[], &[], 1_752_345_678);
        assert_eq!(
            rendered,
            "GoldCap_AppData = { importString = 'GCS1;eu;dentarg;1;abc', writtenAt = 1752345678 }\n"
        );
    }

    #[test]
    fn render_app_data_lua_carries_the_region_string_between_the_two() {
        let rendered = render_app_data_lua(
            "GCS1;eu;dentarg;1;abc",
            Some("GCM1;eu;1789819200;I:1=2"),
            &[],
            &[],
            42,
        );
        assert_eq!(
            rendered,
            "GoldCap_AppData = { importString = 'GCS1;eu;dentarg;1;abc', regionString = 'GCM1;eu;1789819200;I:1=2', writtenAt = 42 }\n"
        );
    }

    #[test]
    fn render_app_data_lua_escapes_embedded_quote() {
        let rendered = render_app_data_lua("GCS1;it's-fine", None, &[], &[], 1);
        assert!(rendered.contains(r"GCS1;it\'s-fine"));
    }

    #[test]
    fn render_app_data_lua_escapes_the_region_string_too() {
        // Quote, backslash, both line breaks and a NUL: the NUL is dropped, the rest escaped.
        let rendered = render_app_data_lua("GCS1;a", Some("GCM1;it's\\\n\r\0fine"), &[], &[], 1);
        assert!(
            rendered.contains(r"regionString = 'GCM1;it\'s\\\n\rfine'"),
            "{rendered}"
        );
    }

    #[test]
    fn write_atomic_produces_final_file_with_no_tmp_left_behind() {
        let dir = temp_dir("atomic");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("AppData.lua");

        write_atomic(&target, "hello").unwrap();

        assert_eq!(fs::read_to_string(&target).unwrap(), "hello");
        assert!(
            !tmp_path_for(&target).exists(),
            "the .tmp file must be renamed away, not left behind"
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_atomic_overwrites_existing_file() {
        let dir = temp_dir("atomic-overwrite");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("AppData.lua");
        fs::write(&target, "old contents").unwrap();

        write_atomic(&target, "new contents").unwrap();

        assert_eq!(fs::read_to_string(&target).unwrap(), "new contents");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ensure_toc_writes_when_missing() {
        let dir = temp_dir("toc-missing");
        let wrote = ensure_toc(&dir).unwrap();
        assert!(wrote);
        assert_eq!(
            fs::read_to_string(dir.join(TOC_FILE_NAME)).unwrap(),
            TOC_CONTENTS
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ensure_toc_is_a_no_op_when_content_already_matches() {
        let dir = temp_dir("toc-match");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(TOC_FILE_NAME), TOC_CONTENTS).unwrap();

        let wrote = ensure_toc(&dir).unwrap();
        assert!(!wrote);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ensure_toc_rewrites_when_content_differs() {
        let dir = temp_dir("toc-stale");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(TOC_FILE_NAME), "## Interface: 110000\nold\n").unwrap();

        let wrote = ensure_toc(&dir).unwrap();
        assert!(wrote);
        assert_eq!(
            fs::read_to_string(dir.join(TOC_FILE_NAME)).unwrap(),
            TOC_CONTENTS
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn retail_toc_loads_on_12_1_7_and_an_old_toc_is_rewritten() {
        let interface = TOC_CONTENTS.lines().next().unwrap();
        assert_eq!(interface, "## Interface: 120007, 120100, 120105, 120107");

        let dir = temp_dir("toc-12-1-7");
        fs::create_dir_all(&dir).unwrap();
        let old = "## Interface: 120007\n## Title: GoldCap AppData\n## Notes: Auto-synced market data for GoldCap. File is rewritten by the GoldCap companion app.\n## LoadOnDemand: 0\nAppData.lua\nLedgerSummary.lua\nRuns.lua\n";
        fs::write(dir.join(TOC_FILE_NAME), old).unwrap();

        assert!(ensure_toc(&dir).unwrap());
        assert_eq!(fs::read_to_string(dir.join(TOC_FILE_NAME)).unwrap(), TOC_CONTENTS);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_app_data_lua_writes_expected_file() {
        let dir = temp_dir("appdata");
        fs::create_dir_all(&dir).unwrap();
        write_app_data_lua(&dir, "GCS1;eu;dentarg;1;abc", None, &[], &[], 42).unwrap();

        let contents = fs::read_to_string(dir.join(LUA_FILE_NAME)).unwrap();
        assert_eq!(
            contents,
            "GoldCap_AppData = { importString = 'GCS1;eu;dentarg;1;abc', writtenAt = 42 }\n"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_app_data_lua_writes_the_region_string_atomically() {
        let dir = temp_dir("appdata-region");
        fs::create_dir_all(&dir).unwrap();
        write_app_data_lua(&dir, "GCS1;eu;dentarg;1;abc", Some("GCM1;eu;1;I:1=2"), &[], &[], 42).unwrap();

        let contents = fs::read_to_string(dir.join(LUA_FILE_NAME)).unwrap();
        assert!(contents.contains("regionString = 'GCM1;eu;1;I:1=2'"));
        assert!(!tmp_path_for(&dir.join(LUA_FILE_NAME)).exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remove_ledger_summary_deletes_existing_file() {
        let dir = temp_dir("ledger-remove");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(LEDGER_FILE_NAME);
        fs::write(&target, "GoldCapLedgerSummary = {}\n").unwrap();

        remove_ledger_summary(&dir).unwrap();

        assert!(!target.exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remove_ledger_summary_is_ok_when_already_gone() {
        let dir = temp_dir("ledger-remove-twice");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(LEDGER_FILE_NAME);
        fs::write(&target, "GoldCapLedgerSummary = {}\n").unwrap();

        remove_ledger_summary(&dir).unwrap();
        remove_ledger_summary(&dir).unwrap();

        assert!(!target.exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remove_runs_deletes_existing_file() {
        let dir = temp_dir("runs-remove");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(RUNS_FILE_NAME);
        fs::write(&target, "GoldCap_AppRuns = {}\n").unwrap();

        remove_runs(&dir).unwrap();

        assert!(!target.exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remove_runs_is_ok_when_already_gone() {
        let dir = temp_dir("runs-remove-twice");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join(RUNS_FILE_NAME);
        fs::write(&target, "GoldCap_AppRuns = {}\n").unwrap();

        remove_runs(&dir).unwrap();
        remove_runs(&dir).unwrap();

        assert!(!target.exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn addon_dir_builds_expected_relative_path() {
        let root = Path::new("/Applications/World of Warcraft/_retail_");
        let dir = addon_dir(root);
        assert_eq!(
            dir,
            PathBuf::from(
                "/Applications/World of Warcraft/_retail_/Interface/AddOns/GoldCap_AppData"
            )
        );
    }

    #[test]
    fn a_forever_install_gets_its_own_toc_and_nothing_retail() {
        let dir = temp_dir("forever-appdata");
        write_forever_app_data(&dir, 16001, Some("GCF1;s;90;R;Horde;1;I:1=2=2===3=1=0"), true, &[], &[], &[], &Default::default(), 1790000000).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, vec!["AppData.lua".to_string(), FOREVER_TOC_FILE_NAME.to_string()]);
        assert!(std::fs::read_to_string(dir.join(FOREVER_TOC_FILE_NAME)).unwrap().starts_with("## Interface: 16001\n"));
        assert_eq!(
            std::fs::read_to_string(dir.join(LUA_FILE_NAME)).unwrap(),
            "GoldCap_AppData = { foreverString = 'GCF1;s;90;R;Horde;1;I:1=2=2===3=1=0', foreverUpload = true, writtenAt = 1790000000 }\n"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_forever_install_without_prices_or_pairing_still_says_the_companion_is_there() {
        assert_eq!(render_forever_app_data_lua(None, false, &[], &[], &[], &Default::default(), 5), "GoldCap_AppData = { writtenAt = 5 }\n");
        assert_eq!(render_forever_app_data_lua(None, true, &[], &[], &[], &Default::default(), 5), "GoldCap_AppData = { foreverUpload = true, writtenAt = 5 }\n");
        // A realm with a quote survives the Lua string.
        assert_eq!(
            render_forever_app_data_lua(Some("GCF1;s;90;Zul'jin;-;1;I:1=2=2===3=1=0"), false, &[], &[], &[], &Default::default(), 5),
            "GoldCap_AppData = { foreverString = 'GCF1;s;90;Zul\\'jin;-;1;I:1=2=2===3=1=0', writtenAt = 5 }\n"
        );
    }

    fn impact(at: i64, sent_at: i64, updated: u32, only_yours: u32, first: bool, realm: &str, faction: Option<&str>) -> crate::forever::ScanImpact {
        crate::forever::ScanImpact { at, sent_at, updated, only_yours, first, realm: realm.into(), faction: faction.map(str::to_string) }
    }

    #[test]
    fn scan_impacts_are_written_newest_first_with_optional_keys_and_an_escaped_realm() {
        let now = 1_790_500_000;
        let older = impact(1790461000, now - 3600, 2210, 2210, true, "Classic Beta PvE 2", Some("Horde"));
        let newer = impact(1790464249, now - 60, 412, 38, false, "Zul'jin", None);
        // Input order does not matter: the newest send is first.
        assert_eq!(
            render_forever_app_data_lua(None, true, &[older.clone(), newer.clone()], &[], &[], &Default::default(), now),
            format!("GoldCap_AppData = {{ foreverUpload = true, foreverImpact = {{ \
{{ at = 1790464249, updated = 412, onlyYours = 38, realm = 'Zul\\'jin' }}, \
{{ at = 1790461000, updated = 2210, onlyYours = 2210, first = true, realm = 'Classic Beta PvE 2', faction = 'Horde' }} }}, writtenAt = {now} }}\n")
        );
    }

    #[test]
    fn a_scan_impact_older_than_72_hours_is_left_out_and_at_most_four_go() {
        let now = 1_790_500_000;
        let stale = impact(1, now - crate::forever::CROWD_MAX_AGE_SECS - 1, 5, 1, false, "R", None);
        let edge = impact(2, now - crate::forever::CROWD_MAX_AGE_SECS, 5, 1, false, "R", None);
        // Only stale ones: nothing is written, the bytes are 1.15.0's.
        assert_eq!(render_forever_app_data_lua(None, true, std::slice::from_ref(&stale), &[], &[], &Default::default(), now), format!("GoldCap_AppData = {{ foreverUpload = true, writtenAt = {now} }}\n"));
        let lua = render_forever_app_data_lua(None, false, &[stale, edge], &[], &[], &Default::default(), now);
        assert_eq!(lua.matches("{ at = ").count(), 1);
        assert!(lua.contains("at = 2,"));
        let many: Vec<_> = (0..6).map(|i| impact(100 + i, now - 10 * (i + 1), 5, 1, false, "R", None)).collect();
        let lua = render_forever_app_data_lua(None, false, &many, &[], &[], &Default::default(), now);
        assert_eq!(lua.matches("{ at = ").count(), 4);
        assert!(lua.contains("at = 100,") && lua.contains("at = 103,") && !lua.contains("at = 104,"));
    }

    #[test]
    fn with_no_scan_impact_the_forever_bytes_are_unchanged() {
        assert_eq!(render_forever_app_data_lua(Some("GCF1;s;90;R;Horde;1;I:1=2=2===3=1=0"), true, &[], &[], &[], &Default::default(), 9), "GoldCap_AppData = { foreverString = 'GCF1;s;90;R;Horde;1;I:1=2=2===3=1=0', foreverUpload = true, writtenAt = 9 }\n");
    }

    #[test]
    fn retail_appdata_is_byte_for_byte_what_it_was() {
        // The two shapes retail has ever written — this plan must not move a byte of either.
        assert_eq!(render_app_data_lua("GCS1;eu;x;1;I:1=2", None, &[], &[], 7), "GoldCap_AppData = { importString = 'GCS1;eu;x;1;I:1=2', writtenAt = 7 }\n");
        assert_eq!(
            render_app_data_lua("GCS1;eu;x;1;I:1=2", Some("GCM1;eu;1;I:1=2"), &[], &[], 7),
            "GoldCap_AppData = { importString = 'GCS1;eu;x;1;I:1=2', regionString = 'GCM1;eu;1;I:1=2', writtenAt = 7 }\n"
        );
        assert!(!TOC_CONTENTS.contains("16001"), "retail's toc is retail's");
        // Scan results are a Forever-only key: retail's renderer has no way to write one.
        assert!(!render_app_data_lua("GCS1;eu;x;1;I:1=2", Some("GCM1;eu;1;I:1=2"), &[], &[], 7).contains("foreverImpact"));
    }

    const NOW: i64 = 1_796_700_000;

    fn lot(key: &str, at: i64) -> TransferLot {
        TransferLot {
            key: key.into(),
            from: "Meolis-Tarren Mill".into(),
            to: "Veolis".into(),
            region: "eu".into(),
            item_id: 108352,
            position_key: "item:108352:12:0:0".into(),
            item_name: Some("Goldclover Leaf".into()),
            qty: 38,
            total: 7596482,
            acquired_at: 1796000000,
            source: "sniper".into(),
            at,
        }
    }

    const ONE_LOT: &str = "transfers = { { key = 'k1', from = 'Meolis-Tarren Mill', to = 'Veolis', region = 'eu', \
itemID = 108352, positionKey = 'item:108352:12:0:0', itemName = 'Goldclover Leaf', qty = 38, total = 7596482, \
acquiredAt = 1796000000, source = 'sniper', at = 1796661574 } }";

    #[test]
    fn with_nothing_to_carry_both_games_write_the_bytes_they_always_did() {
        // A lot past the 90 days counts as nothing: no key, not an empty table.
        let stale = [lot("old", NOW - TRANSFER_MAX_AGE_SECS - 1)];
        for nothing in [&[][..], &stale[..]] {
            assert_eq!(
                render_app_data_lua("GCS1;eu;x;1;I:1=2", None, nothing, &[], NOW),
                format!("GoldCap_AppData = {{ importString = 'GCS1;eu;x;1;I:1=2', writtenAt = {NOW} }}\n")
            );
            assert_eq!(
                render_app_data_lua("GCS1;eu;x;1;I:1=2", Some("GCM1;eu;1;I:1=2"), nothing, &[], NOW),
                format!("GoldCap_AppData = {{ importString = 'GCS1;eu;x;1;I:1=2', regionString = 'GCM1;eu;1;I:1=2', writtenAt = {NOW} }}\n")
            );
            assert_eq!(render_forever_app_data_lua(None, false, &[], nothing, &[], &Default::default(), NOW), format!("GoldCap_AppData = {{ writtenAt = {NOW} }}\n"));
            assert_eq!(
                render_forever_app_data_lua(Some("GCF1;s;90;R;Horde;1;I:1=2=2===3=1=0"), true, &[], nothing, &[], &Default::default(), NOW),
                format!("GoldCap_AppData = {{ foreverString = 'GCF1;s;90;R;Horde;1;I:1=2=2===3=1=0', foreverUpload = true, writtenAt = {NOW} }}\n")
            );
        }
    }

    #[test]
    fn one_lot_is_written_exactly_before_written_at_in_both_games() {
        let one = [lot("k1", 1796661574)];
        assert_eq!(
            render_app_data_lua("GCS1;eu;x;1;I:1=2", Some("GCM1;eu;1;I:1=2"), &one, &[], NOW),
            format!("GoldCap_AppData = {{ importString = 'GCS1;eu;x;1;I:1=2', regionString = 'GCM1;eu;1;I:1=2', {ONE_LOT}, writtenAt = {NOW} }}\n")
        );
        let scan = impact(1796661000, NOW - 60, 412, 38, false, "R", None);
        assert_eq!(
            render_forever_app_data_lua(Some("GCF1;s"), true, &[scan], &one, &[], &Default::default(), NOW),
            format!("GoldCap_AppData = {{ foreverString = 'GCF1;s', foreverUpload = true, foreverImpact = {{ {{ at = 1796661000, updated = 412, onlyYours = 38, realm = 'R' }} }}, {ONE_LOT}, writtenAt = {NOW} }}\n")
        );
        // Without a name the key is left out, and nothing else moves.
        let nameless = TransferLot { item_name: None, ..one[0].clone() };
        assert_eq!(
            render_forever_app_data_lua(None, false, &[], &[nameless], &[], &Default::default(), NOW),
            format!("GoldCap_AppData = {{ {}, writtenAt = {NOW} }}\n", ONE_LOT.replace("itemName = 'Goldclover Leaf', ", ""))
        );
    }

    #[test]
    fn every_carried_string_reads_back_in_lua_as_it_was_parked() {
        // The addon's keys join their parts with byte 1; names and links can hold a quote.
        let key = "send\u{1}eu\u{1}Meolis-Tarren Mill\u{1}1796661574\u{1}1\u{1}42";
        let odd = TransferLot {
            key: key.into(),
            from: "Zul'jin \\ Line\nTwo".into(),
            item_name: Some("It's \"quoted\"\r".into()),
            ..lot("unused", NOW - 60)
        };
        let text = render_forever_app_data_lua(None, false, &[], std::slice::from_ref(&odd), &[], &Default::default(), NOW);
        let lua = mlua::Lua::new_with(mlua::StdLib::NONE, mlua::LuaOptions::default()).unwrap();
        lua.load(&text).exec().unwrap();
        let data: mlua::Table = lua.globals().get("GoldCap_AppData").unwrap();
        let carried: mlua::Table = data.get::<mlua::Table>("transfers").unwrap().get(1).unwrap();
        let read = |k: &str| carried.get::<String>(k).unwrap();
        assert_eq!(read("key"), key);
        assert_eq!(read("from"), odd.from);
        assert_eq!(read("itemName"), "It's \"quoted\"\r");
        assert_eq!(carried.get::<i64>("total").unwrap(), 7596482);
        assert_eq!(data.get::<i64>("writtenAt").unwrap(), NOW);
    }

    #[test]
    fn a_lot_is_carried_for_90_days_by_its_mail_time() {
        let edge = lot("edge", NOW - TRANSFER_MAX_AGE_SECS);
        let past = lot("past", NOW - TRANSFER_MAX_AGE_SECS - 1);
        let ahead = lot("ahead", NOW + 3600);
        let text = render_app_data_lua("GCS1;a", None, &[past, ahead, edge], &[], NOW);
        assert!(text.contains("key = 'edge'") && text.contains("key = 'ahead'"), "{text}");
        assert!(!text.contains("key = 'past'"), "{text}");
        // A time no clock could give does not wrap around into a fresh lot.
        assert!(!render_app_data_lua("GCS1;a", None, &[lot("min", i64::MIN)], &[], NOW).contains("transfers"));
    }

    #[test]
    fn past_the_cap_the_oldest_lots_go_and_the_rest_are_written_oldest_first() {
        // Given newest first: the order written is by mail time, then key.
        let many: Vec<TransferLot> = (0..MAX_TRANSFERS as i64 + 3).rev().map(|i| lot(&format!("k{i:04}"), NOW - 100_000 + i)).collect();
        let text = render_app_data_lua("GCS1;a", None, &many, &[], NOW);
        assert_eq!(text.matches("{ key = ").count(), MAX_TRANSFERS);
        for gone in ["k0000", "k0001", "k0002"] {
            assert!(!text.contains(&format!("'{gone}'")), "{gone}");
        }
        let first = text.find("key = 'k0003'").unwrap();
        let last = text.find(&format!("key = 'k{:04}'", MAX_TRANSFERS + 2)).unwrap();
        assert!(first < last);
        // Two lots of one second go by key.
        let tied = render_app_data_lua("GCS1;a", None, &[lot("b", NOW), lot("a", NOW)], &[], NOW);
        assert!(tied.find("key = 'a'").unwrap() < tied.find("key = 'b'").unwrap());
    }

    #[test]
    fn the_forever_toc_loads_runs_and_the_retail_toc_is_unchanged() {
        assert_eq!(
            forever_toc_contents(16001),
            "## Interface: 16001\n## Title: GoldCap AppData\n## Notes: Auto-synced market data for GoldCap. File is rewritten by the GoldCap companion app.\n## LoadOnDemand: 0\nAppData.lua\nRuns.lua\n"
        );
        assert!(TOC_CONTENTS.ends_with("AppData.lua\nLedgerSummary.lua\nRuns.lua\n"));
    }

    // ---- openLots: the account's open purchase lots on goldcap.gg ----

    const ONE_OPEN_LOT: &str = "openLots = { { k = { 'mail\u{1}eu\u{1}Zul\\'jin-Tarren Mill\u{1}42', 'buyrun\u{1}x' }, \
c = 'Zul\\'jin-Tarren Mill', r = 'eu', i = 210796, o = 20, t = 123456, at = 1765200000, s = 'goldcap_sniper' } }";

    #[test]
    fn with_no_open_lots_both_games_write_what_1_30_0_wrote() {
        // 1.30.0's bytes, with and without a mailed lot: no open lot adds nothing, not an empty table.
        let one = [lot("k1", 1796661574)];
        assert_eq!(
            render_app_data_lua("GCS1;eu;x;1;I:1=2", Some("GCM1;eu;1;I:1=2"), &one, &[], NOW),
            format!("GoldCap_AppData = {{ importString = 'GCS1;eu;x;1;I:1=2', regionString = 'GCM1;eu;1;I:1=2', {ONE_LOT}, writtenAt = {NOW} }}\n")
        );
        assert_eq!(render_app_data_lua("GCS1;eu;x;1;I:1=2", None, &[], &[], 7), "GoldCap_AppData = { importString = 'GCS1;eu;x;1;I:1=2', writtenAt = 7 }\n");
        assert_eq!(
            render_forever_app_data_lua(Some("GCF1;s"), true, &[], &one, &[], &Default::default(), NOW),
            format!("GoldCap_AppData = {{ foreverString = 'GCF1;s', foreverUpload = true, {ONE_LOT}, writtenAt = {NOW} }}\n")
        );
        assert_eq!(render_forever_app_data_lua(None, false, &[], &[], &[], &Default::default(), 5), "GoldCap_AppData = { writtenAt = 5 }\n");
    }

    #[test]
    fn open_lots_are_written_after_transfers_and_before_written_at_in_both_games() {
        let open = [crate::open_lots::tests::one_lot()];
        let one = [lot("k1", 1796661574)];
        assert_eq!(
            render_app_data_lua("GCS1;eu;x;1;I:1=2", None, &one, &open, NOW),
            format!("GoldCap_AppData = {{ importString = 'GCS1;eu;x;1;I:1=2', {ONE_LOT}, {ONE_OPEN_LOT}, writtenAt = {NOW} }}\n")
        );
        assert_eq!(
            render_forever_app_data_lua(None, true, &[], &[], &open, &Default::default(), NOW),
            format!("GoldCap_AppData = {{ foreverUpload = true, {ONE_OPEN_LOT}, writtenAt = {NOW} }}\n")
        );
        let two = [open[0].clone(), crate::open_lots::OpenLot { keys: vec!["a".into()], item_id: 5, bought_at: 1765300000, ..open[0].clone() }];
        let text = render_app_data_lua("GCS1;a", None, &[], &two, NOW);
        assert_eq!(text.matches("{ k = ").count(), 2);
        assert!(text.find("i = 210796").unwrap() < text.find("i = 5,").unwrap(), "in the order kept: {text}");
    }

    #[test]
    fn an_open_lot_reads_back_in_lua_byte_for_byte_from_the_sites_json() {
        // From the wire: a JSON \u0001 in a key and a quote in a name, through serde, the renderer and Lua.
        let body = crate::open_lots::tests::body("forever", &[crate::open_lots::tests::ONE_LOT_JSON]);
        let lots = crate::open_lots::parse(&body, crate::open_lots::Game::Forever).unwrap();
        let text = render_forever_app_data_lua(None, false, &[], &[], &lots, &Default::default(), NOW);
        let lua = mlua::Lua::new_with(mlua::StdLib::NONE, mlua::LuaOptions::default()).unwrap();
        lua.load(&text).exec().unwrap();
        let data: mlua::Table = lua.globals().get("GoldCap_AppData").unwrap();
        let open: mlua::Table = data.get::<mlua::Table>("openLots").unwrap().get(1).unwrap();
        let keys: mlua::Table = open.get("k").unwrap();
        let first: mlua::String = keys.get(1).unwrap();
        assert_eq!(first.as_bytes().to_vec(), b"mail\x01eu\x01Zul'jin-Tarren Mill\x0142".to_vec());
        assert_eq!(keys.get::<String>(2).unwrap(), "buyrun\u{1}x");
        assert_eq!(keys.raw_len(), 2);
        assert_eq!(open.get::<String>("c").unwrap(), "Zul'jin-Tarren Mill");
        assert_eq!(open.get::<String>("r").unwrap(), "eu");
        assert_eq!(open.get::<String>("s").unwrap(), "goldcap_sniper");
        for (k, v) in [("i", 210796), ("o", 20), ("t", 123456), ("at", 1765200000)] {
            assert_eq!(open.get::<i64>(k).unwrap(), v, "{k}");
        }
        assert_eq!(data.get::<i64>("writtenAt").unwrap(), NOW);
    }

    #[test]
    fn market_notes_come_last_of_the_advice_and_without_them_nothing_else_changes() {
        use crate::forever_advice::{parse_stop_answer, parse_stop_list, tests, Kept};
        let (stop_list, market_notes) = parse_stop_answer(tests::TRAPS_AND_NOTES).unwrap();
        let with = render_forever_app_data_lua(None, true, &[], &[], &[], &Kept { stop_list: Some(stop_list.clone()), market_notes, ..Kept::default() }, NOW);
        let without = render_forever_app_data_lua(None, true, &[], &[], &[], &Kept { stop_list: Some(stop_list), ..Kept::default() }, NOW);
        let lua = mlua::Lua::new_with(mlua::StdLib::NONE, mlua::LuaOptions::default()).unwrap();
        lua.load(&with).exec().unwrap();
        let crowd: i64 = lua.load("return GoldCap_AppData.marketNotes.markets['6938|Horde'][2589].crowd").eval().unwrap();
        assert_eq!(crowd, 6);
        let (notes_at, end) = (with.find(", marketNotes = ").unwrap(), with.find(", writtenAt").unwrap());
        assert_eq!(format!("{}{}", &with[..notes_at], &with[end..]), without);

        // A stop list answer without marketNotes writes what it wrote before.
        let plain = Kept { stop_list: Some(parse_stop_list(tests::STOP_LIST).unwrap()), ..Kept::default() };
        let (list, notes) = parse_stop_answer(tests::STOP_LIST).unwrap();
        assert_eq!(render_forever_app_data_lua(None, true, &[], &[], &[], &Kept { stop_list: Some(list), market_notes: notes, ..Kept::default() }, NOW),
            render_forever_app_data_lua(None, true, &[], &[], &[], &plain, NOW));
    }

    #[test]
    fn the_stop_list_and_suggested_settings_follow_open_lots_and_empty_ones_change_no_byte() {
        use crate::forever_advice::{parse_stop_list, parse_suggested, tests, Advice, Kept};
        let open = [crate::open_lots::tests::one_lot()];
        let advice = Kept { stop_list: Some(parse_stop_list(tests::STOP_LIST).unwrap()), suggested: Some(parse_suggested(tests::PROFILE).unwrap()), ..Kept::default() };
        let text = render_forever_app_data_lua(None, true, &[], &[], &open, &advice, NOW);
        let [stop, suggested] = crate::forever_advice::render(&advice).try_into().unwrap();
        assert_eq!(text, format!("GoldCap_AppData = {{ foreverUpload = true, {ONE_OPEN_LOT}, {stop}, {suggested}, writtenAt = {NOW} }}\n"));
        let lua = mlua::Lua::new_with(mlua::StdLib::NONE, mlua::LuaOptions::default()).unwrap();
        lua.load(&text).exec().unwrap();
        let n: i64 = lua.load("return #GoldCap_AppData.stopList.markets['6938|Alliance']").eval().unwrap();
        assert_eq!(n, 2);

        let before = render_forever_app_data_lua(Some("GCF1;s"), true, &[], &[], &open, &Kept::default(), NOW);
        let empty = Kept {
            stop_list: Some(Advice { at: 1, markets: Default::default() }),
            suggested: Some(Advice { at: 1, markets: Default::default() }),
            market_notes: Some(Advice { at: 1, markets: Default::default() }),
        };
        assert_eq!(render_forever_app_data_lua(Some("GCF1;s"), true, &[], &[], &open, &empty, NOW), before);
        assert!(!before.contains("stopList") && !before.contains("suggestedSettings") && !before.contains("marketNotes"));
    }
}
