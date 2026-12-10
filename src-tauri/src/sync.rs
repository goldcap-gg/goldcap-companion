//! The sync loop: fetch the per-realm GCS1 import string from the public
//! GoldCap API on an interval (plus an on-demand "sync now" trigger), and
//! write it into the WoW addon folder. Errors are logged and reflected in
//! `SyncStatus` — the loop itself never stops on a failed tick.

use crate::config::Config;
use crate::logging::Logger;
use crate::luafile;
use std::fmt;
use std::path::Path;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use tokio::sync::{mpsc, watch};

const IMPORT_STRING_URL: &str = "https://api.goldcap.gg/v1/addon/import-string";

/// What a Retail tick cannot start without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// No Retail folder is set.
    Folder,
    /// No realm: none is pinned, and in auto mode the game has no realm folder to follow (or the
    /// one it names could not be resolved).
    Realm,
}

#[derive(Debug)]
pub enum SyncError {
    NotSetUp(Missing),
    Request(String),
    BadStatus(u16),
    InvalidBody,
    Write(String),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::NotSetUp(Missing::Folder) => write!(f, "no Retail folder is set"),
            SyncError::NotSetUp(Missing::Realm) => write!(f, "no realm to fetch"),
            SyncError::Request(msg) => write!(f, "{msg}"),
            SyncError::BadStatus(code) => write!(f, "goldcap.gg answered {code}"),
            SyncError::InvalidBody => write!(f, "goldcap.gg sent something that is not a price list"),
            SyncError::Write(msg) => write!(f, "could not write the addon's price file: {msg}"),
        }
    }
}

/// Which leg of the pipeline a `SyncError` belongs to, and why: the Status screen
/// attributes a broken tick to exactly one of its three stage rows, a write failure and a
/// fetch failure are different rows, and the words for a site that cannot be reached differ
/// from the words for one that answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncErrorStage {
    /// The tick never asked goldcap.gg: this is missing.
    Setup(Missing),
    /// goldcap.gg could not be reached, or answered 5xx or 429.
    Unreachable,
    /// goldcap.gg answered, but not with prices: a 404 (no such realm, no data yet), another
    /// 4xx, or a body that was not a GCS1 import string.
    Prices,
    /// The fetch succeeded; writing the result into the addon folder failed.
    Addon,
}

impl SyncError {
    /// Worth trying again within minutes rather than after a whole interval: the site was
    /// not reached, or it was briefly unwell.
    pub fn is_transient(&self) -> bool {
        match self {
            SyncError::Request(_) => true,
            SyncError::BadStatus(code) => *code >= 500 || *code == 429,
            SyncError::NotSetUp(_) | SyncError::InvalidBody | SyncError::Write(_) => false,
        }
    }

    pub fn stage(&self) -> SyncErrorStage {
        match self {
            SyncError::NotSetUp(missing) => SyncErrorStage::Setup(*missing),
            SyncError::Write(_) => SyncErrorStage::Addon,
            SyncError::Request(_) => SyncErrorStage::Unreachable,
            SyncError::BadStatus(_) if self.is_transient() => SyncErrorStage::Unreachable,
            SyncError::BadStatus(_) | SyncError::InvalidBody => SyncErrorStage::Prices,
        }
    }
}

/// Shared, tray-readable snapshot of the last sync attempt.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SyncStatus {
    pub last_success_at: Option<SystemTime>,
    pub last_success_realm: Option<String>,
    /// The realm's own name for `last_success_realm`: the realm folder the game logged into
    /// (auto mode), or the name goldcap.gg lists for the pinned slug. `None` while neither is
    /// known; the slug is never turned into a name by guessing.
    pub realm_name: Option<String>,
    pub last_error: Option<String>,
    /// Which stage `last_error` belongs to. `None` whenever `last_error` is
    /// — the two are only ever set together, by the same tick.
    pub last_error_stage: Option<SyncErrorStage>,
    /// When a tick last ran, successful or not. Distinct from
    /// `last_success_at`: a run of failures must not look like silence.
    pub last_attempt_at: Option<SystemTime>,
    /// A tick is in flight. Drives the pulsing "Syncing…" state in the UI.
    pub syncing: bool,
    /// When the interval timer will next fire. Republished whenever the
    /// interval changes so the countdown never reflects a stale setting.
    pub next_tick_at: Option<SystemTime>,
    /// The last tick failed in a way that a short wait can fix (the connection, a 5xx, a 429),
    /// as opposed to one that would answer the same again (a 404, a bad body, a write error).
    /// Drives the early retry in the loop.
    pub retry_soon: bool,
    pub upload: crate::upload::UploadStats,
    /// The whole-market payload written with the last successful tick: how many items
    /// it carried and its snapshot time. `None` when none was written.
    pub region: Option<crate::region::RegionSummary>,
    /// Auto realm mode only: the region the player's own files say they play on, when it is not
    /// the saved one (`realm_region::hint`). The Status screen offers the switch; nothing
    /// switches by itself.
    pub region_hint: Option<crate::config::Region>,
}

/// Publishes the next scheduled tick. Free function rather than a method so
/// the loop can call it while holding nothing else.
pub fn schedule_next_tick(status: &Arc<Mutex<SyncStatus>>, at: SystemTime) {
    let mut s = status.lock().unwrap_or_else(|p| p.into_inner());
    s.next_tick_at = Some(at);
}

fn set_syncing(status: &Arc<Mutex<SyncStatus>>, syncing: bool) {
    let mut s = status.lock().unwrap_or_else(|p| p.into_inner());
    s.syncing = syncing;
    if syncing {
        s.last_attempt_at = Some(SystemTime::now());
    }
}


/// Total time the shared client gives a request that does not set its own limit.
pub(crate) const CLIENT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the shared client waits to open a connection: a dead network fails in this
/// long, not in the request's whole time budget.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The import string's total time, the same as the region and Forever legs get: the site
/// can take tens of seconds to build a realm's string after an ingest tick.
pub(crate) const IMPORT_TIMEOUT: Duration = Duration::from_secs(60);
/// Waits before the first and the second retry of the import string. Two entries = at most
/// two retries, three attempts in all (a timeout allows only one of them, see `retry_delay`).
const RETRY_BACKOFF: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];
/// A server's `Retry-After` is honoured up to this long.
const RETRY_AFTER_CAP: Duration = Duration::from_secs(30);

pub fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(CLIENT_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .user_agent(concat!("goldcap-companion/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("reqwest client with only timeouts/user-agent set should always build")
}

/// What to show for a failed request. `reqwest`'s own text for a request error drops the
/// cause, so a timeout, a DNS failure, a refused connection and a TLS error all read
/// "error sending request for url (...)". `limit` is the total time the request was given
/// (the message names it when that ran out).
pub(crate) fn describe_err(e: &reqwest::Error, limit: Duration) -> String {
    if e.is_connect() {
        let cause = if e.is_timeout() {
            format!("timed out after {} s", CONNECT_TIMEOUT.as_secs())
        } else {
            source_chain(e)
        };
        return format!("could not connect: {cause}");
    }
    if e.is_timeout() {
        return format!("timed out after {} s", limit.as_secs());
    }
    let mut own = e.to_string();
    if let Some(url) = e.url() {
        // The address is in the log line's context already; it only makes the text long.
        own = own.replace(&format!(" for url ({url})"), "");
    }
    let chain = source_chain(e);
    if chain.is_empty() {
        own
    } else {
        format!("{own}: {chain}")
    }
}

/// The messages of `e`'s `source()` chain (not `e` itself) joined by ": ", each one only
/// when the one before did not already say it.
fn source_chain(e: &dyn std::error::Error) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut next = e.source();
    while let Some(err) = next {
        let text = err.to_string();
        if !parts.last().is_some_and(|p| p.contains(&text)) {
            parts.push(text);
        }
        next = err.source();
    }
    parts.join(": ")
}

/// What went wrong with one attempt, as far as the retry policy cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    /// The connection could not be opened (refused, unreachable, DNS, TLS, or the
    /// connect timeout). Fails fast, in at most `CONNECT_TIMEOUT`.
    Connect,
    /// The connection was made but the answer did not come in the request's whole time
    /// budget. Each one costs a full budget, so it is retried less than the rest.
    Timeout,
    Status { code: u16, retry_after: Option<Duration> },
}

