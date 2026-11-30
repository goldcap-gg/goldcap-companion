//! Pairing and ledger upload.
//!
//! Which rows have already been sent is tracked HERE, in the companion's own
//! config directory — never in the addon's SavedVariables, which WoW rewrites
//! at logout. Losing this file is harmless: the server is idempotent on the
//! addon's dedupe key, so the worst case is one redundant full re-send.

use crate::savedvars::{
    GoldPoint, ItemNameReport, LedgerData, LedgerEntry, LiveObservation, OwnedLot,
};
use std::collections::HashSet;
use std::path::Path;

/// Must not exceed the API's own per-request cap (see routes/ledger.ts).
pub const MAX_BATCH: usize = 500;

pub const STATE_FILE_NAME: &str = "uploaded.json";

const CLAIM_URL: &str = "https://api.goldcap.gg/v1/companion/claim";
const UPLOAD_URL: &str = "https://api.goldcap.gg/v1/ledger/upload";

pub const LIVE_OBSERVATIONS_URL: &str = "https://api.goldcap.gg/v1/live-observations";
/// Must not exceed the API's own per-request cap (routes/live-observations.ts).
pub const MAX_OBSERVATION_BATCH: usize = 200;

pub const ITEM_NAMES_URL: &str = "https://api.goldcap.gg/v1/addon/item-names";
/// Must not exceed the API's own per-request cap (routes/item-names.ts).
pub const MAX_ITEM_NAME_BATCH: usize = 100;

pub const OWNED_LOTS_URL: &str = "https://api.goldcap.gg/v1/owned-lots";
/// Must not exceed the API's own per-request cap (routes/owned-lots.ts).
pub const MAX_OWNED_LOT_BATCH: usize = 500;

/// The client passport header (docs/companion/AGENTS.md "Client passport").
pub const CLIENT_HEADER: &str = "X-GoldCap-Client";

/// A file stamped by a non-retail client (WoW: Forever, Classic) must never reach the
/// retail upload routes. Unstamped files predate the passport and are retail — but that
/// holds only because this companion reads only `_retail_`. An unstamped file read from
/// any other folder is unknown, not retail, and must not be treated as uploadable here.
pub fn uploadable(data: &LedgerData) -> bool {
    data.client.as_ref().map_or(true, |p| p.is_retail())
}

pub fn with_client(req: reqwest::RequestBuilder, data: &LedgerData) -> reqwest::RequestBuilder {
    match &data.client {
        Some(p) => req.header(CLIENT_HEADER, p.header_value()),
        None => req,
    }
}

/// Why the last ledger pass did not get everything up, as the Status screen and the tray put it.
/// The text in `UploadStats::last_error` is for the log; the screen words come from this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UploadFailure {
    /// goldcap.gg could not be reached, or answered 5xx or 429: the rows wait and go next sync.
    Unreachable,
    /// 401: goldcap.gg no longer accepts this computer's pairing.
    Unauthorized,
    /// Any other answer: sending the same rows again gets the same answer.
    Refused,
    /// A SavedVariables file could not be read.
    Unreadable,
}

impl UploadFailure {
    /// The kind of an error text saved by a Companion that did not save the kind. Only ever
    /// used until the next pass, which saves both.
    fn of_legacy_text(text: &str) -> Self {
        if text.contains("401") {
            UploadFailure::Unauthorized
        } else if text.starts_with("request failed") {
            UploadFailure::Unreachable
        } else if text.starts_with("could not read") {
            UploadFailure::Unreadable
        } else {
            UploadFailure::Refused
        }
    }
}

/// One failed batch: what kind of failure, and the line for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadError {
    pub kind: UploadFailure,
    pub text: String,
}

impl UploadError {
    /// The answer to a request that reached goldcap.gg but was not a success.
    pub fn from_status(code: u16) -> Self {
        let kind = match code {
            401 => UploadFailure::Unauthorized,
            429 | 500..=599 => UploadFailure::Unreachable,
            _ => UploadFailure::Refused,
        };
        UploadError { kind, text: format!("goldcap.gg answered {code}") }
    }

    pub fn unreachable(text: String) -> Self {
        UploadError { kind: UploadFailure::Unreachable, text }
    }
}

/// What the Status screen shows for the ledger stage. Kept next to the dedupe
/// keys in the same file so a restart does not reset the counter to zero.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadStats {
    pub total_sent: u64,
    pub last_upload_at: Option<i64>,
    /// Rows read out of SavedVariables that the server has not accepted yet.
    pub pending: u64,
    /// The words for the last failure: always in the log, and on screen only under a refusal
    /// the screen cannot name otherwise.
    pub last_error: Option<String>,
    /// What kind of failure `last_error` was. Set and cleared with it.
    pub last_error_kind: Option<UploadFailure>,
}

/// The on-disk shape. v1.0.0 wrote a bare array of keys; `load_from` still
/// accepts that and migrates it on the next successful write.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedState {
    #[serde(default)]
    keys: HashSet<String>,
    #[serde(default)]
    total_sent: u64,
    #[serde(default)]
    last_upload_at: Option<i64>,
    #[serde(default)]
    pending: u64,
    #[serde(default)]
    last_error: Option<String>,
    #[serde(default)]
    last_error_kind: Option<UploadFailure>,
}

#[derive(Debug, Default, Clone)]
pub struct UploadState {
    uploaded: HashSet<String>,
    stats: UploadStats,
}