/// How long to wait before the next attempt, or `None` to give up. `retries_done` is how
/// many retries have already been made; `timed_out_at` is what `retries_done` was when
/// the first attempt timed out, counting the attempt being judged (`None`: none has).
///
/// A failed connection, a 5xx and a 429 are worth two retries; every other status --
/// notably the API's 404 `realm_not_found` / `no_data` -- would answer the same again.
/// A timeout is worth only ONE retry, however the attempts before and after it went: once
/// any attempt has timed out, the retry after it is the last (a site slow enough to time
/// out once rarely recovers within seconds, and each further wait of a whole budget would
/// hold up the Forever leg and config changes queued behind this tick).
fn retry_delay(
    backoff: &[Duration],
    retries_done: usize,
    timed_out_at: Option<usize>,
    failure: Failure,
) -> Option<Duration> {
    if timed_out_at.is_some_and(|at| retries_done > at) {
        return None;
    }
    let base = *backoff.get(retries_done)?;
    match failure {
        Failure::Connect | Failure::Timeout => Some(base),
        Failure::Status { code, retry_after } if code >= 500 || code == 429 => {
            Some(retry_after.map_or(base, |d| d.min(RETRY_AFTER_CAP)))
        }
        Failure::Status { .. } => None,
    }
}

/// Fetches the import string for `region`/`realm`. Only a 2xx response
/// whose body starts with the GCS1 magic prefix counts as success — a
/// non-200 (including the API's own `realm_not_found`/`no_data` 404 bodies)
/// or an unexpected body is a `SyncError`, never written to disk.
///
/// A slow or briefly failing site is retried: up to two more attempts, after 3 s and
/// then 10 s, on a failed connection, a 5xx or a 429 (a `Retry-After` in seconds replaces
/// the wait, up to 30 s) -- but only one more attempt once any attempt has timed out.
///
/// Worst case, by what the site does:
/// - a site that only times out: 60 + 3 + 60 = 123 s (two attempts);
/// - a dead connection: 3 x 10 (connect timeout) + 3 + 10 = 43 s;
/// - a site that answers 5xx / 429 just under the limit each time, and never times out:
///   3 x 60 + 3 + 10 = 193 s, or 3 x 60 + 30 + 30 = 240 s with the longest `Retry-After`
///   (a fast 5xx costs nothing; the slow ones are the unusual case);
/// - the worst mix, two slow 5xx / 429 answers with the longest `Retry-After` and then a
///   timeout: 60 + 30 + 60 + 30 + 60 = 240 s, the same bound -- a timeout never adds a
///   fourth attempt.
pub async fn fetch_import_string(
    client: &reqwest::Client,
    region: &str,
    realm: &str,
) -> Result<String, SyncError> {
    fetch_import_string_at(client, IMPORT_STRING_URL, region, realm, IMPORT_TIMEOUT, &RETRY_BACKOFF)
        .await
}

async fn fetch_import_string_at(
    client: &reqwest::Client,
    url: &str,
    region: &str,
    realm: &str,
    timeout: Duration,
    backoff: &[Duration],
) -> Result<String, SyncError> {
    let mut retries = 0;
    let mut timed_out_at = None;
    loop {
        let (err, failure) =
            match attempt_import_string(client, url, region, realm, timeout).await {
                Ok(body) => return Ok(body),
                Err(failed) => failed,
            };
        if failure == Some(Failure::Timeout) {
            timed_out_at.get_or_insert(retries);
        }
        match failure.and_then(|f| retry_delay(backoff, retries, timed_out_at, f)) {
            Some(wait) => {
                tokio::time::sleep(wait).await;
                retries += 1;
            }
            None => {
                return Err(match err {
                    SyncError::Request(msg) if retries > 0 => {
                        SyncError::Request(format!("{msg} (tried {} times)", retries + 1))
                    }
                    other => other,
                })
            }
        }
    }
}

/// One request and its body read. The `Failure` is set for the errors the retry policy may
/// look at; `None` means this is not something a retry can change.
async fn attempt_import_string(
    client: &reqwest::Client,
    url: &str,
    region: &str,
    realm: &str,
    timeout: Duration,
) -> Result<String, (SyncError, Option<Failure>)> {
    let request_failed = |e: reqwest::Error| {
        // A connect timeout is a failed connection (10 s), not a slow answer (a whole budget).
        let failure = if e.is_connect() {
            Some(Failure::Connect)
        } else if e.is_timeout() {
            Some(Failure::Timeout)
        } else {
            None
        };
        (SyncError::Request(describe_err(&e, timeout)), failure)
    };

    let resp = client
        .get(url)
        .query(&[("region", region), ("realm", realm)])
        .timeout(timeout)
        .send()
        .await
        .map_err(request_failed)?;

    let status = resp.status();
    if !status.is_success() {
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let code = status.as_u16();
        return Err((SyncError::BadStatus(code), Some(Failure::Status { code, retry_after })));
    }

    let body = resp.text().await.map_err(request_failed)?;
    if !luafile::is_valid_gcs1_body(&body) {
        return Err((SyncError::InvalidBody, None));
    }
    Ok(body)
}

/// Writes a freshly fetched import string -- and the region payload, when there is
/// one to write -- into `{wow_retail_path}/Interface/AddOns/GoldCap_AppData/`. The lots
/// mailed between the install's WoW accounts ride every such write, read from its own retail
/// saves only; reading them never fails the prices. So do the account's open purchase lots
/// (`open_lots::kept`), retail's only.
pub fn apply_import_string(
    wow_retail_path: &Path,
    import_string: &str,
    region_string: Option<&str>,
    open_lots: &[crate::open_lots::OpenLot],
) -> Result<(), SyncError> {
    let dir = luafile::addon_dir(wow_retail_path);
    luafile::ensure_toc(&dir).map_err(|e| SyncError::Write(e.to_string()))?;
    let transfers = crate::savedvars::unclaimed_transfers(
        &crate::savedvars::saved_variables_paths(wow_retail_path),
        crate::savedvars::is_retail_file,
    );
    luafile::write_app_data_lua(&dir, import_string, region_string, &transfers, open_lots, luafile::now_unix())
        .map_err(|e| SyncError::Write(e.to_string()))
}

/// Writes a good import string with the region leg's result (`region::refresh`) beside
/// it: a body and its summary as one pair, or neither. The summary comes back only when
/// the file was written: the Status screen must not claim market items that never
/// reached the addon.
pub fn write_prices(
    wow_retail_path: &Path,
    import_string: &str,
    region: Option<(String, crate::region::RegionSummary)>,
    open_lots: &[crate::open_lots::OpenLot],
) -> Result<Option<crate::region::RegionSummary>, SyncError> {
    let region_body = region.as_ref().map(|(body, _)| body.as_str());
    apply_import_string(wow_retail_path, import_string, region_body, open_lots)?;
    Ok(region.map(|(_, summary)| summary))
}

/// The import string of the last retail price write, for a write of the open lots alone.
fn last_import() -> &'static Mutex<Option<String>> {
    static LAST: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(None))
}

/// An import string and the region body beside it, as `AppData.lua` carries them.
type Prices = Option<(String, Option<String>)>;

/// Retail's open-lots leg (`open_lots::refresh`): when the lots to write changed, `AppData.lua` is
/// written again with `prices` (the import string and region body it last carried, asked only
/// then), so a tick whose prices failed still delivers them. Without prices since the app started
/// nothing is written: the next price write carries the lots. Returns whether it wrote.
pub async fn write_open_lots(
    client: &reqwest::Client,
    base: &str,
    wow_retail_path: &Path,
    token: &str,
    prices: impl FnOnce() -> Prices,
    logger: &Logger,
) -> Result<bool, SyncError> {
    let install = wow_retail_path.to_string_lossy();
    let game = crate::open_lots::Game::Retail;
    if !crate::open_lots::refresh(client, base, game, &install, token, logger).await.changed {
        return Ok(false);
    }
    let Some((import_string, region_string)) = prices() else {
        logger.info("open lots retail: written with the next prices");
        return Ok(false);
    };
    let lots = crate::open_lots::kept(&install, token);
    apply_import_string(wow_retail_path, &import_string, region_string.as_deref(), &lots)?;
    Ok(true)
}

/// Realm display name -> connected-realm slug, remembered for the process's
/// lifetime. Auto-follow re-reads the game's folders every tick, but the name
/// it finds almost never changes, and resolving it is a network call.
fn slug_cache() -> &'static Mutex<HashMap<(String, String, String), String>> {
    static CACHE: OnceLock<Mutex<HashMap<(String, String, String), String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub const API_BASE: &str = "https://api.goldcap.gg";

/// Resolve a realm display name (any locale, member or leader name) to the
/// connected-realm slug the API expects. Shared with the `resolve_realm`
/// command so the picker and the sync loop can never disagree.
pub async fn resolve_realm_slug(
    client: &reqwest::Client,
    region: &str,
    name: &str,
) -> Result<String, String> {
    resolve_realm_at(client, API_BASE, region, name)
        .await?
        .ok_or_else(|| format!("realm \"{name}\" not found on {region}"))
}

/// `resolve_realm_slug` against `base`, with "this region has no such realm" (a 404) kept
/// apart from "could not tell" (any other failure): only the first is an answer.
pub async fn resolve_realm_at(
    client: &reqwest::Client,
    base: &str,
    region: &str,
    name: &str,
) -> Result<Option<String>, String> {
    let key = (base.to_string(), region.to_string(), name.to_ascii_lowercase());
    if let Some(hit) = slug_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .cloned()
    {
        return Ok(Some(hit));
    }

    #[derive(serde::Deserialize)]
    struct Resolved {
        slug: String,
    }
    let resp = client
        .get(format!("{base}/v1/addon/resolve-realm"))
        .query(&[("region", region), ("name", name)])
        .send()
        .await
        .map_err(|e| describe_err(&e, CLIENT_TIMEOUT))?;
    let slug = match resp.status().as_u16() {
        200 => resp
            .json::<Resolved>()
            .await
            .map_err(|e| describe_err(&e, CLIENT_TIMEOUT))?
            .slug,
        404 => return Ok(None),
        code => return Err(format!("goldcap.gg answered {code}")),
    };
    slug_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, slug.clone());
    Ok(Some(slug))
}

/// Realm names by slug, per (API base, region), for the life of the process: the pinned realm's
/// own name, for the Status screen. Filled once per region from `/v1/addon/realms`; a failed
/// fetch is not remembered, so the next tick asks again.
type RealmNames = HashMap<(String, String), HashMap<String, String>>;

fn realm_names_cache() -> &'static Mutex<RealmNames> {
    static CACHE: OnceLock<Mutex<RealmNames>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The name goldcap.gg lists for `slug` in `region`, or `None` when the list cannot be had or
/// does not carry it.
pub async fn realm_name_at(client: &reqwest::Client, base: &str, region: &str, slug: &str) -> Option<String> {
    let key = (base.to_string(), region.to_string());
    if let Some(names) = realm_names_cache().lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return names.get(slug).cloned();
    }
    #[derive(serde::Deserialize)]
    struct Listed {
        slug: String,
        name: String,
    }
    #[derive(serde::Deserialize)]
    struct Realms {
        realms: Vec<Listed>,
    }
    let resp = client
        .get(format!("{base}/v1/addon/realms"))
        .query(&[("region", region)])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let names: HashMap<String, String> =
        resp.json::<Realms>().await.ok()?.realms.into_iter().map(|r| (r.slug, r.name)).collect();
    let name = names.get(slug).cloned();
    realm_names_cache().lock().unwrap_or_else(|p| p.into_inner()).insert(key, names);
    name
}

/// What `effective_realm` found: the slug to fetch, the realm's own name when the game's
/// folders named it, and the region hint.
struct Effective {
    slug: Option<String>,
    name: Option<String>,
    hint: Option<crate::config::Region>,
    /// Auto mode could not ask goldcap.gg which realm the played one is: why. Only set when
    /// there is no pinned realm to fall back to, so the tick reads as a site it could not reach,
    /// not as a realm the player never set.
    unreachable: Option<String>,
}

/// Which realm this tick is for, and the region the player's own files point at when it is
/// not the saved one (`realm_region::hint`, auto mode only).
///
/// Pinned mode is the stored slug. Auto mode reads the realm folders WoW
/// keeps under `WTF/Account/`, already sorted by when each was last played
/// (`wtf::list_realm_names`), so the first one is where the player logged in
/// last, and resolves that name.
/// That is the answer for someone who plays a couple of hours on one realm
/// and a couple on another: the prices follow them instead of being pinned to
/// whichever realm they happened to configure once.
async fn effective_realm(
    client: &reqwest::Client,
    base: &str,
    config: &Config,
    logger: &Logger,
) -> Effective {
    let pinned = config.realm_slug.trim();
    let pinned = (!pinned.is_empty()).then(|| pinned.to_string());
    if !config.realm_auto {
        return Effective { slug: pinned, name: None, hint: None, unreachable: None };
    }

    let retail = Path::new(&config.wow_retail_path);
    let portal = crate::wtf::read_game_settings(retail).region;
    let names = crate::wtf::list_realm_names(retail);
    let Some(newest) = names.first() else {
        return Effective {
            slug: None,
            name: None,
            hint: crate::realm_region::hint(config.region, portal.as_deref(), None),
            unreachable: None,
        };
    };
    let region = config.region.to_string();
    let resolved = resolve_realm_at(client, base, &region, newest).await;
    let hint = crate::realm_region::hint_at(client, base, config.region, portal.as_deref(), newest, resolved.as_ref().ok()).await;
    match resolved {
        Ok(Some(slug)) => Effective { slug: Some(slug), name: Some(newest.clone()), hint, unreachable: None },
        failed => {
            let (why, unreachable) = match failed {
                Err(e) => (e.clone(), Some(e)),
                _ => (format!("realm \"{newest}\" not found on {region}"), None),
            };
            logger.error(&format!("could not resolve last played realm \"{newest}\": {why}"));
            // Fall back to whatever was last pinned rather than syncing
            // nothing at all.
            let unreachable = unreachable.filter(|_| pinned.is_none());
            Effective { slug: pinned, name: None, hint, unreachable }
        }
    }
}