impl UploadState {
    /// 8000 → 20000: live observations add up to 200 fingerprints per scan
    /// on top of ledger + gold; eviction is arbitrary, and evicting a
    /// LEDGER key causes harmless-but-wasteful re-uploads.
    pub const MAX_KEYS: usize = 20000;

    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        // The two on-disk shapes are told apart by the first non-whitespace
        // byte, not by which one happens to parse first: v1.0.0 wrote a bare
        // JSON array of keys, the current format a JSON object. Trying
        // PersistedState (an object) first and falling back to a bare
        // HashSet on error is NOT unambiguous — serde's derived
        // Deserialize accepts a JSON array against any struct positionally
        // (visit_seq), so a legacy array can parse straight into
        // PersistedState if its elements happen to fit the struct's fields
        // in order. That only failed to bite here because `keys` (a
        // HashSet<String>) is field 0: a bare string element can never
        // satisfy it. Reorder the fields, or add one whose type a string
        // could satisfy, and the try-object-first approach would start
        // silently parsing legacy arrays as an object with every key
        // dropped — a full ledger re-upload. Branching on the leading byte
        // makes that impossible by construction instead of by luck.
        if text.trim_start().starts_with('[') {
            return match serde_json::from_str::<HashSet<String>>(&text) {
                Ok(keys) => Self {
                    uploaded: keys,
                    stats: UploadStats::default(),
                },
                Err(_) => Self::default(),
            };
        }
        match serde_json::from_str::<PersistedState>(&text) {
            Ok(p) => Self {
                uploaded: p.keys,
                stats: UploadStats {
                    total_sent: p.total_sent,
                    last_upload_at: p.last_upload_at,
                    pending: p.pending,
                    last_error_kind: p
                        .last_error_kind
                        .or_else(|| p.last_error.as_deref().map(UploadFailure::of_legacy_text)),
                    last_error: p.last_error,
                },
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let persisted = PersistedState {
            keys: self.uploaded.clone(),
            total_sent: self.stats.total_sent,
            last_upload_at: self.stats.last_upload_at,
            pending: self.stats.pending,
            last_error: self.stats.last_error.clone(),
            last_error_kind: self.stats.last_error_kind,
        };
        let text = serde_json::to_string(&persisted)?;
        std::fs::write(path, text)
    }

    pub fn stats(&self) -> &UploadStats {
        &self.stats
    }

    pub fn record_upload(&mut self, rows: u64, at: i64) {
        self.stats.total_sent += rows;
        self.stats.last_upload_at = Some(at);
    }

    pub fn set_pending(&mut self, pending: u64) {
        self.stats.pending = pending;
    }

    pub fn set_last_error(&mut self, error: Option<UploadError>) {
        self.stats.last_error_kind = error.as_ref().map(|e| e.kind);
        self.stats.last_error = error.map(|e| e.text);
    }

    pub fn contains(&self, key: &str) -> bool {
        self.uploaded.contains(key)
    }

    // Only the tests below inspect the raw key set directly; production code
    // goes through `contains`/`stats`. Gated so a non-test build never carries
    // dead public API for clippy to flag.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.uploaded.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.uploaded.len()
    }

    pub fn remember(&mut self, keys: &[String]) {
        for key in keys {
            self.uploaded.insert(key.clone());
        }
        while self.uploaded.len() > Self::MAX_KEYS {
            let Some(victim) = self.uploaded.iter().next().cloned() else {
                break;
            };
            self.uploaded.remove(&victim);
        }
    }

    pub fn remember_entries(&mut self, entries: &[&LedgerEntry]) {
        let keys: Vec<String> = entries.iter().map(|e| entry_fingerprint(e)).collect();
        self.remember(&keys);
    }

    pub fn remember_gold(&mut self, points: &[&GoldPoint]) {
        let keys: Vec<String> = points.iter().map(|g| gold_fingerprint(g)).collect();
        self.remember(&keys);
    }
}

/// The dedupe key PLUS every mutable field the server is allowed to correct.
/// Fingerprinting on the key alone would permanently skip the "Sale Pending"
/// maturation, which reuses the same key on purpose once the money lands.
///
/// `region` joined the list on 2026-08-28. The addon used to stamp rows with
/// the region of the last IMPORT rather than the one the character plays in,
/// and now repairs those rows in place (GC.Ledger.RepairCharacterRegions).
/// With region outside the fingerprint that repair could never reach the
/// server: same key, same money, so the companion skipped the row forever and
/// the website went on pairing sales against a market they never happened in.
///
/// Adding a field invalidates every key already on disk, so the next run does
/// one full re-send. That is the documented worst case for this file (see the
/// module header) and exactly what is wanted here: it is what carries the
/// correction up for players who already have bad rows stored.
pub(crate) fn entry_fingerprint(e: &LedgerEntry) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        e.key,
        e.total,
        e.cut,
        e.deposit,
        e.pending,
        e.region.as_deref().unwrap_or("")
    )
}

pub(crate) fn gold_fingerprint(g: &GoldPoint) -> String {
    format!("gold|{}|{}", g.character, g.at)
}

/// `live|` prefix so observation fingerprints share uploaded.json's one key
/// set with ledger (bare key) and gold (`gold|`) fingerprints safely.
/// An observation is immutable — item + scan time IS its identity.
fn observation_fingerprint(o: &LiveObservation) -> String {
    format!("live|{}|{}", o.item_id, o.scanned_at)
}

/// Rows worth sending: not yet fingerprinted, and stamped with the SAME
/// region the companion is configured for — a row scanned on a
/// wrong-region alt must not be filed under this config's realm slug.
fn pending_observations<'a>(
    data: &'a LedgerData,
    state: &UploadState,
    region: &str,
) -> Vec<&'a LiveObservation> {
    data.observations
        .iter()
        .filter(|o| o.region == region && !state.contains(&observation_fingerprint(o)))
        .collect()
}

/// `name|` prefix, same shared key set as ledger / `gold|` / `live|`. A report
/// is re-sent only when the addon re-records it (`at` moves).
fn item_name_fingerprint(r: &ItemNameReport) -> String {
    format!("name|{}|{}|{}", r.item_id, r.locale, r.at)
}

fn pending_item_names<'a>(data: &'a LedgerData, state: &UploadState) -> Vec<&'a ItemNameReport> {
    data.item_names
        .iter()
        .filter(|r| !state.contains(&item_name_fingerprint(r)))
        .collect()
}

/// `owned|` prefix, same shared key set as ledger / `gold|` / `live|` / `name|`. Keyed on
/// auctionID PLUS seenAt and cancelledAt (not auctionID alone): a re-seen lot's seenAt moving
/// forward, or a cancellation landing, are both new facts the server has not seen yet.
pub(crate) fn owned_lot_fingerprint(l: &OwnedLot) -> String {
    format!(
        "owned|{}|{}|{}",
        l.auction_id,
        l.seen_at,
        l.cancelled_at.unwrap_or(0)
    )
}

/// Rows worth sending: not yet fingerprinted, and stamped with the SAME region the companion
/// is configured for -- same rule as pending_observations. Deduped by auction_id, newest
/// seen_at wins: the addon's SavedVariables can carry more than one row for the same
/// auction_id (a stale row from a prior character scope not yet pruned, or the rare
/// cross-character id collision the addon's own doc calls out) -- the server's primary key is
/// (user_id, region, auction_id), so sending two rows for the same id in one batch would
/// either race each other or double-count in the accepted/updated response.
fn pending_owned_lots<'a>(
    data: &'a LedgerData,
    state: &UploadState,
    region: &str,
) -> Vec<&'a OwnedLot> {
    let mut by_auction_id: std::collections::HashMap<i64, &'a OwnedLot> =
        std::collections::HashMap::new();
    for lot in data
        .owned_lots
        .iter()
        .filter(|l| l.region == region && !state.contains(&owned_lot_fingerprint(l)))
    {
        match by_auction_id.get(&lot.auction_id) {
            Some(existing) if existing.seen_at >= lot.seen_at => {}
            _ => {
                by_auction_id.insert(lot.auction_id, lot);
            }
        }
    }
    by_auction_id.into_values().collect()
}

pub fn pending<'a>(
    data: &'a LedgerData,
    state: &UploadState,
) -> (Vec<&'a LedgerEntry>, Vec<&'a GoldPoint>) {
    let entries = data
        .entries
        .iter()
        .filter(|e| !state.contains(&entry_fingerprint(e)))
        .collect();
    let gold = data
        .gold
        .iter()
        .filter(|g| !state.contains(&gold_fingerprint(g)))
        .collect();
    (entries, gold)
}

/// Trades a pairing code for a long-lived upload token.
pub async fn claim_code(
    client: &reqwest::Client,
    code: &str,
    label: &str,
) -> Result<String, String> {
    let res = client
        .post(CLAIM_URL)
        .json(&serde_json::json!({ "code": code, "label": label }))
        .send()
        .await
        .map_err(|e| format!("request failed: {}", crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT)))?;
    if !res.status().is_success() {
        return Err("that code is not valid, get a fresh one on goldcap.gg/account".into());
    }
    let body: serde_json::Value = res.json().await.map_err(|e| crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT))?;
    body.get("token")
        .and_then(|t| t.as_str())
        .map(|t| t.to_string())
        .ok_or_else(|| "the server did not return a token".to_string())
}

/// Posts one batch. Returns Ok only when the server accepted it, so a failed
/// batch is retried on the next tick rather than being silently forgotten.
pub async fn upload_batch(
    client: &reqwest::Client,
    token: &str,
    data: &LedgerData,
    entries: &[&LedgerEntry],
    gold: &[&GoldPoint],
) -> Result<(), UploadError> {
    upload_batch_at(client, UPLOAD_URL, token, data, entries, gold).await
}

async fn upload_batch_at(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    data: &LedgerData,
    entries: &[&LedgerEntry],
    gold: &[&GoldPoint],
) -> Result<(), UploadError> {
    let res = with_client(client.post(url), data)
        .bearer_auth(token)
        .json(&serde_json::json!({ "entries": entries, "gold": gold }))
        .send()
        .await
        .map_err(|e| UploadError::unreachable(format!("request failed: {}", crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT))))?;
    if !res.status().is_success() {
        return Err(UploadError::from_status(res.status().as_u16()));
    }
    Ok(())
}

/// One upload pass: read every SavedVariables file under the configured WoW
/// install, diff against local state, and post what is new in server-sized
/// batches. Only batches the server actually accepted are marked sent, so a
/// failed one is retried on the next tick rather than lost.
///
/// Never returns an error: upload is a passenger on the price-sync tick and
/// must not be able to break it. An unpaired companion (empty token) is a
/// silent no-op that still reports whatever it uploaded in the past.
pub async fn upload_once(
    client: &reqwest::Client,
    token: &str,
    wow_retail_path: &Path,
    state_path: &Path,
    logger: &crate::logging::Logger,
) -> UploadStats {
    let mut state = UploadState::load_from(state_path);
    if token.trim().is_empty() {
        return state.stats().clone();
    }

    let before = state.stats().clone();
    let mut sent = 0usize;
    let mut failed = 0usize;
    let mut pending_after = 0u64;
    let mut last_error: Option<UploadError> = None;

    for file in crate::savedvars::saved_variables_paths(wow_retail_path) {
        let Ok(source) = std::fs::read_to_string(&file) else {
            continue;
        };
        let data = match crate::savedvars::parse_saved_variables(&source) {
            Ok(data) => data,
            Err(e) => {
                // A file we cannot parse is reported once and skipped; it must
                // never stop the loop or the other account's ledger.
                logger.error(&format!("could not read {}: {e}", file.display()));
                last_error = Some(UploadError {
                    kind: UploadFailure::Unreadable,
                    text: format!("could not read {}", file.display()),
                });
                continue;
            }
        };

        if !uploadable(&data) {
            logger.info(&format!(
                "{}: written by another game's client, not uploaded to retail",
                file.display()
            ));
            continue;
        }

        let (entries, gold) = pending(&data, &state);
        if !entries.is_empty() || !gold.is_empty() {
            // Gold rides along with the first batch; it is small and immutable.
            let mut gold_to_send: &[&GoldPoint] = &gold;
            let batches: Vec<&[&LedgerEntry]> = if entries.is_empty() {
                vec![&[]]
            } else {
                entries.chunks(MAX_BATCH).collect()
            };

            for batch in batches {
                match upload_batch(client, token, &data, batch, gold_to_send).await {
                    Ok(()) => {
                        state.remember_entries(batch);
                        state.remember_gold(gold_to_send);
                        sent += batch.len();
                        gold_to_send = &[];
                    }
                    Err(e) => {
                        failed += 1;
                        logger.error(&format!("ledger upload failed: {}", e.text));
                        last_error = Some(e);
                        break; // retry this file's remainder next tick
                    }
                }
            }
        }

        // Recount against the updated state so "queue empty" is a fact, not a
        // hope. `data` is already in memory, so this costs no I/O.
        let (still_entries, still_gold) = pending(&data, &state);
        pending_after += (still_entries.len() + still_gold.len()) as u64;
    }

    state.set_pending(pending_after);
    state.set_last_error(last_error);
    if sent > 0 {
        state.record_upload(sent as u64, crate::luafile::now_unix());
    }

    if sent > 0 || *state.stats() != before {
        if let Err(e) = state.save_to(state_path) {
            // The rows did land; only our note of it failed. Next tick re-sends
            // them and the server absorbs the duplicates.
            logger.error(&format!("could not persist upload state: {e}"));
        }
    }
    if sent > 0 {
        logger.info(&format!("uploaded {sent} ledger rows"));
    }
    if failed > 0 {
        logger.error(&format!(
            "{failed} ledger batches deferred to the next tick"
        ));
    }

    state.stats().clone()
}