/// Runs one sync attempt end to end: fetch, write, update `status`, log the
/// outcome. Never panics or propagates — a bad tick is just a logged error.
pub async fn sync_once(
    client: &reqwest::Client,
    config: &Config,
    status: &Arc<Mutex<SyncStatus>>,
    logger: &Logger,
    state_path: &Path,
) {
    set_syncing(status, true);

    let effective = effective_realm(client, API_BASE, config, logger).await;
    let realm_slug = effective.slug.unwrap_or_default();
    if let Ok(mut s) = status.lock() {
        s.region_hint = effective.hint;
    }
    let missing = if config.wow_retail_path.trim().is_empty() {
        Some(SyncError::NotSetUp(Missing::Folder))
    } else if realm_slug.is_empty() {
        Some(match effective.unreachable {
            Some(why) => SyncError::Request(why),
            None => SyncError::NotSetUp(Missing::Realm),
        })
    } else {
        None
    };
    if let Some(err) = missing {
        logger.error(&format!("sync skipped: {err}"));
        if let Ok(mut s) = status.lock() {
            s.last_error = Some(err.to_string());
            s.last_error_stage = Some(err.stage());
            s.retry_soon = err.is_transient();
        }
        set_syncing(status, false);
        return;
    }

    let region = config.region.to_string();
    // The realm's own name for the Status screen: the one the game's folders gave, else the one
    // goldcap.gg lists for the pinned slug.
    let realm_name = match effective.name {
        Some(name) => Some(name),
        None => realm_name_at(client, API_BASE, &region, &realm_slug).await,
    };
    let fetch_result = fetch_import_string(client, &region, &realm_slug).await;

    // Fetching and writing are attributed separately from here on: a write
    // failure after a successful fetch must not make the prices stage look
    // broken (the site was reached fine), and must not erase the fact that
    // this tick's fetch really did just succeed.
    // The whole-market payload rides the same write as a passenger: asked only after a
    // good import string, and whatever it does -- 304, failure, too old -- the import
    // string below is written.
    let mut region_summary = None;
    let mut region_retry = false;
    let (fetched_ok, sync_error) = match fetch_result {
        Ok(body) => {
            let (region_leg, retry) =
                crate::region::refresh(client, &region, logger, luafile::now_unix()).await;
            region_retry = retry;
            let lots = crate::open_lots::kept(&config.wow_retail_path, config.companion_token.trim());
            match write_prices(Path::new(&config.wow_retail_path), &body, region_leg, &lots) {
                Ok(written) => {
                    *last_import().lock().unwrap_or_else(|p| p.into_inner()) = Some(body);
                    region_summary = written;
                    (true, None)
                }
                Err(e) => (true, Some(e)),
            }
        }
        Err(e) => (false, Some(e)),
    };

    // Ledger upload rides along on the same tick, but as a passenger: it runs
    // AFTER the price write and reports through the logger only, so a failed
    // upload can never turn a good price sync into a red tray label. An
    // unpaired companion (empty token) is a silent no-op.
    let upload_stats = crate::upload::upload_once(
        client,
        &config.companion_token,
        Path::new(&config.wow_retail_path),
        &state_path.join(crate::upload::STATE_FILE_NAME),
        logger,
    )
    .await;

    {
        let mut s = match status.lock() {
            Ok(s) => s,
            Err(poisoned) => poisoned.into_inner(),
        };
        s.upload = upload_stats;
        s.syncing = false;
        if fetched_ok {
            s.last_success_at = Some(SystemTime::now());
            s.last_success_realm = Some(realm_slug.clone());
            s.realm_name = realm_name;
            s.region = region_summary;
        }
        match &sync_error {
            None => {
                s.last_error = None;
                s.last_error_stage = None;
                // The import string made it; the whole-market payload may not have.
                s.retry_soon = region_retry;
                logger.info(&format!("synced {} {}", region, realm_slug));
            }
            Some(e) => {
                s.last_error_stage = Some(e.stage());
                s.last_error = Some(e.to_string());
                s.retry_soon = e.is_transient() || region_retry;
                logger.error(&format!("sync failed for {} {}: {e}", region, realm_slug));
            }
        }
        // Lock released here (end of block), before the ledger summary
        // fetch below -- that fetch is the slowest leg of the tick (its own
        // 20s timeout) and status is done publishing by this point, so it
        // must not hold the tray on "Syncing..." a moment longer than the
        // price sync it actually reflects.
    }

    // The in-game Sold tab's data rides the same tick, also as a passenger,
    // deliberately after BOTH the upload leg (so the snapshot includes what
    // was just uploaded) AND status publication above (M7 ruling): this
    // fetch can take up to its own 20s timeout, and nothing about it
    // belongs in the tray's "syncing" window -- the price sync (what the
    // tray label is actually about) is already done and published by the
    // time this runs. Reporting is logger-only and SyncStatus stays
    // untouched from here on: the user-visible staleness surface is the
    // tab's own age line, and a failed fetch leaves the previous
    // LedgerSummary.lua on disk (apply_fetch_result writes nothing on Err).
    // Unpaired = silent no-op, same rule as the upload.
    if !config.companion_token.trim().is_empty() {
        let fetched =
            crate::ledger_summary::fetch_summary(client, &config.companion_token).await;
        let failed = fetched.as_ref().err().cloned();
        let dir = luafile::addon_dir(Path::new(&config.wow_retail_path));
        match crate::ledger_summary::apply_fetch_result(&dir, fetched, luafile::now_unix()) {
            Ok(true) => logger.info("ledger summary synced"),
            Ok(false) => {
                if let Some(e) = failed {
                    logger.error(&format!("ledger summary fetch failed: {e}"));
                }
            }
            Err(e) => logger.error(&format!("ledger summary write failed: {e}")),
        }
    }

    // Buy runs ride the same passenger rule as the ledger summary leg just
    // above: logger-only, never touches SyncStatus or the tray label. A
    // failed fetch (or a write failure) leaves the previously written
    // Runs.lua on disk untouched — apply_fetch_result performs no
    // filesystem operation on Err. Unpaired = silent no-op, same rule as
    // the other passengers.
    if !config.companion_token.trim().is_empty() {
        let fetched = crate::runs::fetch_runs(client, &config.companion_token).await;
        // The answer names the account's plan: the window's PRO badge reads it from here.
        if let Ok(runs) = &fetched {
            crate::account::note(crate::account::plan_store(), &config.companion_token, &runs.plan);
        }
        let failed = fetched.as_ref().err().cloned();
        match crate::runs::apply_fetch_result(
            &luafile::addon_dir(Path::new(&config.wow_retail_path)),
            fetched,
            luafile::now_unix(),
        ) {
            Ok(true) => logger.info("runs: written"),
            Ok(false) => {}
            Err(e) => {
                if failed.as_deref() == Some(e.as_str()) {
                    logger.error(&format!("runs fetch failed: {e}"));
                } else {
                    logger.error(&format!("runs write failed: {e}"));
                }
            }
        }
    }

    // Live observations ride the same passenger rule as the summary leg:
    // logger-only, never turns a good price sync red.
    crate::upload::upload_observations_once(
        client,
        &config.companion_token,
        &region,
        &realm_slug,
        Path::new(&config.wow_retail_path),
        &state_path.join(crate::upload::STATE_FILE_NAME),
        logger,
    )
    .await;

    // Item names the client resolved for the site: same passenger rule.
    crate::upload::upload_item_names_once(
        client,
        &config.companion_token,
        Path::new(&config.wow_retail_path),
        &state_path.join(crate::upload::STATE_FILE_NAME),
        logger,
    )
    .await;

    // Owned lots (My-auctions): same passenger rule as the two uploads above.
    crate::upload::upload_owned_lots_once(
        client,
        &config.companion_token,
        &region,
        Path::new(&config.wow_retail_path),
        &state_path.join(crate::upload::STATE_FILE_NAME),
        logger,
    )
    .await;

    // Holdings, after the ledger and the lots: same passenger rule.
    crate::holdings::upload_holdings_once(
        client,
        crate::forever::API_BASE,
        &config.companion_token,
        Path::new(&config.wow_retail_path),
        &state_path.join(crate::holdings::STATE_FILE_NAME),
        logger,
    )
    .await;

    // The account's open purchase lots, after every retail upload so a sale sent this tick is
    // counted: same passenger rule.
    let prices = || {
        let import = last_import().lock().unwrap_or_else(|p| p.into_inner()).clone()?;
        Some((import, crate::region::kept_body(&region, luafile::now_unix())))
    };
    let token = config.companion_token.trim();
    match write_open_lots(client, API_BASE, Path::new(&config.wow_retail_path), token, prices, logger).await {
        Ok(true) => logger.info("open lots retail: written"),
        Ok(false) => {}
        Err(e) => logger.error(&format!("open lots retail: {e}")),
    }
}

/// One full tick: the Retail leg (`sync_once` — import string, region data, ledger upload, runs,
/// retail SavedVariables) only when `retail_enabled`, then the Forever leg (`sync_forever`) only
/// when `forever_enabled`. A disabled game is skipped outright rather than run and hidden — for
/// Retail that matters even functionally: an unconfigured `sync_once` would otherwise publish
/// "not configured" into `SyncStatus`, which the tray label and the Status screen would both
/// read as a real error rather than a game the player never turned on. Extracted from the loop
/// below so a disabled game's silence can be tested without spinning up the whole interval timer.
///
/// Returns whether the tick failed in a way worth retrying soon (see `SyncStatus::retry_soon`).
async fn run_tick(
    client: &reqwest::Client,
    config: &Config,
    status: &Arc<Mutex<SyncStatus>>,
    logger: &Logger,
    state_dir: &Path,
) -> bool {
    if config.retail_enabled {
        sync_once(client, config, status, logger, state_dir).await;
    }
    if config.forever_enabled {
        crate::forever::sync_forever(client, config, logger, state_dir).await;
    }
    config.retail_enabled && status.lock().unwrap_or_else(|p| p.into_inner()).retry_soon
}

/// How often the loop looks at the clocks to notice the computer has been asleep.
const WAKE_CHECK_EVERY: Duration = Duration::from_secs(5);
/// The wall clock running this far ahead of the monotonic one means the machine slept.
const WAKE_JUMP: Duration = Duration::from_secs(30);
/// After waking, wait this long for the network to come back before syncing.
const WAKE_GRACE: Duration = Duration::from_secs(15);
/// Waits after the first, second and later consecutive failed ticks.
const TICK_BACKOFF: [Duration; 3] =
    [Duration::from_secs(60), Duration::from_secs(120), Duration::from_secs(300)];

/// How long to wait before the next tick: the whole interval after a success, a short backoff
/// (1, 2, then 5 minutes) after consecutive transient failures, never longer than the interval.
fn next_delay(interval: Duration, consecutive_failures: u32) -> Duration {
    if consecutive_failures == 0 {
        return interval;
    }
    let i = (consecutive_failures as usize - 1).min(TICK_BACKOFF.len() - 1);
    TICK_BACKOFF[i].min(interval)
}