/// Live observations ride the same passenger rule as the ledger upload:
/// logger-only reporting, never an error return, so a bad batch cannot turn
/// a good price sync red. An unpaired companion (empty token) or an
/// unconfigured realm is a silent no-op. Returns rows accepted this pass.
pub async fn upload_observations_once(
    client: &reqwest::Client,
    token: &str,
    region: &str,
    realm_slug: &str,
    wow_retail_path: &Path,
    state_path: &Path,
    logger: &crate::logging::Logger,
) -> usize {
    if token.trim().is_empty() || realm_slug.trim().is_empty() {
        return 0;
    }

    let mut state = UploadState::load_from(state_path);
    let mut accepted = 0usize;

    for file in crate::savedvars::saved_variables_paths(wow_retail_path) {
        let Ok(source) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(data) = crate::savedvars::parse_saved_variables(&source) else {
            continue;
        };

        if !uploadable(&data) {
            logger.info(&format!(
                "{}: written by another game's client, not uploaded to retail",
                file.display()
            ));
            continue;
        }

        let rows = pending_observations(&data, &state, region);

        let wrong_region = data
            .observations
            .iter()
            .filter(|o| o.region != region)
            .count();
        if wrong_region > 0 {
            logger.info(&format!(
                "live observations: {wrong_region} rows from another region dropped ({})",
                file.display()
            ));
        }

        for batch in rows.chunks(MAX_OBSERVATION_BATCH) {
            let body = serde_json::json!({
                "region": region,
                "realmSlug": realm_slug,
                "observations": batch,
            });
            let sent = with_client(client.post(LIVE_OBSERVATIONS_URL), &data)
                .bearer_auth(token)
                .json(&body)
                .send()
                .await;
            match sent {
                Ok(res) if res.status().is_success() => {
                    let keys: Vec<String> =
                        batch.iter().map(|o| observation_fingerprint(o)).collect();
                    state.remember(&keys);
                    accepted += batch.len();
                }
                Ok(res) => {
                    logger.error(&format!("live observations refused: {}", res.status()));
                    break; // retry this file's remainder next tick
                }
                Err(e) => {
                    logger.error(&format!("live observations failed: {}", crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT)));
                    break; // retry this file's remainder next tick
                }
            }
        }
    }

    // Persisted once at the end of the whole pass -- the same granularity
    // upload_once uses for the ledger leg, not per-batch: a mid-pass crash
    // just re-sends what never made it to disk, and the server absorbs the
    // duplicate idempotently on the fingerprint.
    if accepted > 0 {
        if let Err(e) = state.save_to(state_path) {
            logger.error(&format!("could not persist live observation state: {e}"));
        }
        logger.info(&format!("live observations sent: {accepted}"));
    }

    accepted
}

/// Item-name reports ride the same passenger rule as live observations:
/// logger-only, never an error return. Region-free — a name is a name.
pub async fn upload_item_names_once(
    client: &reqwest::Client,
    token: &str,
    wow_retail_path: &Path,
    state_path: &Path,
    logger: &crate::logging::Logger,
) -> usize {
    if token.trim().is_empty() {
        return 0;
    }
    let mut state = UploadState::load_from(state_path);
    let mut accepted = 0usize;
    for file in crate::savedvars::saved_variables_paths(wow_retail_path) {
        let Ok(source) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(data) = crate::savedvars::parse_saved_variables(&source) else {
            continue;
        };
        if !uploadable(&data) {
            logger.info(&format!(
                "{}: written by another game's client, not uploaded to retail",
                file.display()
            ));
            continue;
        }
        let rows = pending_item_names(&data, &state);
        for batch in rows.chunks(MAX_ITEM_NAME_BATCH) {
            let body = serde_json::json!({ "reports": batch });
            match with_client(client.post(ITEM_NAMES_URL), &data)
                .bearer_auth(token)
                .json(&body)
                .send()
                .await
            {
                Ok(res) if res.status().is_success() => {
                    let keys: Vec<String> =
                        batch.iter().map(|r| item_name_fingerprint(r)).collect();
                    state.remember(&keys);
                    accepted += batch.len();
                }
                Ok(res) => {
                    logger.error(&format!("item names refused: {}", res.status()));
                    break;
                }
                Err(e) => {
                    logger.error(&format!("item names failed: {}", crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT)));
                    break;
                }
            }
        }
    }
    if accepted > 0 {
        if let Err(e) = state.save_to(state_path) {
            logger.error(&format!("could not persist item name state: {e}"));
        }
        logger.info(&format!("item names sent: {accepted}"));
    }
    accepted
}

/// Owned lots ride the same passenger rule as live observations and item names:
/// logger-only, never an error return. An unpaired companion (empty token) is a silent
/// no-op. Returns rows accepted this pass.
pub async fn upload_owned_lots_once(
    client: &reqwest::Client,
    token: &str,
    region: &str,
    wow_retail_path: &Path,
    state_path: &Path,
    logger: &crate::logging::Logger,
) -> usize {
    if token.trim().is_empty() {
        return 0;
    }

    let mut state = UploadState::load_from(state_path);
    let mut accepted = 0usize;

    for file in crate::savedvars::saved_variables_paths(wow_retail_path) {
        let Ok(source) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(data) = crate::savedvars::parse_saved_variables(&source) else {
            continue;
        };

        if !uploadable(&data) {
            logger.info(&format!(
                "{}: written by another game's client, not uploaded to retail",
                file.display()
            ));
            continue;
        }

        let rows = pending_owned_lots(&data, &state, region);

        for batch in rows.chunks(MAX_OWNED_LOT_BATCH) {
            let body = serde_json::json!({ "region": region, "lots": batch });
            let sent = with_client(client.post(OWNED_LOTS_URL), &data)
                .bearer_auth(token)
                .json(&body)
                .send()
                .await;
            match sent {
                Ok(res) if res.status().is_success() => {
                    let keys: Vec<String> =
                        batch.iter().map(|l| owned_lot_fingerprint(l)).collect();
                    state.remember(&keys);
                    accepted += batch.len();
                }
                Ok(res) => {
                    logger.error(&format!("owned lots refused: {}", res.status()));
                    break; // retry this file's remainder next tick
                }
                Err(e) => {
                    logger.error(&format!("owned lots upload failed: {}", crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT)));
                    break; // retry this file's remainder next tick
                }
            }
        }
    }

    if accepted > 0 {
        if let Err(e) = state.save_to(state_path) {
            logger.error(&format!("could not persist owned lot state: {e}"));
        }
        logger.info(&format!("owned lots sent: {accepted}"));
    }

    accepted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::savedvars::{
        parse_saved_variables, ClientPassport, GoldPoint, LedgerData, LedgerEntry, LiveObservation,
        OwnedLot,
    };

    const REAL_FILE: &str = include_str!("../tests/fixtures/GoldCap.lua");

    fn entry(key: &str) -> LedgerEntry {
        LedgerEntry {
            key: key.into(),
            kind: "sale".into(),
            source: "mail".into(),
            item_id: None,
            item_name: Some("Ironclaw Ore".into()),
            qty: 20,
            total: 500_000,
            cut: 25_000,
            deposit: 1_000,
            pending: false,
            mv: None,
            at: 1_785_600_000,
            character: Some("Testchar-Dentarg".into()),
            region: Some("eu".into()),
            run_code: None,
            decision_version: None,
            decision_status: None,
            decision_reasons: None,
            stress_unit: None,
            expected_profit: None,
            recommended_quantity: None,
            source_at: None,
            faction: None,
        }
    }

    fn gold(at: i64) -> GoldPoint {
        GoldPoint {
            character: "Testchar-Dentarg".into(),
            region: Some("eu".into()),
            copper: 1,
            at,
            faction: None,
        }
    }

    fn observation(item_id: i64, scanned_at: i64) -> LiveObservation {
        LiveObservation {
            item_id,
            region: "eu".into(),
            scanned_at,
            min_unit: 1000,
            listings: None,
            total_qty: None,
            levels: None,
        }
    }

    fn name_report(item_id: i64, locale: &str, at: i64) -> ItemNameReport {
        ItemNameReport {
            item_id,
            name: "Tuskarr Jerky".into(),
            locale: locale.into(),
            at,
            quality: None,
            class_id: None,
            subclass_id: None,
            class_name: None,
            subclass_name: None,
            sell_price: None,
            item_level: None,
            required_level: None,
            stack_count: None,
            icon_file_id: None,
            bind_type: None,
            expansion_id: None,
        }
    }

    #[test]
    fn item_name_fingerprints_key_on_item_locale_and_time_with_their_own_prefix() {
        assert_eq!(
            item_name_fingerprint(&name_report(201421, "enUS", 5)),
            "name|201421|enUS|5"
        );
    }

    #[test]
    fn pending_item_names_drops_already_sent_rows() {
        let data = LedgerData {
            item_names: vec![name_report(1, "enUS", 5), name_report(2, "enUS", 5)],
            ..Default::default()
        };
        let mut state = UploadState::default();
        state.remember(&["name|1|enUS|5".to_string()]);
        let pending = pending_item_names(&data, &state);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].item_id, 2);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn item_name_batches_never_exceed_the_server_cap() {
        assert!(MAX_ITEM_NAME_BATCH <= 100);
    }

    #[tokio::test]
    async fn an_unpaired_item_name_pass_sends_nothing() {
        let dir =
            std::env::temp_dir().join(format!("goldcap-names-unpaired-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let client = reqwest::Client::new();
        let logger = crate::logging::Logger::new(&dir).unwrap();
        let sent = upload_item_names_once(
            &client,
            "",
            Path::new("/definitely/not/here"),
            &dir.join("uploaded.json"),
            &logger,
        )
        .await;
        assert_eq!(sent, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observation_fingerprints_key_on_item_and_scan_time_with_their_own_prefix() {
        let a = observation_fingerprint(&observation(42, 5000));
        assert_eq!(a, "live|42|5000");
        assert_ne!(a, observation_fingerprint(&observation(42, 5001)));
    }

    #[test]
    fn pending_observations_drops_already_sent_and_wrong_region_rows() {
        let mut state = UploadState::default();
        state.remember(&["live|42|5000".to_string()]);
        let data = LedgerData {
            observations: vec![
                observation(42, 5000), // already sent
                observation(7, 6000),  // fresh
                LiveObservation {
                    region: "us".into(),
                    ..observation(9, 6100)
                }, // wrong region
            ],
            ..Default::default()
        };
        let pending = pending_observations(&data, &state, "eu");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].item_id, 7);
    }

    #[test]
    fn observation_batches_never_exceed_the_server_cap() {
        let rows: Vec<LiveObservation> = (0..450).map(|i| observation(i, 5000 + i)).collect();
        let refs: Vec<&LiveObservation> = rows.iter().collect();
        let batches: Vec<_> = refs.chunks(MAX_OBSERVATION_BATCH).collect();
        assert!(batches.iter().all(|b| b.len() <= 200));
        assert_eq!(batches.len(), 3);
    }

    #[tokio::test]
    async fn an_unpaired_observation_pass_sends_nothing() {
        let dir = std::env::temp_dir().join(format!("goldcap-liveobs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let client = reqwest::Client::new();
        let logger = crate::logging::Logger::new(&dir).unwrap();
        let sent = upload_observations_once(
            &client,
            "  ",
            "eu",
            "dentarg",
            std::path::Path::new("/nonexistent"),
            &dir.join("uploaded.json"),
            &logger,
        )
        .await;
        assert_eq!(sent, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn owned_lot(auction_id: i64, seen_at: i64, cancelled_at: Option<i64>) -> OwnedLot {
        OwnedLot {
            auction_id,
            item_id: 190316,
            is_commodity: true,
            quantity: 20,
            unit_price: 921200,
            expires_at: None,
            character: "Aiyana-Dentarg".into(),
            region: "eu".into(),
            seen_at,
            cancelled_at,
            rivals: None,
        }
    }

    #[test]
    fn owned_lot_fingerprint_changes_on_seen_at_and_cancelled_at() {
        let a = owned_lot_fingerprint(&owned_lot(1, 1000, None));
        assert_eq!(a, "owned|1|1000|0");
        assert_ne!(a, owned_lot_fingerprint(&owned_lot(1, 1100, None)));
        assert_ne!(a, owned_lot_fingerprint(&owned_lot(1, 1000, Some(1050))));
    }

    #[test]
    fn a_retail_lot_sends_no_rival_facts_and_keeps_its_print() {
        let lot = OwnedLot {
            rivals: Some(crate::savedvars::LotRivals { at: 1001, unit: Some(90), ahead: 1, tied: 2 }),
            ..owned_lot(1, 1000, None)
        };
        let json = serde_json::to_value(&lot).unwrap();
        for key in ["rivalAt", "rivalUnit", "rivalAhead", "rivalTied", "rivals"] {
            assert!(json.get(key).is_none(), "{key}");
        }
        assert_eq!(owned_lot_fingerprint(&lot), "owned|1|1000|0");
    }

    #[test]
    fn pending_owned_lots_drops_already_sent_and_wrong_region_rows() {
        let mut state = UploadState::default();
        state.remember(&["owned|1|1000|0".to_string()]);
        let data = LedgerData {
            owned_lots: vec![
                owned_lot(1, 1000, None), // already sent
                owned_lot(2, 1100, None), // fresh
                OwnedLot {
                    region: "us".into(),
                    ..owned_lot(3, 1200, None)
                }, // wrong region
            ],
            ..Default::default()
        };
        let pending = pending_owned_lots(&data, &state, "eu");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].auction_id, 2);
    }

    #[test]
    fn pending_owned_lots_dedupes_by_auction_id_keeping_the_newest_seen_at() {
        let state = UploadState::default();
        let data = LedgerData {
            owned_lots: vec![
                OwnedLot {
                    character: "Alice-Kazzak".into(),
                    ..owned_lot(1, 1000, None)
                },
                OwnedLot {
                    character: "Bob-Kazzak".into(),
                    unit_price: 999,
                    ..owned_lot(1, 2000, None)
                },
            ],
            ..Default::default()
        };
        let pending = pending_owned_lots(&data, &state, "eu");
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0].seen_at, 2000,
            "the newer seen_at row wins the collision"
        );
        assert_eq!(pending[0].unit_price, 999);
    }

    #[test]
    fn owned_lot_batches_never_exceed_the_server_cap() {
        let rows: Vec<OwnedLot> = (0..900).map(|i| owned_lot(i, 1000 + i, None)).collect();
        let refs: Vec<&OwnedLot> = rows.iter().collect();
        let batches: Vec<_> = refs.chunks(MAX_OWNED_LOT_BATCH).collect();
        assert!(batches.iter().all(|b| b.len() <= 500));
        assert_eq!(batches.len(), 2);
    }

    #[tokio::test]
    async fn an_unpaired_owned_lot_pass_sends_nothing() {
        let dir = std::env::temp_dir().join(format!("goldcap-ownedlots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let client = reqwest::Client::new();
        let logger = crate::logging::Logger::new(&dir).unwrap();
        let sent = upload_owned_lots_once(
            &client,
            "",
            "eu",
            Path::new("/definitely/not/here"),
            &dir.join("uploaded.json"),
            &logger,
        )
        .await;
        assert_eq!(sent, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn everything_is_pending_on_a_first_run() {
        let data = LedgerData {
            entries: vec![entry("a"), entry("b")],
            gold: vec![gold(1)],
            observations: vec![],
            item_names: vec![],
            owned_lots: vec![],
            client: None,
        };
        let (entries, points) = pending(&data, &UploadState::default());
        assert_eq!(entries.len(), 2);
        assert_eq!(points.len(), 1);
    }

    #[test]
    fn a_real_file_is_entirely_pending_the_first_time() {
        let data = parse_saved_variables(REAL_FILE).unwrap();
        let (entries, points) = pending(&data, &UploadState::default());
        assert_eq!(entries.len(), 2);
        assert_eq!(points.len(), 5);
    }

    #[test]
    fn a_real_file_re_read_after_upload_sends_nothing() {
        // The sync loop re-reads the same file every tick; a second pass must
        // be silent or the server would take the whole ledger every 30 minutes.
        let data = parse_saved_variables(REAL_FILE).unwrap();
        let mut state = UploadState::default();
        {
            let (entries, points) = pending(&data, &state);
            state.remember_entries(&entries);
            state.remember_gold(&points);
        }
        let (entries, points) = pending(&data, &state);
        assert!(entries.is_empty());
        assert!(points.is_empty());
    }

    #[test]
    fn already_uploaded_entries_are_skipped() {
        let mut state = UploadState::default();
        state.remember_entries(&[&entry("a")]);
        let data = LedgerData {
            entries: vec![entry("a"), entry("b")],
            gold: vec![],
            observations: vec![],
            item_names: vec![],
            owned_lots: vec![],
            client: None,
        };
        let (entries, _) = pending(&data, &state);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].key, "b");
    }

    #[test]
    fn a_matured_sale_pending_row_is_sent_again_under_the_same_key() {
        // The maturation deliberately keeps the key, so fingerprinting on the
        // key alone would strand it as pending forever. The server's upsert is
        // what makes the resend correct; this is what makes it happen at all.
        let mut state = UploadState::default();
        let mut still_pending = entry("a");
        still_pending.pending = true;
        still_pending.total = 0;
        state.remember_entries(&[&still_pending]);

        let data = LedgerData {
            entries: vec![entry("a")], // pending=false, total=500_000
            gold: vec![],
            observations: vec![],
            item_names: vec![],
            owned_lots: vec![],
            client: None,
        };
        let (entries, _) = pending(&data, &state);
        assert_eq!(
            entries.len(),
            1,
            "a row whose contents changed must be re-sent"
        );
    }

    #[test]
    fn a_row_whose_region_was_repaired_is_sent_again_under_the_same_key() {
        // The addon rewrites the region of rows it stamped from the imported
        // snapshot instead of from the client (Core/Ledger.lua's
        // RepairCharacterRegions). Key and money are untouched by that repair,
        // so leaving region out of the fingerprint stranded the correction on
        // the player's disk while the website kept pairing FIFO lots against a
        // market the sale never happened in.
        let mut state = UploadState::default();
        let mut mislabelled = entry("a");
        mislabelled.region = Some("kr".into());
        state.remember_entries(&[&mislabelled]);

        let data = LedgerData {
            entries: vec![entry("a")], // region repaired back to eu
            gold: vec![],
            observations: vec![],
            item_names: vec![],
            owned_lots: vec![],
            client: None,
        };
        let (entries, _) = pending(&data, &state);
        assert_eq!(entries.len(), 1, "a repaired region must reach the server");
    }

    #[test]
    fn gold_points_dedupe_on_character_and_timestamp() {
        let mut state = UploadState::default();
        state.remember_gold(&[&gold(1)]);
        let data = LedgerData {
            entries: vec![],
            gold: vec![gold(1), gold(2)],
            observations: vec![],
            item_names: vec![],
            owned_lots: vec![],
            client: None,
        };
        let (_, points) = pending(&data, &state);
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].at, 2);
    }

    #[test]
    fn state_round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("goldcap-upload-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(STATE_FILE_NAME);

        let mut state = UploadState::default();
        state.remember(&["a".to_string(), "b".to_string()]);
        state.save_to(&path).unwrap();

        let loaded = UploadState::load_from(&path);
        assert!(loaded.contains("a"));
        assert!(loaded.contains("b"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_state_file_is_an_empty_state_not_an_error() {
        // Losing this file must degrade to "re-upload everything", which the
        // server absorbs idempotently — never to a crash or a stuck sync.
        let state = UploadState::load_from(Path::new("/definitely/not/here.json"));
        assert!(state.is_empty());
    }

    #[test]
    fn a_corrupt_state_file_is_an_empty_state_not_an_error() {
        let dir = std::env::temp_dir().join(format!("goldcap-upload-junk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(STATE_FILE_NAME);
        std::fs::write(&path, "{not json").unwrap();

        assert!(UploadState::load_from(&path).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_is_capped_so_it_cannot_grow_without_bound() {
        let mut state = UploadState::default();
        let keys: Vec<String> = (0..UploadState::MAX_KEYS + 100)
            .map(|i| i.to_string())
            .collect();
        state.remember(&keys);
        assert!(state.len() <= UploadState::MAX_KEYS);
    }

    #[test]
    fn batches_never_exceed_the_server_cap() {
        let data = LedgerData {
            entries: (0..1200).map(|i| entry(&i.to_string())).collect(),
            gold: vec![],
            observations: vec![],
            item_names: vec![],
            owned_lots: vec![],
            client: None,
        };
        let (entries, _) = pending(&data, &UploadState::default());
        let batches: Vec<_> = entries.chunks(MAX_BATCH).collect();
        assert!(batches.iter().all(|b| b.len() <= MAX_BATCH));
        assert_eq!(batches.iter().map(|b| b.len()).sum::<usize>(), 1200);
    }

    #[test]
    fn the_old_bare_array_state_file_still_loads() {
        // v1.0.0 wrote a bare JSON array of keys. Failing to read it would
        // re-upload the user's entire ledger on first launch of this build.
        let dir =
            std::env::temp_dir().join(format!("goldcap-upload-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(STATE_FILE_NAME);
        std::fs::write(&path, r#"["a","b"]"#).unwrap();

        let state = UploadState::load_from(&path);
        assert!(state.contains("a"));
        assert!(state.contains("b"));
        assert_eq!(
            state.stats().total_sent,
            0,
            "the old format carried no counters"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_single_element_legacy_array_still_round_trips_its_key() {
        // The specific case the old try-object-first guard only got right by
        // luck: PersistedState's field 0 is `keys: HashSet<String>`, and a
        // bare string element can never satisfy that type, so the object
        // parse happened to fail and fall through. The leading-byte branch
        // gets this right on purpose instead.
        let dir =
            std::env::temp_dir().join(format!("goldcap-upload-legacy-one-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(STATE_FILE_NAME);
        std::fs::write(&path, r#"["a"]"#).unwrap();

        let state = UploadState::load_from(&path);
        assert!(state.contains("a"));
        assert_eq!(state.len(), 1);
        assert_eq!(
            state.stats().total_sent,
            0,
            "the old format carried no counters"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stats_round_trip_through_disk_alongside_the_keys() {
        let dir = std::env::temp_dir().join(format!("goldcap-upload-stats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(STATE_FILE_NAME);

        let mut state = UploadState::default();
        state.remember(&["a".to_string()]);
        state.record_upload(7, 1_785_600_000);
        state.set_pending(3);
        state.save_to(&path).unwrap();

        let loaded = UploadState::load_from(&path);
        assert!(loaded.contains("a"));
        assert_eq!(loaded.stats().total_sent, 7);
        assert_eq!(loaded.stats().last_upload_at, Some(1_785_600_000));
        assert_eq!(loaded.stats().pending, 3);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_refused_pairing_a_missed_site_and_any_other_answer_are_told_apart() {
        assert_eq!(UploadError::from_status(401).kind, UploadFailure::Unauthorized);
        for code in [429, 500, 502, 503] {
            assert_eq!(UploadError::from_status(code).kind, UploadFailure::Unreachable, "{code}");
        }
        for code in [400, 403, 404, 409, 413] {
            assert_eq!(UploadError::from_status(code).kind, UploadFailure::Refused, "{code}");
        }
        assert_eq!(UploadError::from_status(401).text, "goldcap.gg answered 401");
    }

    #[tokio::test]
    async fn a_batch_the_site_refuses_with_401_says_unauthorized_and_a_dead_port_says_unreachable() {
        let client = crate::sync::build_client();
        let data = LedgerData::default();
        let (base, _seen) = crate::forever::tests::serve_once(crate::forever::tests::answer(
            "401 Unauthorized",
            r#"{"error":"unauthorized"}"#,
        ));
        let refused = upload_batch_at(&client, &format!("{base}/v1/ledger/upload"), "tok", &data, &[], &[]).await;
        assert_eq!(refused.unwrap_err().kind, UploadFailure::Unauthorized);

        let down = upload_batch_at(&client, "http://127.0.0.1:9/v1/ledger/upload", "tok", &data, &[], &[]).await;
        let down = down.unwrap_err();
        assert_eq!(down.kind, UploadFailure::Unreachable);
        assert!(down.text.starts_with("request failed: could not connect"), "{}", down.text);
    }

    #[test]
    fn the_failure_kind_is_saved_with_the_error_and_cleared_with_it() {
        let dir = std::env::temp_dir().join(format!("goldcap-upload-kind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(STATE_FILE_NAME);
        let mut state = UploadState::default();
        state.set_last_error(Some(UploadError::from_status(401)));
        state.save_to(&path).unwrap();
        let back = UploadState::load_from(&path);
        assert_eq!(back.stats().last_error_kind, Some(UploadFailure::Unauthorized));
        assert_eq!(back.stats().last_error.as_deref(), Some("goldcap.gg answered 401"));

        let mut state = back;
        state.set_last_error(None);
        assert_eq!(state.stats().last_error_kind, None);
        assert_eq!(state.stats().last_error, None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_error_saved_before_kinds_existed_still_gets_one() {
        let dir = std::env::temp_dir().join(format!("goldcap-upload-legacy-kind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(STATE_FILE_NAME);
        for (text, kind) in [
            ("unexpected status 401 Unauthorized", UploadFailure::Unauthorized),
            ("request failed: timed out after 20 s", UploadFailure::Unreachable),
            ("could not read /x/GoldCap.lua", UploadFailure::Unreadable),
            ("unexpected status 400 Bad Request", UploadFailure::Refused),
        ] {
            std::fs::write(&path, serde_json::json!({ "keys": [], "lastError": text }).to_string()).unwrap();
            assert_eq!(UploadState::load_from(&path).stats().last_error_kind, Some(kind), "{text}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn recorded_uploads_accumulate_across_passes() {
        let mut state = UploadState::default();
        state.record_upload(5, 100);
        state.record_upload(3, 200);
        assert_eq!(state.stats().total_sent, 8);
        assert_eq!(state.stats().last_upload_at, Some(200));
    }

    #[tokio::test]
    async fn an_unpaired_pass_returns_the_stored_stats_untouched() {
        let dir =
            std::env::temp_dir().join(format!("goldcap-upload-unpaired-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(STATE_FILE_NAME);
        let mut state = UploadState::default();
        state.record_upload(42, 1_785_600_000);
        state.save_to(&path).unwrap();

        let logger = crate::logging::Logger::new(&dir).unwrap();
        let client = crate::sync::build_client();
        let stats = upload_once(
            &client,
            "",
            Path::new("/definitely/not/here"),
            &path,
            &logger,
        )
        .await;

        assert_eq!(
            stats.total_sent, 42,
            "an unpaired companion still shows its history"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    fn data_with(client: Option<ClientPassport>) -> LedgerData {
        LedgerData {
            client,
            ..LedgerData::default()
        }
    }

    #[test]
    fn files_without_a_passport_and_retail_files_are_uploadable() {
        assert!(uploadable(&data_with(None)));
        assert!(uploadable(&data_with(Some(ClientPassport {
            interface: 120100,
            build: "12.1.0.69933".into(),
            region_id: None,
        }))));
    }

    #[test]
    fn a_forever_file_is_not_uploaded_to_retail() {
        assert!(!uploadable(&data_with(Some(ClientPassport {
            interface: 16001,
            build: "1.60.1.69977".into(),
            region_id: None,
        }))));
    }

    #[test]
    fn the_passport_rides_as_a_header_and_its_absence_sends_none() {
        let client = reqwest::Client::new();
        let with = with_client(
            client.post(LIVE_OBSERVATIONS_URL),
            &data_with(Some(ClientPassport {
                interface: 120100,
                build: "12.1.0.69933".into(),
                region_id: None,
            })),
        )
        .build()
        .unwrap();
        assert_eq!(
            with.headers().get(CLIENT_HEADER).unwrap(),
            "120100/12.1.0.69933"
        );

        let without = with_client(client.post(LIVE_OBSERVATIONS_URL), &data_with(None))
            .build()
            .unwrap();
        assert!(without.headers().get(CLIENT_HEADER).is_none());
    }
}