/// Whether the machine slept between two looks: the wall clock moved on by more than the
/// monotonic clock did. (The monotonic clock, and with it every tokio timer, stands still
/// while a Mac sleeps, so without this a sync waits out its remaining awake minutes.)
fn slept_between(wall_elapsed: Duration, mono_elapsed: Duration) -> bool {
    wall_elapsed.saturating_sub(mono_elapsed) >= WAKE_JUMP
}

/// The delay left before the next tick after a wake: the sooner of what was left and the grace.
fn delay_after_wake(remaining: Duration) -> Duration {
    remaining.min(WAKE_GRACE)
}

/// The sync loop: on every interval tick (recomputed from `config_rx`'s
/// current `intervalMinutes` whenever it changes) or "sync now" trigger,
/// runs one `sync_once`. `on_tick` is called after every attempt so the
/// caller (the tray) can refresh its label without this module depending on
/// tauri at all — keeping it plain, testable async/std code.
///
/// The next tick is a deadline rather than a ticker: a failed request pulls it in to a
/// minute or two, and waking from sleep pulls it in to a few seconds.
pub async fn run_loop(
    client: reqwest::Client,
    mut config_rx: watch::Receiver<Config>,
    mut trigger_rx: mpsc::Receiver<()>,
    status: Arc<Mutex<SyncStatus>>,
    logger: Arc<Logger>,
    state_dir: std::path::PathBuf,
    on_tick: impl Fn() + Send + 'static,
) {
    let mut failures: u32 = 0;
    loop {
        let config = config_rx.borrow().clone();
        let interval = config.interval();
        // The first tick of a (re)started loop is immediate.
        let mut deadline = tokio::time::Instant::now();
        let mut checker = tokio::time::interval(WAKE_CHECK_EVERY);
        checker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut seen = (SystemTime::now(), std::time::Instant::now());

        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    let retry = run_tick(&client, &config, &status, &logger, &state_dir).await;
                    failures = if retry { failures.saturating_add(1) } else { 0 };
                    let delay = next_delay(interval, failures);
                    deadline = tokio::time::Instant::now() + delay;
                    schedule_next_tick(&status, SystemTime::now() + delay);
                    seen = (SystemTime::now(), std::time::Instant::now());
                    on_tick();
                }
                _ = checker.tick() => {
                    let now = (SystemTime::now(), std::time::Instant::now());
                    let wall = now.0.duration_since(seen.0).unwrap_or_default();
                    let mono = now.1.duration_since(seen.1);
                    seen = now;
                    if slept_between(wall, mono) {
                        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                        let delay = delay_after_wake(remaining);
                        logger.info(&format!("woke from sleep, syncing in {} s", delay.as_secs()));
                        deadline = tokio::time::Instant::now() + delay;
                        schedule_next_tick(&status, SystemTime::now() + delay);
                    }
                }
                maybe = trigger_rx.recv() => {
                    if maybe.is_none() {
                        return; // sender dropped — app is shutting down
                    }
                    let retry = run_tick(&client, &config, &status, &logger, &state_dir).await;
                    failures = if retry { failures.saturating_add(1) } else { 0 };
                    let delay = next_delay(interval, failures);
                    deadline = tokio::time::Instant::now() + delay;
                    schedule_next_tick(&status, SystemTime::now() + delay);
                    seen = (SystemTime::now(), std::time::Instant::now());
                    on_tick();
                }
                changed = config_rx.changed() => {
                    if changed.is_err() {
                        return; // sender dropped — app is shutting down
                    }
                    break; // restart outer loop with the new config/interval
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_success_waits_the_whole_interval() {
        let i = Duration::from_secs(900);
        assert_eq!(next_delay(i, 0), i);
    }

    #[test]
    fn failures_back_off_one_two_then_five_minutes() {
        let i = Duration::from_secs(1800);
        assert_eq!(next_delay(i, 1), Duration::from_secs(60));
        assert_eq!(next_delay(i, 2), Duration::from_secs(120));
        assert_eq!(next_delay(i, 3), Duration::from_secs(300));
        assert_eq!(next_delay(i, 40), Duration::from_secs(300));
    }

    #[test]
    fn a_backoff_never_outlasts_the_interval() {
        let i = Duration::from_secs(60);
        assert_eq!(next_delay(i, 1), i);
        assert_eq!(next_delay(i, 3), i);
    }

    #[test]
    fn a_wall_clock_jump_past_the_monotonic_one_is_a_wake() {
        let s = Duration::from_secs;
        assert!(slept_between(s(5 + 3600), s(5)));
        assert!(slept_between(s(35), s(5)));
        assert!(!slept_between(s(5), s(5)));
        assert!(!slept_between(s(10), s(5)));
        assert!(!slept_between(s(4), s(5)), "a clock set back is not a wake");
    }

    #[test]
    fn a_wake_syncs_within_the_grace_but_never_later_than_planned() {
        assert_eq!(delay_after_wake(Duration::from_secs(600)), WAKE_GRACE);
        assert_eq!(delay_after_wake(Duration::from_secs(4)), Duration::from_secs(4));
        assert_eq!(delay_after_wake(Duration::ZERO), Duration::ZERO);
    }

    #[test]
    fn only_a_missed_site_or_a_5xx_or_429_is_retried_soon() {
        assert!(SyncError::Request("reset".into()).is_transient());
        assert!(SyncError::BadStatus(503).is_transient());
        assert!(SyncError::BadStatus(429).is_transient());
        assert!(!SyncError::BadStatus(404).is_transient());
        assert!(!SyncError::InvalidBody.is_transient());
        assert!(!SyncError::Write("disk".into()).is_transient());
    }

    #[test]
    fn a_write_failure_attributes_to_the_addon_stage() {
        assert_eq!(
            SyncError::Write("permission denied".into()).stage(),
            SyncErrorStage::Addon
        );
    }

    #[test]
    fn a_missed_site_and_an_answer_that_is_not_prices_are_told_apart() {
        assert_eq!(SyncError::Request("timed out".into()).stage(), SyncErrorStage::Unreachable);
        assert_eq!(SyncError::BadStatus(500).stage(), SyncErrorStage::Unreachable);
        assert_eq!(SyncError::BadStatus(429).stage(), SyncErrorStage::Unreachable);
        assert_eq!(SyncError::BadStatus(404).stage(), SyncErrorStage::Prices);
        assert_eq!(SyncError::InvalidBody.stage(), SyncErrorStage::Prices);
        assert_eq!(SyncError::NotSetUp(Missing::Realm).stage(), SyncErrorStage::Setup(Missing::Realm));
        assert!(!SyncError::NotSetUp(Missing::Folder).is_transient());
    }

    #[test]
    fn an_error_reads_in_plain_words_never_as_a_raw_status() {
        assert_eq!(SyncError::BadStatus(404).to_string(), "goldcap.gg answered 404");
        assert_eq!(SyncError::Request("timed out after 60 s".into()).to_string(), "timed out after 60 s");
        assert_eq!(SyncError::NotSetUp(Missing::Realm).to_string(), "no realm to fetch");
        assert_eq!(SyncError::NotSetUp(Missing::Folder).to_string(), "no Retail folder is set");
        for e in [SyncError::BadStatus(401), SyncError::InvalidBody, SyncError::Write("disk full".into())] {
            assert!(!e.to_string().contains("unexpected status"), "{e}");
        }
    }

    #[test]
    fn a_fresh_status_is_idle_with_no_schedule() {
        let s = SyncStatus::default();
        assert!(!s.syncing);
        assert_eq!(s.next_tick_at, None);
        assert_eq!(s.last_attempt_at, None);
        assert_eq!(s.upload, crate::upload::UploadStats::default());
    }

    #[tokio::test]
    async fn an_unconfigured_attempt_still_clears_the_syncing_flag() {
        // The button must not be able to get stuck on "Syncing…" just because
        // the config is incomplete.
        let client = build_client();
        let config = Config::default();
        let status = Arc::new(Mutex::new(SyncStatus { syncing: true, ..SyncStatus::default() }));
        let dir = std::env::temp_dir()
            .join(format!("goldcap-companion-syncing-flag-{}", std::process::id()));
        let logger = Logger::new(&dir).unwrap();

        sync_once(&client, &config, &status, &logger, &dir).await;

        let s = status.lock().unwrap();
        assert!(!s.syncing);
        assert!(s.last_attempt_at.is_some(), "a refused attempt is still an attempt");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scheduling_the_next_tick_publishes_it() {
        let status = Arc::new(Mutex::new(SyncStatus::default()));
        let at = SystemTime::now() + std::time::Duration::from_secs(1800);
        schedule_next_tick(&status, at);
        assert_eq!(status.lock().unwrap().next_tick_at, Some(at));
    }

    /// Auto realm mode on a saved region, against a resolve-realm stand that knows the realm
    /// in `knows`: the realm the tick syncs, the region hint, and the requests it made.
    async fn auto_tick(label: &str, saved: crate::config::Region, portal: Option<&str>, realm: &str, knows: &[&str]) -> (Option<String>, Option<crate::config::Region>, usize) {
        let dir = crate::realm_region::tests::retail_dir(&format!("sync-{label}"), portal, Some(realm));
        let (base, seen) = crate::realm_region::tests::realm_stand(knows, &[]);
        let config = Config {
            region: saved,
            realm_auto: true,
            wow_retail_path: dir.to_string_lossy().into_owned(),
            ..Config::default()
        };
        let logger = Logger::new(&dir.join("logs")).unwrap();
        let found = effective_realm(&build_client(), &base, &config, &logger).await;
        std::fs::remove_dir_all(&dir).ok();
        let asked = seen.lock().unwrap().len();
        if found.slug.is_some() {
            assert_eq!(found.name.as_deref(), Some(realm), "the played folder's own name comes with its slug");
        }
        (found.slug, found.hint, asked)
    }

    #[tokio::test]
    async fn an_eu_install_playing_a_us_only_realm_is_told_to_switch_not_switched() {
        use crate::config::Region::*;
        let (slug, hint, _) = auto_tick("us-only", Eu, None, "Area 52", &["us"]).await;
        assert_eq!((slug, hint), (None, Some(Us)));
    }

    #[tokio::test]
    async fn a_realm_on_the_saved_region_needs_no_hint_even_when_another_region_has_it_too() {
        use crate::config::Region::*;
        // Stormrage is on both: the saved EU knows it, so nothing to say and nothing more asked.
        let (slug, hint, asked) = auto_tick("both", Eu, None, "Stormrage", &["eu", "us"]).await;
        assert_eq!((slug.as_deref(), hint, asked), (Some("stormrage"), None, 1));
    }

    #[tokio::test]
    async fn a_realm_no_region_or_several_other_regions_know_brings_no_hint() {
        use crate::config::Region::*;
        assert_eq!(auto_tick("nowhere", Eu, None, "Nowhere", &[]).await.1, None);
        assert_eq!(auto_tick("several", Eu, None, "Twice", &["us", "kr"]).await.1, None);
    }

    #[tokio::test]
    async fn a_portal_for_another_region_brings_a_hint_even_when_the_realm_resolves() {
        use crate::config::Region::*;
        let (slug, hint, _) = auto_tick("portal-us", Eu, Some("US"), "Stormrage", &["eu", "us"]).await;
        assert_eq!((slug.as_deref(), hint), (Some("stormrage"), Some(Us)));
        // A Korean portal with a saved TW, the realm on TW: no mismatch.
        assert_eq!(auto_tick("portal-kr-tw", Tw, Some("KR"), "Shadowmoon TW", &["tw"]).await.1, None);
        // A Korean portal with a saved EU, the realm on TW: switch to TW.
        assert_eq!(auto_tick("portal-kr-eu", Eu, Some("KR"), "Shadowmoon TW", &["tw"]).await.1, Some(Tw));
    }

    #[tokio::test]
    async fn sync_once_records_error_when_unconfigured() {
        let client = build_client();
        let config = Config::default(); // empty realm_slug + wow_retail_path
        let status = Arc::new(Mutex::new(SyncStatus::default()));
        let dir = std::env::temp_dir().join(format!(
            "goldcap-companion-sync-test-{}",
            std::process::id()
        ));
        let logger = Logger::new(&dir).unwrap();

        sync_once(&client, &config, &status, &logger, &dir).await;

        let s = status.lock().unwrap();
        assert!(s.last_error.is_some());
        assert!(s.last_success_at.is_none());
        assert_eq!(s.last_error_stage, Some(SyncErrorStage::Setup(Missing::Folder)), "no folder is named, not a site");

        std::fs::remove_dir_all(&dir).ok();
    }

    // A folder but no realm to follow (pinned empty, auto mode with no realm folder yet): the
    // tick says the realm is missing. It never asked goldcap.gg, so it must not say it could not
    // reach it.
    #[tokio::test]
    async fn a_folder_without_a_realm_says_the_realm_is_missing() {
        let client = build_client();
        let dir = std::env::temp_dir().join(format!("goldcap-companion-no-realm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = Config { wow_retail_path: dir.to_string_lossy().into_owned(), retail_enabled: true, ..Config::default() };
        let status = Arc::new(Mutex::new(SyncStatus::default()));
        let logger = Logger::new(&dir.join("logs")).unwrap();

        sync_once(&client, &config, &status, &logger, &dir).await;

        let s = status.lock().unwrap();
        assert_eq!(s.last_error_stage, Some(SyncErrorStage::Setup(Missing::Realm)));
        assert_eq!(s.last_error.as_deref(), Some("no realm to fetch"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn the_pinned_realm_gets_the_name_goldcap_gg_lists_and_the_list_is_asked_once() {
        let (base, seen) = crate::forever::tests::serve_once(crate::forever::tests::answer(
            "200 OK",
            r#"{"realms":[{"slug":"tarren-mill","name":"Tarren Mill"},{"slug":"kelthuzad","name":"Kel'Thuzad"}]}"#,
        ));
        let client = build_client();
        assert_eq!(realm_name_at(&client, &base, "eu", "kelthuzad").await.as_deref(), Some("Kel'Thuzad"));
        assert!(seen.recv().unwrap().starts_with("GET /v1/addon/realms?region=eu "));
        // The stand answers once; the second name comes from the list already held.
        assert_eq!(realm_name_at(&client, &base, "eu", "tarren-mill").await.as_deref(), Some("Tarren Mill"));
        assert_eq!(realm_name_at(&client, &base, "eu", "nowhere").await, None);
        assert_eq!(realm_name_at(&client, "http://127.0.0.1:9", "eu", "tarren-mill").await, None, "a list that cannot be had names nothing");
    }

    #[test]
    fn apply_import_string_rejects_are_unreachable_for_invalid_bodies() {
        // apply_import_string itself trusts its caller to have already
        // validated the body (fetch_import_string is the gate) — this test
        // just documents that a valid body writes both files end to end.
        let dir = std::env::temp_dir().join(format!(
            "goldcap-companion-apply-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        apply_import_string(&dir, "GCS1;eu;dentarg;1;abc", None, &[]).unwrap();

        let addon_dir = dir.join("Interface").join("AddOns").join("GoldCap_AppData");
        assert!(addon_dir.join("GoldCap_AppData.toc").exists());
        assert!(addon_dir.join("AppData.lua").exists());

        std::fs::remove_dir_all(&dir).ok();
    }

    // A disabled game must be silent, not report "not configured" as though the player forgot
    // to finish setup — that would flip the tray label to "error: ..." for someone who simply
    // turned Retail off to play Forever-only.
    #[tokio::test]
    async fn a_disabled_retail_leg_is_never_run() {
        let client = build_client();
        let config = Config { retail_enabled: false, forever_enabled: false, ..Config::default() };
        let status = Arc::new(Mutex::new(SyncStatus::default()));
        let dir = std::env::temp_dir()
            .join(format!("goldcap-companion-run-tick-off-{}", std::process::id()));
        let logger = Logger::new(&dir).unwrap();

        run_tick(&client, &config, &status, &logger, &dir).await;

        let s = status.lock().unwrap();
        assert!(s.last_error.is_none(), "a disabled game is quiet, not an error");
        assert!(s.last_attempt_at.is_none(), "sync_once itself must never have run");
        std::fs::remove_dir_all(&dir).ok();
    }

    // The inverse: an enabled-but-unconfigured Retail leg still reports the error it always
    // did — turning games on/off must not accidentally swallow a real "not configured" case.
    #[tokio::test]
    async fn an_enabled_but_unconfigured_retail_leg_still_reports_its_error() {
        let client = build_client();
        let config = Config { retail_enabled: true, forever_enabled: false, ..Config::default() };
        let status = Arc::new(Mutex::new(SyncStatus::default()));
        let dir = std::env::temp_dir()
            .join(format!("goldcap-companion-run-tick-on-{}", std::process::id()));
        let logger = Logger::new(&dir).unwrap();

        run_tick(&client, &config, &status, &logger, &dir).await;

        let s = status.lock().unwrap();
        assert!(s.last_error.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    // The Forever leg must not be gated open by a config that only turned Retail on — otherwise
    // a Retail-only player who never touched Forever would still have it probed every tick.
    #[tokio::test]
    async fn a_disabled_forever_leg_never_touches_a_forever_install_that_exists_on_disk() {
        let client = build_client();
        let dir = std::env::temp_dir()
            .join(format!("goldcap-companion-run-tick-forever-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sv = dir
            .join("_classic_beta_")
            .join("WTF")
            .join("Account")
            .join("A")
            .join("SavedVariables");
        std::fs::create_dir_all(&sv).unwrap();
        std::fs::write(
            sv.join("GoldCap.lua"),
            r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70009", regionId = 90 } }"#,
        )
        .unwrap();

        let config = Config {
            forever_root_path: dir.to_string_lossy().into_owned(),
            retail_enabled: false,
            forever_enabled: false,
            ..Config::default()
        };
        let status = Arc::new(Mutex::new(SyncStatus::default()));
        let logger = Logger::new(&dir.join("logs")).unwrap();

        run_tick(&client, &config, &status, &logger, &dir).await;

        assert!(
            !dir.join(crate::forever::STATE_FILE_NAME).exists(),
            "forever_enabled=false must skip the Forever leg entirely, even with an install present"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_written_tick_hands_back_the_region_summary() {
        let dir = std::env::temp_dir().join(format!(
            "goldcap-companion-write-prices-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let summary = crate::region::RegionSummary { items: 2, ts: 42 };

        let written = write_prices(
            &dir,
            "GCS1;eu;dentarg;1;abc",
            Some(("GCM1;eu;42;I:1=2,3=4".to_string(), summary)),
            &[],
        );

        assert_eq!(written.unwrap(), Some(summary));
        let lua = luafile::addon_dir(&dir).join(luafile::LUA_FILE_NAME);
        let contents = std::fs::read_to_string(lua).unwrap();
        assert!(
            contents.contains("regionString = 'GCM1;eu;42;I:1=2,3=4'"),
            "{contents}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_failed_write_claims_no_market_items() {
        // A file where the WoW folder should be: the addon folder cannot be made under it.
        let file = std::env::temp_dir().join(format!(
            "goldcap-companion-write-prices-blocked-{}",
            std::process::id()
        ));
        std::fs::write(&file, "not a folder").unwrap();
        let summary = crate::region::RegionSummary { items: 2, ts: 42 };

        let written = write_prices(
            &file,
            "GCS1;eu;dentarg;1;abc",
            Some(("GCM1;eu;42;I:1=2,3=4".to_string(), summary)),
            &[],
        );

        assert!(matches!(written, Err(SyncError::Write(_))), "{written:?}");
        std::fs::remove_file(&file).ok();
    }

    // ---- the account's open purchase lots ----

    fn lots_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("goldcap-companion-open-lots-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app_data(dir: &Path) -> String {
        std::fs::read_to_string(luafile::addon_dir(dir).join(luafile::LUA_FILE_NAME)).unwrap()
    }

    #[tokio::test]
    async fn changed_lots_rewrite_retail_with_the_last_prices_and_a_304_writes_nothing() {
        use crate::forever::tests::serve_forever;
        use crate::open_lots::tests::{body, ONE_LOT_JSON};
        let dir = lots_dir("retail");
        let logger = Logger::new(&dir.join("logs")).unwrap();
        let client = build_client();
        let lots = format!(
            "HTTP/1.1 200 OK\r\nETag: \"r1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body("retail", &[ONE_LOT_JSON]).len(),
            body("retail", &[ONE_LOT_JSON])
        );
        let (base, seen) = serve_forever(vec![lots, "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n".into()]);
        let prices = |import: &str| { let import = import.to_string(); move || Some((import, Some("GCM1;eu;1;I:1=2".to_string()))) };

        // No price write this tick: the lots go in with the prices the file last carried.
        assert!(write_open_lots(&client, &base, &dir, "tok", prices("GCS1;last"), &logger).await.unwrap());
        let first = app_data(&dir);
        assert!(first.starts_with("GoldCap_AppData = { importString = 'GCS1;last', regionString = 'GCM1;eu;1;I:1=2', openLots = { { k = { "), "{first}");
        assert!(seen.recv().unwrap().to_ascii_lowercase().starts_with("get /v1/ledger/open-lots/companion "));

        // 304: not a byte moves, though the prices given would read otherwise.
        assert!(!write_open_lots(&client, &base, &dir, "tok", prices("GCS1;other"), &logger).await.unwrap());
        assert_eq!(app_data(&dir), first);

        // Every later price write carries the kept lots.
        let key = dir.to_string_lossy();
        write_prices(&dir, "GCS1;next", None, &crate::open_lots::kept(&key, "tok")).unwrap();
        assert!(app_data(&dir).contains("openLots = { { k = { "));

        // Unpaired: the lots leave the file, and nothing is asked.
        assert!(write_open_lots(&client, "http://127.0.0.1:9", &dir, "", prices("GCS1;next"), &logger).await.unwrap());
        assert_eq!(app_data(&dir).matches("openLots").count(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn retail_never_writes_forever_lots_and_waits_for_prices_it_does_not_have() {
        use crate::forever::tests::{answer, serve_forever};
        use crate::open_lots::tests::{body, ONE_LOT_JSON};
        let dir = lots_dir("retail-game");
        let logger = Logger::new(&dir.join("logs")).unwrap();
        let client = build_client();
        let (base, _seen) = serve_forever(vec![
            answer("200 OK", &body("forever", &[ONE_LOT_JSON])),
            answer("200 OK", &body("retail", &[ONE_LOT_JSON])),
        ]);
        // The retail route answering for Forever is refused: nothing kept, nothing written.
        assert!(!write_open_lots(&client, &base, &dir, "tok", || Some(("GCS1;a".into(), None)), &logger).await.unwrap());
        assert!(!luafile::addon_dir(&dir).exists());
        // Lots, but no prices since the app started: nothing written now, the next price write carries them.
        assert!(!write_open_lots(&client, &base, &dir, "tok", || None, &logger).await.unwrap());
        assert!(!luafile::addon_dir(&dir).exists());
        write_prices(&dir, "GCS1;a", None, &crate::open_lots::kept(&dir.to_string_lossy(), "tok")).unwrap();
        assert!(app_data(&dir).contains(", openLots = { { k = { "));
        std::fs::remove_dir_all(&dir).ok();
    }

    // ---- request errors and the import string's retries ----

    use std::sync::atomic::{AtomicUsize, Ordering};

    const GOOD_BODY: &str = "GCS1;eu;dentarg;1;abc";

    fn http(status: &str, extra: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// A local server that answers its Nth connection with `script[N]` (the last entry
    /// repeats). `None` = read the request and never answer. Hands back the URL and the
    /// number of connections seen so far.
    fn serve_script(script: Vec<Option<String>>) -> (String, Arc<AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/addon/import-string", listener.local_addr().unwrap());
        let seen = Arc::new(AtomicUsize::new(0));
        let counter = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let n = counter.fetch_add(1, Ordering::SeqCst);
                let answer = script[n.min(script.len() - 1)].clone();
                std::thread::spawn(move || {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    match answer {
                        Some(text) => {
                            let _ = stream.write_all(text.as_bytes());
                        }
                        None => std::thread::sleep(Duration::from_secs(5)),
                    }
                });
            }
        });
        (url, seen)
    }

    async fn request_error(url: &str, timeout: Duration) -> reqwest::Error {
        build_client().get(url).timeout(timeout).send().await.unwrap_err()
    }

    #[tokio::test]
    async fn a_timed_out_request_says_so_and_names_the_limit() {
        let (url, _) = serve_script(vec![None]);
        let e = request_error(&url, Duration::from_secs(1)).await;
        assert!(e.is_timeout());
        assert_eq!(describe_err(&e, Duration::from_secs(1)), "timed out after 1 s");
    }

    #[tokio::test]
    async fn a_refused_connection_says_it_could_not_connect_and_why() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let e = request_error(&format!("http://127.0.0.1:{port}/x"), Duration::from_secs(5)).await;
        let text = describe_err(&e, Duration::from_secs(5));
        assert!(text.starts_with("could not connect: "), "{text}");
        assert!(!text.contains("error sending request"), "{text}");
        assert!(!text.contains("127.0.0.1"), "the address is not repeated: {text}");
        assert!(text.len() > "could not connect: ".len() + 5, "{text}");
    }

    #[tokio::test]
    async fn any_other_error_keeps_its_own_words_and_its_cause_without_the_address() {
        let (url, _) = serve_script(vec![Some(http("200 OK", "", "not json"))]);
        let resp = build_client().get(&url).send().await.unwrap();
        let e = resp.json::<serde_json::Value>().await.unwrap_err();
        assert!(!e.is_timeout() && !e.is_connect());
        let text = describe_err(&e, Duration::from_secs(20));
        assert!(text.starts_with("error decoding response body: "), "{text}");
        assert!(!text.contains("http://"), "{text}");
    }

    const BACKOFF: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];

    fn status(code: u16, retry_after: Option<u64>) -> Failure {
        Failure::Status { code, retry_after: retry_after.map(Duration::from_secs) }
    }

    #[test]
    fn a_failed_connection_is_retried_twice_after_three_then_ten_seconds() {
        assert_eq!(retry_delay(&BACKOFF, 0, None, Failure::Connect), Some(Duration::from_secs(3)));
        assert_eq!(retry_delay(&BACKOFF, 1, None, Failure::Connect), Some(Duration::from_secs(10)));
        assert_eq!(retry_delay(&BACKOFF, 2, None, Failure::Connect), None);
    }

    #[test]
    fn a_timeout_is_retried_once_after_three_seconds() {
        assert_eq!(retry_delay(&BACKOFF, 0, Some(0), Failure::Timeout), Some(Duration::from_secs(3)));
        assert_eq!(retry_delay(&BACKOFF, 1, Some(0), Failure::Timeout), None);
    }

    #[test]
    fn a_timeout_on_a_later_attempt_still_allows_exactly_one_more() {
        // 5xx first, then a timeout: the retry after the timeout is the last one.
        assert_eq!(retry_delay(&BACKOFF, 1, Some(1), Failure::Timeout), Some(Duration::from_secs(10)));
        assert_eq!(retry_delay(&BACKOFF, 2, Some(1), Failure::Timeout), None);
    }

    #[test]
    fn once_an_attempt_has_timed_out_no_other_failure_gets_a_second_retry() {
        // Timeout first (retry 1 made), then a 5xx / 429 / failed connection: stop.
        for f in [Failure::Connect, status(503, None), status(429, Some(1))] {
            assert_eq!(retry_delay(&BACKOFF, 1, Some(0), f), None, "{f:?}");
        }
        // The same failures before any timeout keep both retries.
        for f in [Failure::Connect, status(503, None), status(429, Some(1))] {
            assert!(retry_delay(&BACKOFF, 1, None, f).is_some(), "{f:?}");
        }
    }

    #[test]
    fn a_5xx_and_a_429_are_retried_but_no_other_status_is() {
        for code in [500, 502, 503, 504, 429] {
            assert_eq!(retry_delay(&BACKOFF, 0, None, status(code, None)), Some(Duration::from_secs(3)), "{code}");
            assert_eq!(retry_delay(&BACKOFF, 2, None, status(code, None)), None, "{code}");
        }
        for code in [400, 401, 403, 404, 410, 422, 304] {
            assert_eq!(retry_delay(&BACKOFF, 0, None, status(code, None)), None, "{code}");
            assert_eq!(retry_delay(&BACKOFF, 0, None, status(code, Some(1))), None, "{code}");
        }
    }

    #[test]
    fn retry_after_replaces_the_wait_but_never_past_thirty_seconds() {
        assert_eq!(retry_delay(&BACKOFF, 0, None, status(429, Some(7))), Some(Duration::from_secs(7)));
        assert_eq!(retry_delay(&BACKOFF, 1, None, status(503, Some(120))), Some(Duration::from_secs(30)));
        assert_eq!(retry_delay(&BACKOFF, 0, None, status(503, Some(0))), Some(Duration::ZERO));
    }

    const FAST: [Duration; 2] = [Duration::from_millis(5), Duration::from_millis(5)];

    async fn fetch(url: &str, timeout: Duration) -> Result<String, SyncError> {
        fetch_import_string_at(&build_client(), url, "eu", "dentarg", timeout, &FAST).await
    }

    #[tokio::test]
    async fn a_404_is_not_retried() {
        let (url, seen) = serve_script(vec![Some(http("404 Not Found", "", r#"{"error":"realm_not_found"}"#))]);
        let out = fetch(&url, Duration::from_secs(5)).await;
        assert!(matches!(out, Err(SyncError::BadStatus(404))), "{out:?}");
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_503_then_a_good_answer_comes_through() {
        let (url, seen) = serve_script(vec![
            Some(http("503 Service Unavailable", "", "")),
            Some(http("200 OK", "", GOOD_BODY)),
        ]);
        assert_eq!(fetch(&url, Duration::from_secs(5)).await.unwrap(), GOOD_BODY);
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_429_with_retry_after_is_honoured_then_retried() {
        let (url, seen) = serve_script(vec![
            Some(http("429 Too Many Requests", "Retry-After: 0\r\n", "")),
            Some(http("200 OK", "", GOOD_BODY)),
        ]);
        assert_eq!(fetch(&url, Duration::from_secs(5)).await.unwrap(), GOOD_BODY);
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_timeout_is_retried() {
        let (url, seen) = serve_script(vec![None, Some(http("200 OK", "", GOOD_BODY))]);
        assert_eq!(fetch(&url, Duration::from_millis(300)).await.unwrap(), GOOD_BODY);
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_site_that_keeps_timing_out_gets_two_attempts_and_no_more() {
        let (url, seen) = serve_script(vec![None]);
        let out = fetch(&url, Duration::from_millis(200)).await;
        let Err(SyncError::Request(msg)) = out else { panic!("{out:?}") };
        assert!(msg.starts_with("timed out after "), "{msg}");
        assert!(msg.ends_with("(tried 2 times)"), "{msg}");
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_timeout_then_a_5xx_is_not_retried_again() {
        let (url, seen) = serve_script(vec![None, Some(http("503 Service Unavailable", "", ""))]);
        let out = fetch(&url, Duration::from_millis(200)).await;
        assert!(matches!(out, Err(SyncError::BadStatus(503))), "{out:?}");
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_5xx_then_a_timeout_gets_one_more_attempt() {
        let (url, seen) = serve_script(vec![
            Some(http("503 Service Unavailable", "", "")),
            None,
            Some(http("200 OK", "", GOOD_BODY)),
        ]);
        assert_eq!(fetch(&url, Duration::from_millis(200)).await.unwrap(), GOOD_BODY);
        assert_eq!(seen.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_5xx_then_two_timeouts_stops_at_three_attempts() {
        let (url, seen) = serve_script(vec![Some(http("503 Service Unavailable", "", "")), None]);
        let out = fetch(&url, Duration::from_millis(200)).await;
        let Err(SyncError::Request(msg)) = out else { panic!("{out:?}") };
        assert!(msg.ends_with("(tried 3 times)"), "{msg}");
        assert_eq!(seen.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_site_that_keeps_failing_gets_three_attempts_and_no_more() {
        let (url, seen) = serve_script(vec![Some(http("500 Internal Server Error", "", ""))]);
        let out = fetch(&url, Duration::from_secs(5)).await;
        assert!(matches!(out, Err(SyncError::BadStatus(500))), "{out:?}");
        assert_eq!(seen.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_dead_connection_reports_the_cause_and_the_attempts() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let out = fetch(&format!("http://127.0.0.1:{port}/x"), Duration::from_secs(5)).await;
        let Err(SyncError::Request(msg)) = out else { panic!("{out:?}") };
        assert!(msg.starts_with("could not connect: "), "{msg}");
        assert!(msg.ends_with("(tried 3 times)"), "{msg}");
    }

    #[tokio::test]
    async fn a_body_that_is_not_an_import_string_is_not_retried() {
        let (url, seen) = serve_script(vec![Some(http("200 OK", "", "<html>"))]);
        let out = fetch(&url, Duration::from_secs(5)).await;
        assert!(matches!(out, Err(SyncError::InvalidBody)), "{out:?}");
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }
}
