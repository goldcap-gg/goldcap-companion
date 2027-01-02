//! WoW: Forever. The player's own auction house scan (`GoldCapDB.foreverScan.fold`) goes up
//! to goldcap.gg, and every player's prices come back into the Forever install's
//! `GoldCap_AppData`. The wire is the site's (plan 2a Tasks 3 and 9; docs/companion/AGENTS.md
//! "WoW: Forever upload contract").

use mlua::{Lua, LuaOptions, StdLib, Table, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// WoW: Forever's interface numbers: 16001 in the beta. The same range as the addon's
/// `GC.Game.FOREVER_MIN_INTERFACE`/`FOREVER_MAX_INTERFACE` and the API's `isForeverInterface`.
pub const FOREVER_MIN_INTERFACE: i64 = 16_000;
pub const FOREVER_MAX_INTERFACE: i64 = 16_999;

pub fn is_forever_interface(interface: i64) -> bool {
    (FOREVER_MIN_INTERFACE..=FOREVER_MAX_INTERFACE).contains(&interface)
}

/// `GoldCapDB.client`, as far as discovery needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Passport {
    pub interface: i64,
    pub build: String,
    pub region_id: Option<i64>,
}

fn globals_db(lua: &Lua, source: &str) -> Option<mlua::Table> {
    lua.load(source).exec().ok()?;
    match lua.globals().get::<Value>("GoldCapDB") {
        Ok(Value::Table(db)) => Some(db),
        _ => None,
    }
}

/// The passport a SavedVariables file carries, or None. Anything unreadable is "no passport".
pub fn read_passport(source: &str) -> Option<Passport> {
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).ok()?;
    let db = globals_db(&lua, source)?;
    let Ok(Value::Table(client)) = db.get::<Value>("client") else { return None };
    let interface = crate::savedvars::opt_int(&client, "interface")?;
    let build = crate::savedvars::opt_string(&client, "build")?.trim().to_string();
    if !crate::savedvars::is_valid_passport_build(&build) {
        return None;
    }
    Some(Passport { interface, build, region_id: crate::savedvars::opt_int(&client, "regionId") })
}

/// The site's own bounds (plan 2a Task 3): a fold past them is refused whole, an item past
/// them alone.
pub const MAX_ITEMS: usize = 20_000;
pub const MAX_ITEM_CHARS: usize = 256;
/// The whole request body, uncompressed — a fold past this is refused whole by the server
/// (413). Checked locally before sending so a slow uplink's 20 s request timeout cannot turn a
/// body this big into an endless Retry loop that resends it every tick (fix round 1 M5,
/// mirroring FOREVER_SCAN_MAX_BYTES in packages/api-contract).
pub const MAX_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
const SOURCES: [&str; 3] = ["replicate", "replicate+browse", "browse"];
const FACTIONS: [&str; 3] = ["Horde", "Alliance", "Neutral"];

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeverClient {
    pub interface: i64,
    pub build: String,
    pub region_id: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeverFold {
    pub v: i64,
    pub at: i64,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<i64>,
    pub item_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial: Option<bool>,
    pub region: i64,
    /// Empty when the game named no realm (Forever 1.60.1.71037): then omitted, and `server`
    /// says where the scan was made.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub realm: String,
    /// The server number from the player GUID (`Player-6949-…` → `"6949"`): goldcap.gg learns
    /// (region, server) → realm from folds that carry both, and files a realm-less one by it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub faction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ruleset: Option<String>,
    pub build: String,
    pub interface: i64,
    /// Item id (decimal string) → the addon's own encoded string, verbatim.
    pub items: BTreeMap<String, String>,
}

/// `POST /v1/forever/scans`'s body, exactly: `{ client, fold }`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ForeverUpload {
    pub client: ForeverClient,
    pub fold: ForeverFold,
}

/// Postgres `int4` max: the server drops an id above this as unknown (it can never exist in
/// the catalogue, whose lookup array is also int4) rather than let the query crash — mirrored
/// here so the companion drops the same items locally instead of sending them for nothing.
pub(crate) const ITEM_MAX_ID: i64 = 2_147_483_647;

pub(crate) fn item_id(key: &Value) -> Option<i64> {
    match key {
        Value::Integer(i) if (1..=ITEM_MAX_ID).contains(i) => Some(*i),
        Value::Number(n) if n.fract() == 0.0 && *n >= 1.0 && *n <= ITEM_MAX_ID as f64 => Some(*n as i64),
        _ => None,
    }
}

fn read_items(fold: &Table) -> BTreeMap<String, String> {
    let mut items = BTreeMap::new();
    let Ok(Value::Table(t)) = fold.get::<Value>("items") else { return items };
    for pair in t.pairs::<Value, Value>() {
        let Ok((key, Value::String(s))) = pair else { continue };
        let (Some(id), Ok(s)) = (item_id(&key), s.to_str()) else { continue };
        if s.len() <= MAX_ITEM_CHARS {
            items.insert(id.to_string(), s.to_string());
        }
    }
    items
}

/// A fold timestamped further than this from now is a forged or corrupt `at` — the server
/// refuses it outright (400) rather than accept and clamp it, so the companion never sends one
/// (fix round 1 M5, mirroring `FOREVER_FOLD_MAX_CLOCK_SKEW_SEC` in packages/api-contract).
const FOLD_MAX_CLOCK_SKEW_SECS: i64 = 10 * 365 * 24 * 3600;

/// The server's `NO_CONTROL_CHARS_RE`: a bare C0 control character or DEL anywhere in the
/// string. Realm and ruleset are stored, logged and turned into a URL slug, and one of these
/// used to reach an INSERT and crash it server-side.
fn has_control_char(s: &str) -> bool {
    s.chars().any(|c| (c as u32) <= 0x1f || c as u32 == 0x7f)
}

/// Why a fold the addon wrote is not sent: the site would refuse it whole.
#[derive(Debug, Clone, PartialEq)]
pub enum FoldSkip {
    /// The passport has no valid build or region id.
    Client,
    /// A field the site needs is missing or not the right type.
    Missing(&'static str),
    NoRealm,
    RealmTooLong,
    NoItems,
    TooManyItems(usize),
    UnknownSource(String),
    /// `at` is not positive, or more than ten years from now.
    BadTime,
}

impl FoldSkip {
    /// The log's words: exact, for whoever reads the log.
    pub fn reason(&self) -> String {
        match self {
            FoldSkip::Client => "the client passport has no valid build or region".into(),
            FoldSkip::Missing(field) => format!("missing or corrupt field `{field}`"),
            FoldSkip::NoRealm => "no realm".into(),
            FoldSkip::RealmTooLong => "realm over 64 characters".into(),
            FoldSkip::NoItems => "no items".into(),
            FoldSkip::TooManyItems(n) => format!("{n} items, over the {MAX_ITEMS} cap"),
            FoldSkip::UnknownSource(s) => format!("unknown source {s:?}"),
            FoldSkip::BadTime => "scan time out of range".into(),
        }
    }

    /// The Status card's words: what happened and what the player can do.
    pub fn player_text(&self) -> &'static str {
        match self {
            FoldSkip::NoRealm => "Your last scan has no realm name, so it was not sent. Update the GoldCap addon.",
            FoldSkip::NoItems => "Your last scan has no prices in it, so it was not sent. Open the auction house in WoW: Forever, let GoldCap scan it, then type /reload.",
            FoldSkip::BadTime => "Your last scan has a wrong date, so it was not sent. Check your computer's clock, then scan again.",
            FoldSkip::UnknownSource(_) => "Your last scan comes from a GoldCap addon this app does not know, so it was not sent. Update the GoldCap addon and this app.",
            FoldSkip::Client | FoldSkip::Missing(_) | FoldSkip::RealmTooLong | FoldSkip::TooManyItems(_) => {
                "Your last scan is damaged, so it was not sent. Update the GoldCap addon, then scan again."
            }
        }
    }
}

/// What one SavedVariables file holds for the Forever upload.
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedFold {
    /// No Forever passport or no fold: nothing to send and nothing to say.
    Absent,
    /// A fold is there but the site would refuse it whole. `at` is the fold's own, 0 when it
    /// has none — the key a skip is logged once by.
    Skipped { at: i64, why: FoldSkip },
    Upload(Box<ForeverUpload>),
}

/// Both scans one SavedVariables file holds, read in one Lua run: the player's own auction house
/// (`foreverScan.fold`) and Blackwater, the neutral one (`foreverScan.blackwater`).
pub fn parse_scans(source: &str) -> Result<(ParsedFold, ParsedFold), String> {
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).map_err(|e| e.to_string())?;
    lua.load(source).exec().map_err(|e| e.to_string())?;
    Ok((parse_scan(&lua, "fold"), parse_scan(&lua, "blackwater")))
}

/// The home scan alone: the specs' shorthand.
#[cfg(test)]
pub fn parse_forever_fold(source: &str) -> Result<ParsedFold, String> {
    parse_scans(source).map(|(home, _)| home)
}

/// The upload `foreverScan[slot]` of a loaded file holds, as a `ParsedFold`. A non-Forever interface
/// is another game's file, never a skip. A courier: the items go as the addon wrote them, and
/// the site checks their grammar; a `ruleset` with a control character is dropped alone rather
/// than take the whole fold down with it, exactly as `faction` already is.
///
/// A fold with no realm goes up only with its `server`, which goldcap.gg files under the realm it
/// learned for it; with neither it is skipped, never filed under a guessed realm: a region has
/// several Forever realms, and the Companion keeps none the player picked.
fn parse_scan(lua: &Lua, slot: &str) -> ParsedFold {
    use crate::savedvars::{flag, opt_int, opt_string};
    let Ok(Value::Table(db)) = lua.globals().get::<Value>("GoldCapDB") else { return ParsedFold::Absent };
    let Ok(Value::Table(c)) = db.get::<Value>("client") else { return ParsedFold::Absent };
    let Some(interface) = opt_int(&c, "interface").filter(|i| is_forever_interface(*i)) else {
        return ParsedFold::Absent;
    };
    let Ok(Value::Table(scan)) = db.get::<Value>("foreverScan") else { return ParsedFold::Absent };
    let Ok(Value::Table(f)) = scan.get::<Value>(slot) else { return ParsedFold::Absent };

    let at = opt_int(&f, "at");
    let skip = |why| ParsedFold::Skipped { at: at.unwrap_or(0), why };
    let build = opt_string(&c, "build").map(|b| b.trim().to_string()).filter(|b| crate::savedvars::is_valid_passport_build(b));
    let (Some(build), Some(region_id)) = (build, opt_int(&c, "regionId").filter(|r| (1..=999).contains(r))) else {
        return skip(FoldSkip::Client);
    };
    let (Some(v), Some(at), Some(source), Some(item_count), Some(region), Some(fold_build), Some(fold_interface)) = (
        opt_int(&f, "v"),
        at,
        opt_string(&f, "source"),
        opt_int(&f, "itemCount"),
        opt_int(&f, "region"),
        opt_string(&f, "build"),
        opt_int(&f, "interface"),
    ) else {
        let missing_int = ["v", "at", "itemCount", "region", "interface"].into_iter().find(|k| opt_int(&f, k).is_none());
        let field = missing_int.unwrap_or(if opt_string(&f, "source").is_none() { "source" } else { "build" });
        return skip(FoldSkip::Missing(field));
    };
    let realm = opt_string(&f, "realm").map(|r| r.trim().to_string()).unwrap_or_default();
    let server = opt_string(&f, "server").filter(|s| (1..=10).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()));
    let items = read_items(&f);
    // `at` mirrors the server's own bounds: positive, and no more than ten years from now — a
    // NaN or an out-of-range Lua number saturates through `opt_int`'s `as i64` cast to a value
    // far outside this window anyway, so no separate finiteness check is needed.
    let why = if realm.is_empty() && server.is_none() {
        Some(FoldSkip::NoRealm)
    } else if realm.chars().count() > 64 {
        Some(FoldSkip::RealmTooLong)
    } else if items.is_empty() {
        Some(FoldSkip::NoItems)
    } else if items.len() > MAX_ITEMS {
        Some(FoldSkip::TooManyItems(items.len()))
    } else if !SOURCES.contains(&source.as_str()) {
        Some(FoldSkip::UnknownSource(source.clone()))
    } else if at <= 0 || (at - crate::luafile::now_unix()).abs() > FOLD_MAX_CLOCK_SKEW_SECS {
        Some(FoldSkip::BadTime)
    } else {
        None
    };
    if let Some(why) = why {
        return skip(why);
    }
    ParsedFold::Upload(Box::new(ForeverUpload {
        client: ForeverClient { interface, build, region_id },
        fold: ForeverFold {
            v,
            at,
            source,
            rows: opt_int(&f, "rows"),
            item_count,
            partial: flag(&f, "partial").then_some(true),
            region,
            realm,
            server,
            faction: opt_string(&f, "faction").filter(|x| FACTIONS.contains(&x.as_str())),
            ruleset: opt_string(&f, "ruleset")
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty() && r.chars().count() <= 32 && !has_control_char(r)),
            build: fold_build,
            interface: fold_interface,
            items,
        },
    }))
}

/// `parse_forever_fold`, as just the upload: the specs' shorthand.
#[cfg(test)]
pub fn parse_forever_upload(source: &str) -> Result<Option<ForeverUpload>, String> {
    Ok(match parse_forever_fold(source)? {
        ParsedFold::Upload(up) => Some(*up),
        _ => None,
    })
}

pub const API_BASE: &str = "https://api.goldcap.gg";
pub const STATE_FILE_NAME: &str = "forever.json";

#[derive(Debug, Clone, PartialEq)]
pub enum UploadOutcome {
    /// The site has had its say about this fold; it is never sent again (Decision E5).
    /// `market`: the market the fold was filed under — only ever set from an `accepted` or
    /// `duplicate` answer (fix round 1 M7). E6 wants the latest *accepted* fold's market; a
    /// `quarantined` or `rejected` answer can name a market that is not this install's own (a
    /// stale fold from another character's realm), and must not switch it.
    /// `note`: what the Status screen should tell the player, when anything.
    /// `impact`: what the accepted scan changed on its market — `(updated, only_yours,
    /// first_on_market)` — only from an `accepted` or `duplicate` answer that carried it whole.
    /// Anything malformed, or an old site that sends none, is `None`, never a wrong number.
    /// `realm`: the realm an `accepted` or `duplicate` answer filed the fold under, when it names
    /// one — what the card shows for a fold the game named no realm in.
    /// `refused`: a `rejected` answer's reason, for the log.
    Done {
        market: Option<String>,
        realm: Option<String>,
        note: Option<String>,
        impact: Option<(u32, u32, bool)>,
        refused: Option<String>,
    },
    /// The token itself was refused (401): nothing decided about this fold, so it is retried
    /// next tick like any other unresolved answer — but distinct from `Retry` so the caller can
    /// stop telling the addon this install uploads until a later attempt actually succeeds
    /// (fix round 1 M8).
    Unauthorized,
    /// Nothing decided: the next tick sends it again.
    Retry(String),
}

pub const UNKNOWN_REALM_TEXT: &str = "goldcap.gg does not know your realm yet. It will as soon as another player on it scans, or after you play a character the game named the realm for.";

/// A `pending_market` answer (200, terminal): goldcap.gg kept a scan that named no realm and files
/// it itself once it knows the server's market. Not an error, and nothing to resend.
pub const PENDING_MARKET_TEXT: &str = "Scan accepted, waiting to be matched to your market. goldcap.gg counts it as soon as it is.";

fn note_for(status: &str, reason: Option<&str>) -> Option<String> {
    match (status, reason) {
        ("pending_market", _) => Some(PENDING_MARKET_TEXT.into()),
        ("quarantined", Some("unlinked")) => Some("Link Battle.net on goldcap.gg for your scans to count in public prices".into()),
        ("quarantined", Some(_)) => Some("Your scans are not counted in public prices right now".into()),
        ("rejected", Some("stale")) => Some("The last scan was over a day old when it was sent".into()),
        ("rejected", Some("unknown_realm")) => Some(UNKNOWN_REALM_TEXT.into()),
        ("rejected", Some(r)) => Some(format!("goldcap.gg refused the last scan ({r})")),
        ("rejected", None) => Some("goldcap.gg refused the last scan".into()),
        _ => None,
    }
}

/// A realm name the site's answer carries, held to the fold's own rules.
fn answer_realm(body: &serde_json::Value) -> Option<String> {
    let r = body["realm"].as_str()?.trim();
    (!r.is_empty() && r.chars().count() <= 64 && !has_control_char(r)).then(|| r.to_string())
}

/// The site's `impact` object, read strictly: `updated` and `onlyYours` whole non-negative
/// numbers that fit u32, `onlyYours <= updated`, `firstOnMarket` a bool. One thing off and the
/// whole object is dropped — the Status card would rather say nothing than a wrong number.
fn read_impact(body: &serde_json::Value) -> Option<(u32, u32, bool)> {
    let impact = body.get("impact")?;
    let updated = u32::try_from(impact.get("updated")?.as_u64()?).ok()?;
    let only_yours = u32::try_from(impact.get("onlyYours")?.as_u64()?).ok()?;
    let first = impact.get("firstOnMarket")?.as_bool()?;
    (only_yours <= updated).then_some((updated, only_yours, first))
}

/// Posts one scan to `url` under the pairing token, with the Forever passport as `X-GoldCap-Client`
/// (plan 2a Task 3): the answer's code and body (`Null` when it is not JSON), or why none came.
async fn post_scan(client: &reqwest::Client, url: String, token: &str, up: &ForeverUpload) -> Result<(u16, serde_json::Value), String> {
    let res = client
        .post(url)
        .bearer_auth(token)
        .header(crate::upload::CLIENT_HEADER, format!("{}/{}", up.client.interface, up.client.build))
        .json(up)
        .send()
        .await
        .map_err(|e| crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT))?;
    Ok((res.status().as_u16(), res.json().await.unwrap_or(serde_json::Value::Null)))
}

/// Sends one fold to `POST {base}/v1/forever/scans`.
pub async fn upload_fold(client: &reqwest::Client, base: &str, token: &str, up: &ForeverUpload) -> UploadOutcome {
    let (code, body) = match post_scan(client, format!("{base}/v1/forever/scans"), token, up).await {
        Ok(answered) => answered,
        Err(why) => return UploadOutcome::Retry(why),
    };
    let status = body["status"].as_str();
    let market = status
        .filter(|s| matches!(*s, "accepted" | "duplicate"))
        .and_then(|_| body["market"].as_str())
        .map(str::to_string);
    let filed = status.is_some_and(|s| matches!(s, "accepted" | "duplicate"));
    let impact = filed.then(|| read_impact(&body)).flatten();
    let realm = filed.then(|| answer_realm(&body)).flatten();
    let reason = body["reason"].as_str();
    match code {
        // A captive portal or a proxy's own error page can answer 200 with a body that carries
        // no `status` at all — that is not the site having its say, so the fold is retried
        // rather than silently marked sent and lost (fix round 1 M4).
        200 if status.is_none() => UploadOutcome::Retry("200 without a status".into()),
        200 | 422 => UploadOutcome::Done {
            market,
            realm,
            note: note_for(status.unwrap_or(""), reason),
            impact,
            refused: (status == Some("rejected")).then(|| reason.unwrap_or("no reason").to_string()),
        },
        400 | 409 | 413 => {
            let error = body["error"].as_str().unwrap_or("unknown");
            UploadOutcome::Done {
                market: None,
                realm: None,
                note: Some(format!("goldcap.gg refused the last scan ({error})")),
                impact: None,
                refused: Some(format!("{code} {error}")),
            }
        }
        401 => UploadOutcome::Unauthorized,
        _ => UploadOutcome::Retry(format!("status {code}")),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlackwaterOutcome {
    /// The site has had its say, in its own words for the log: this scan is never sent again.
    Done(String),
    /// Nothing decided: the next tick sends it again. A 401 too, and it never unpairs the install: a
    /// site from before this route (a rollback) answers one to every path it does not know. The home
    /// scan and the other uploads show a token that is really refused.
    Retry(String),
}

/// Sends one scan of Blackwater to `POST {base}/v1/forever/blackwater-scans`. The answer is only
/// ever a log line: Blackwater is not the player's own auction house, so no market is read from it.
pub async fn upload_blackwater(client: &reqwest::Client, base: &str, token: &str, up: &ForeverUpload) -> BlackwaterOutcome {
    let (code, body) = match post_scan(client, format!("{base}/v1/forever/blackwater-scans"), token, up).await {
        Ok(answered) => answered,
        Err(why) => return BlackwaterOutcome::Retry(why),
    };
    match (code, body["status"].as_str()) {
        (200 | 422, Some(status)) => BlackwaterOutcome::Done(format!("{status} {}", body["reason"].as_str().unwrap_or("")).trim_end().into()),
        (200, None) => BlackwaterOutcome::Retry("200 without a status".into()),
        (400 | 404 | 409 | 413 | 422, _) => BlackwaterOutcome::Done(format!("{code} {}", body["error"].as_str().unwrap_or("")).trim_end().into()),
        _ => BlackwaterOutcome::Retry(format!("status {code}")),
    }
}

/// What `GET /v1/addon/forever-market` is asked about: the newest fold's own market facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketKey {
    pub region: i64,
    pub server: Option<String>,
    pub realm: String,
    pub faction: Option<String>,
}

impl MarketKey {
    fn of(fold: &ForeverFold) -> Self {
        MarketKey { region: fold.region, server: fold.server.clone(), realm: fold.realm.clone(), faction: fold.faction.clone() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MarketLookup {
    Found { market: String, realm: Option<String> },
    /// 404 `unknown_market`, 400 `bad_request` or another answer that would come out the same:
    /// asked again only when the fold changes or the app starts again.
    Unknown(String),
    /// goldcap.gg was not reached, or was briefly unwell (5xx, 429): asked again next tick.
    Failed(String),
}

/// Everyone's market for a fold, without a token: `GET {base}/v1/addon/forever-market`.
pub async fn lookup_market(client: &reqwest::Client, base: &str, key: &MarketKey) -> MarketLookup {
    let mut query = vec![("region", key.region.to_string())];
    query.extend(key.server.clone().map(|v| ("server", v)));
    query.extend(key.faction.clone().map(|v| ("faction", v)));
    if !key.realm.is_empty() {
        query.push(("realm", key.realm.clone()));
    }
    let resp = match client.get(format!("{base}/v1/addon/forever-market")).query(&query).send().await {
        Ok(r) => r,
        Err(e) => return MarketLookup::Failed(crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT)),
    };
    let code = resp.status().as_u16();
    if code >= 500 || code == 429 {
        return MarketLookup::Failed(format!("status {code}"));
    }
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    match (code, body["market"].as_str().filter(|m| !m.is_empty())) {
        (200, Some(market)) => MarketLookup::Found { market: market.to_string(), realm: answer_realm(&body) },
        (200, None) => MarketLookup::Unknown("200 without a market".into()),
        _ => MarketLookup::Unknown(format!("status {code} {}", body["error"].as_str().unwrap_or(""))),
    }
}

/// Install dir → the fold key asked this process without a market for it.
fn unanswered() -> &'static std::sync::Mutex<std::collections::HashMap<String, MarketKey>> {
    static ASKED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, MarketKey>>> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// An install with no market from an upload answer (unpaired, or nothing accepted yet) learns it
/// from its newest fold, so everyone's prices come back without pairing. An upload answer always
/// wins; a looked-up market is asked for again only when the fold's market facts change, or on
/// the next app start after goldcap.gg could not name one.
async fn learn_market(
    client: &reqwest::Client,
    base: &str,
    entry: &mut InstallState,
    install_key: &str,
    key: &MarketKey,
    logger: &crate::logging::Logger,
) {
    let from_upload = entry.market.is_some() && entry.market_lookup.is_none();
    if from_upload || entry.market_lookup.as_ref() == Some(key) {
        return;
    }
    if unanswered().lock().unwrap_or_else(|p| p.into_inner()).get(install_key) == Some(key) {
        return;
    }
    let found = lookup_market(client, base, key).await;
    if !matches!(found, MarketLookup::Found { .. }) && entry.market_lookup.take().is_some() {
        // Looked up for another fold (another server or faction): not this one's prices.
        entry.market = None;
        entry.realm = None;
        entry.faction = None;
    }
    match found {
        MarketLookup::Found { market, realm } => {
            logger.info(&format!("forever market for {install_key}: {market}"));
            unanswered().lock().unwrap_or_else(|p| p.into_inner()).remove(install_key);
            entry.realm = realm.or_else(|| Some(key.realm.clone()).filter(|r| !r.is_empty()));
            entry.market = Some(market);
            entry.faction = key.faction.clone();
            entry.market_lookup = Some(key.clone());
        }
        MarketLookup::Unknown(why) => {
            logger.info(&format!("forever market for {install_key}: not known yet ({why})"));
            unanswered().lock().unwrap_or_else(|p| p.into_inner()).insert(install_key.to_string(), key.clone());
        }
        MarketLookup::Failed(why) => logger.error(&format!("forever market for {install_key}: will retry ({why})")),
    }
}

/// How many auction houses' prices an install is given: the last one scanned and two more.
pub const MARKETS_KEPT: usize = 3;
/// A market not scanned for this long is no longer written.
pub const MARKET_KEEP_SECS: i64 = 14 * 24 * 3600;
/// The prices beside the last market's are asked for on the scheduled sync (every 30 minutes), not
/// on every /reload in between.
pub const OTHER_MARKETS_EVERY_SECS: i64 = 25 * 60;
/// After an ask that brought nothing, the next one waits this long.
pub const OTHER_MARKETS_RETRY_SECS: i64 = 5 * 60;
/// All of a tick's asks for them together: nothing else syncs meanwhile.
const OTHER_MARKETS_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// A market a scan of this install was filed under, and when its newest scan was made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedMarket {
    pub market: String,
    pub at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstallState {
    pub market: Option<String>,
    /// The markets scanned here, newest first: a player of both factions, or of two realms, gets
    /// the prices of each (`other_markets`).
    pub markets: Vec<ScannedMarket>,
    /// The form (`addon_folder::data_format`) of the prices in the file, when it was written for an
    /// addon that looks through several markets': what `read_back` may take from it.
    pub file_format: Option<u16>,
    /// The fold `market` was looked up for (`learn_market`); `None` when `market` came from an
    /// upload answer, which always wins, or there is none.
    pub market_lookup: Option<MarketKey>,
    /// The realm and faction the last *accepted or duplicate* fold named — same rule as
    /// `market` (fix round 1 M7): a quarantined or rejected answer can carry a stale fold's
    /// realm and must not overwrite what a good fold last said. For the Status screen's
    /// Forever card ("realm · faction"), computed here rather than parsed back out of `market`
    /// (a URL slug) in JS.
    pub realm: Option<String>,
    pub faction: Option<String>,
    pub last_scan_at: Option<i64>,
    pub last_sent_at: Option<i64>,
    /// How many items the last *sent* fold carried — the Status screen's "scan uploaded <age> ·
    /// <items> items" line. Set alongside `last_sent_at`, so the two always describe the same
    /// fold.
    pub sent_items: Option<u32>,
    pub note: Option<String>,
    /// `note` says the last scan was kept and waits for its market (`pending_market`): news, not
    /// an error, so the card does not show it as one.
    pub waiting: bool,
    pub crowd_items: Option<u32>,
    pub crowd_ts: Option<i64>,
    /// When this install's `AppData.lua` last actually carried a `foreverString` — distinct
    /// from `crowd_ts` (the site's own snapshot time for that payload): this is local write
    /// time, what "Everyone's prices written to the addon <age>" on the Status screen means.
    pub crowd_written_at: Option<i64>,
    /// The last upload attempt got a 401: the token is no longer good, so `AppData.lua` must
    /// say `foreverUpload = false` until a fresh upload actually succeeds — the addon's "shared
    /// on your next /reload" line must not lie about a revoked token (fix round 1 M8).
    pub unauthorized: bool,
    /// What the last *sent* fold changed on its market, for the Status card. Set on every `Done`
    /// (None when the answer carried no numbers), so the card never shows an older scan's
    /// numbers under a newer "Scan uploaded" line — the rule `sent_items` follows.
    pub impact: Option<ScanImpact>,
    /// The newest scan in this install was not sent, in the player's words: why, and what to
    /// do. Worked out again every tick, so it clears once a good scan comes.
    pub skipped: Option<String>,
    /// The token `unauthorized` was set for (`token_print`). A tick under another token (a new
    /// pairing, or none) clears the flag, so pairing again is never stuck behind a refusal that
    /// only a new scan would have lifted.
    pub refused_token: Option<String>,
    /// A scan in this install is on disk and could not be sent this tick (goldcap.gg was not
    /// reached, or answered 5xx or 429): it goes with a later tick.
    pub scan_waits: bool,
    /// The Pro gear list, as the last tick left it. `None` when it was not asked for: not paired,
    /// or no prices for everyone to send it with.
    pub gear: Option<GearStatus>,
    /// A print of what this install's `AppData.lua` carries apart from its write time (the prices
    /// string and the scan results), and when that last changed.
    pub content_print: Option<String>,
    pub content_changed_at: Option<i64>,
    /// What the addon carries changed after WoW last saved this install's SavedVariables (its last
    /// /reload or logout), so a game that is running has likely not loaded it yet.
    pub reload_for_prices: bool,
}

/// What became of the Pro gear list for one install on the last tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GearState {
    /// The site sent the list (or confirmed it with a 304) and it went into the addon.
    Pro,
    /// 403: the account is not Pro.
    NotPro,
    /// 404: there is no list for this market.
    NoList,
    /// goldcap.gg could not be reached, answered 5xx or rate-limited: the last list went into the
    /// addon again, `fetched_at` says from when.
    Kept,
    /// 401: goldcap.gg refused the token.
    Unpaired,
    /// No list went into the addon this time: an outage with nothing kept, an answer that fails
    /// the check, or a list that would take the prices string past the addon's limit.
    Failed,
}

/// The Status card's gear line for one install.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GearStatus {
    pub state: GearState,
    /// Pieces on the list written into the addon (`Pro` and `Kept` only).
    pub items: Option<u32>,
    /// When `AppData.lua` last carried the list (`Pro` and `Kept` only).
    pub written_at: Option<i64>,
    /// When goldcap.gg last sent or confirmed the list (`Pro` and `Kept` only).
    pub fetched_at: Option<i64>,
}

/// A short print of a token, kept beside `unauthorized` instead of the token itself.
pub fn token_print(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// goldcap.gg refused `print`'s token for this install.
fn refuse(entry: &mut InstallState, print: &str) {
    entry.unauthorized = true;
    entry.refused_token = Some(print.to_string());
}

/// A print of what `AppData.lua` carries for the addon, without its write time.
fn content_print(forever_string: Option<&str>, impacts: &[ScanImpact]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(forever_string.unwrap_or("").as_bytes());
    hasher.update(serde_json::to_vec(impacts).unwrap_or_default());
    hasher.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// What one accepted scan changed on its market, as goldcap.gg counted it at receipt. `at` is
/// the fold's own `at`: the key the addon matches its own scan by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanImpact {
    pub at: i64,
    pub sent_at: i64,
    pub updated: u32,
    pub only_yours: u32,
    pub first: bool,
    pub realm: String,
    pub faction: Option<String>,
}

/// One row of the Status screen's game list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameStatus {
    pub folder: String,
    pub game: crate::games::GameKind,
    #[serde(flatten)]
    pub state: InstallState,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ForeverState {
    /// SavedVariables path → the keys of BUY purchases goldcap.gg has taken from that file (BUY 2.0).
    /// Only keys still in the file are kept, so this never outgrows the file.
    pub purchases_sent: BTreeMap<String, std::collections::BTreeSet<String>>,
    /// SavedVariables path → the file's (mtime, length) when every purchase in it had been sent:
    /// an unchanged file is not parsed again for purchases.
    pub purchase_stamps: BTreeMap<String, (i64, u64)>,
    /// SavedVariables path → the fingerprints of ledger rows and gold readings goldcap.gg has taken
    /// from that file (the Forever ledger). Only prints still in the file are kept.
    #[serde(default)]
    pub ledger_sent: BTreeMap<String, std::collections::BTreeSet<String>>,
    /// SavedVariables path → the file's (mtime, length) when everything in it had been sent to the
    /// Forever ledger.
    #[serde(default)]
    pub ledger_stamps: BTreeMap<String, (i64, u64)>,
    /// SavedVariables path → the trainers and merchants goldcap.gg has taken from that file, each
    /// (`t:<npc>` or `v:<npc>`) with the visit time it was taken at. Only npcs still in the file
    /// are kept.
    #[serde(default)]
    pub sources_sent: BTreeMap<String, BTreeMap<String, i64>>,
    /// SavedVariables path → the file's (mtime, length) when every trainer and merchant in it had
    /// been sent.
    #[serde(default)]
    pub sources_stamps: BTreeMap<String, (i64, u64)>,
    /// SavedVariables path → the prints (`forever_owned_lots::lot_print`) of the auctions
    /// goldcap.gg has taken from that file. Only prints still in the file are kept.
    #[serde(default)]
    pub owned_lots_sent: BTreeMap<String, std::collections::BTreeSet<String>>,
    /// SavedVariables path → the file's (mtime, length) when every auction in it had been sent.
    #[serde(default)]
    pub owned_lots_stamps: BTreeMap<String, (i64, u64)>,
    /// SavedVariables path → the holdings goldcap.gg has taken from that file: each place's readAt
    /// and the newest send time. Only places still in the file are kept.
    #[serde(default)]
    pub holdings_sent: BTreeMap<String, crate::holdings::HoldingsSent>,
    /// SavedVariables path → the file's (mtime, length) when all its holdings had been sent.
    #[serde(default)]
    pub holdings_stamps: BTreeMap<String, (i64, u64)>,
    /// SavedVariables path → the loot generations seen with rows in that file, each
    /// (`<install id>:<gen>`) with a print of what goldcap.gg took of it (empty until it took it)
    /// and the region and build the file gave it. Only generations still in the file are kept.
    #[serde(default)]
    pub loot_sent: BTreeMap<String, BTreeMap<String, crate::forever_loot::LootSent>>,
    /// SavedVariables path → the file's (mtime, length) when every loot generation in it had been
    /// sent.
    #[serde(default)]
    pub loot_stamps: BTreeMap<String, (i64, u64)>,
    /// SavedVariables path → the prints (`forever_loot::print`) of the names and instances
    /// goldcap.gg has taken from that file. Only prints still in the file are kept.
    #[serde(default)]
    pub names_sent: BTreeMap<String, std::collections::BTreeSet<String>>,
    /// SavedVariables path → the file's (mtime, length) when every name in it had been sent.
    #[serde(default)]
    pub names_stamps: BTreeMap<String, (i64, u64)>,
    /// SavedVariables path → the prints of the farm sessions goldcap.gg has taken from that file.
    /// Only prints still in the file are kept.
    #[serde(default)]
    pub farm_sent: BTreeMap<String, std::collections::BTreeSet<String>>,
    /// SavedVariables path → the file's (mtime, length) when every farm session in it had been sent.
    #[serde(default)]
    pub farm_stamps: BTreeMap<String, (i64, u64)>,
    /// SavedVariables path → the fold `at` the site has had its say about.
    pub sent: BTreeMap<String, i64>,
    /// SavedVariables path → the `at` of the Blackwater scan the site has had its say about.
    #[serde(default)]
    pub blackwater_sent: BTreeMap<String, i64>,
    /// SavedVariables path → the `at` of the skipped fold already logged, so the log says why
    /// once per fold, not every tick.
    #[serde(default)]
    pub skips: BTreeMap<String, i64>,
    /// Install dir → what the Forever leg knows about it.
    pub installs: BTreeMap<String, InstallState>,
    /// Every game folder the last tick found, for the Status screen.
    pub games: Vec<GameStatus>,
    /// SavedVariables path → the last scan result for that file (one WoW account), as
    /// `foreverImpact` for the addon. Removed when the last answer for the file had no numbers.
    pub impacts: BTreeMap<String, ScanImpact>,
}

impl ForeverState {
    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Atomic (temp + rename): `get_status` reads this file every 5 s, so a torn write would
    /// flash the games list empty, and a crash mid-write would lose `sent`, re-sending every
    /// current fold once (fix round 1 M1).
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::from)?;
        crate::luafile::write_atomic(path, &text)
    }
}

/// Older than this by its own scan time, and the addon's tooltip would print a days-old price as
/// "AH value": the site sends nothing older (plan 2a D15), and the companion writes nothing older.
pub const CROWD_MAX_AGE_SECS: i64 = 72 * 3600;
/// The site builds at most 2,000,000 characters (plan 2a Task 9).
pub const CROWD_MAX_BYTES: usize = 4 * 1024 * 1024;

impl InstallState {
    /// A scan made at `at` was filed under `market`.
    fn scanned(&mut self, market: &str, at: i64) {
        match self.markets.iter_mut().find(|m| m.market == market) {
            Some(m) => m.at = m.at.max(at),
            None => self.markets.push(ScannedMarket { market: market.to_string(), at }),
        }
        self.markets.sort_by_key(|m| std::cmp::Reverse(m.at));
        // One more than is written: `market`, the last one sent, need not be the newest scan.
        self.markets.truncate(MARKETS_KEPT + 1);
    }

    /// The markets whose prices go beside the last one's (`market`), newest scan first.
    fn other_markets(&self, now: i64) -> Vec<String> {
        self.markets
            .iter()
            .filter(|m| Some(&m.market) != self.market.as_ref() && now - m.at <= MARKET_KEEP_SECS)
            .take(MARKETS_KEPT - usize::from(self.market.is_some()))
            .map(|m| m.market.clone())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrowdSummary {
    pub items: u32,
    pub ts: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeptCrowd {
    pub slug: String,
    /// The form it was asked for in (`addon_folder::data_format`).
    pub format: u16,
    pub body: String,
    pub etag: Option<String>,
    pub summary: CrowdSummary,
    /// When the site last sent this body or answered 304 for it.
    pub checked_at: i64,
}

/// `GCF1;<slug>;<regionId>;<realm>;<faction>;<ts>;I:…` for exactly this market, with items.
pub fn summarize_gcf1(body: &str, slug: &str) -> Result<CrowdSummary, String> {
    if body.len() > CROWD_MAX_BYTES {
        return Err("Forever prices too large".into());
    }
    let rest = body
        .strip_prefix(&format!("GCF1;{slug};"))
        .ok_or_else(|| format!("not the Forever prices of {slug}"))?;
    let fields: Vec<&str> = rest.splitn(5, ';').collect();
    let [_, _, _, ts, sections] = fields[..] else { return Err("Forever prices have no header".into()) };
    let ts: i64 = ts.parse().map_err(|_| "Forever prices have no time".to_string())?;
    let items = sections
        .split(';')
        .find_map(|s| s.strip_prefix("I:"))
        .map(|t| if t.is_empty() { 0 } else { t.split(',').count() as u32 })
        .unwrap_or(0);
    if items == 0 {
        return Err("Forever prices carried no items".into());
    }
    Ok(CrowdSummary { items, ts })
}

/// The realm name a `GCF1` header names, when it is a usable one.
fn gcf1_realm(body: &str) -> Option<String> {
    let r = body.split(';').nth(3)?.trim();
    (!r.is_empty() && r.chars().count() <= 64 && !has_control_char(r)).then(|| r.to_string())
}

/// Where an install's kept prices and gear list of one market are.
fn kept_key(install: &str, market: &str) -> String {
    format!("{install}\n{market}")
}

/// Drops what is kept for the install's markets but `markets`.
fn keep_only<T>(store: &std::sync::Mutex<std::collections::HashMap<String, T>>, install: &str, markets: &[&str]) {
    store.lock().unwrap_or_else(|p| p.into_inner()).retain(|key, _| match key.split_once('\n') {
        Some((i, market)) => i != install || markets.contains(&market),
        None => true,
    });
}

/// One market's prices for the addon: everyone's, and the Pro gear list after them while both fit
/// what the addon reads. The flag says whether the list went in.
fn with_gear(market: &str, body: &str, gear: Option<&str>, logger: &crate::logging::Logger) -> (String, bool) {
    match gear {
        Some(g) if body.len() + 1 + g.len() <= FOREVER_STRING_MAX_BYTES => (format!("{body};{g}"), true),
        Some(g) => {
            logger.error(&format!(
                "forever gear {market}: not written, {} + 1 + {} bytes is over the addon's {FOREVER_STRING_MAX_BYTES}",
                body.len(),
                g.len()
            ));
            (body.to_string(), false)
        }
        None => (body.to_string(), false),
    }
}

/// What the addon gets of `markets` from what is kept, without asking the site; a market with
/// nothing kept, or only prices too old to write, is left out.
fn kept_strings(
    store: &std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>>,
    install: &str,
    markets: &[String],
    format: u16,
    token: &str,
    logger: &crate::logging::Logger,
    now: i64,
) -> Vec<String> {
    let crowds = store.lock().unwrap_or_else(|p| p.into_inner());
    let gears = kept_gear_store().lock().unwrap_or_else(|p| p.into_inner());
    markets
        .iter()
        .filter_map(|market| {
            let key = kept_key(install, market);
            let crowd = crowds.get(&key).filter(|k| k.format <= format && now - k.summary.ts <= CROWD_MAX_AGE_SECS)?;
            let gear = gears.get(&key).filter(|g| !token.is_empty() && g.token == token && now - g.fetched_at <= GEAR_KEEP_SECS);
            Some(with_gear(market, &crowd.body, gear.map(|g| g.body.as_str()), logger).0)
        })
        .collect()
}

/// Kept Forever payloads, by install dir and market (`kept_key`), for the life of the process.
pub fn kept_crowd_store() -> &'static std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>> {
    static KEPT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>>> = std::sync::OnceLock::new();
    KEPT.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// One install's prices-back leg: revalidate or fetch `GET {base}/v1/forever/addon-data?market=`, in the
/// newest form the installed addon reads (`format`; the first is asked for without naming it), keep the
/// last good body, and hand back the body to write with its summary — or None when
/// nothing is kept, or what is kept is older than CROWD_MAX_AGE_SECS. A body kept in an older form than
/// the addon now reads is never revalidated, only written while the site cannot be reached: an addon
/// reads the forms before its own. One kept in a newer form (the player went back to an older addon) is
/// forgotten: that addon would skip the sales per version and price a piece by all of them together.
/// Never an error: a failure is a log line.
#[allow(clippy::too_many_arguments)]
pub async fn refresh_crowd_at(
    client: &reqwest::Client,
    base: &str,
    store: &std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>>,
    install_key: &str,
    slug: &str,
    format: u16,
    logger: &crate::logging::Logger,
    now: i64,
) -> Option<(String, CrowdSummary)> {
    let previous = store
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(install_key)
        .filter(|k| k.slug == slug && k.format <= format);
    let etag = previous.as_ref().filter(|k| k.format == format).and_then(|k| k.etag.clone());
    let mut request = client
        .get(format!("{base}/v1/forever/addon-data"))
        .query(&[("market", slug)]);
    if format > crate::addon_folder::FIRST_DATA_FORMAT {
        request = request.query(&[("format", format)]);
    }
    let fetched =
        crate::region::fetch_capped(request, std::time::Duration::from_secs(60), etag.as_deref()).await;
    let kept = match fetched {
        Ok(crate::region::Fetched::Fresh { body, etag }) => match summarize_gcf1(&body, slug) {
            Ok(summary) => Some(KeptCrowd { slug: slug.to_string(), format, body, etag, summary, checked_at: now }),
            Err(e) => {
                logger.error(&format!("forever prices {slug}: {e}"));
                previous
            }
        },
        Ok(crate::region::Fetched::NotModified) => previous.map(|k| KeptCrowd { checked_at: now, ..k }),
        Err(e) => {
            logger.error(&format!("forever prices {slug} failed: {e}"));
            previous
        }
    };
    let write = kept
        .as_ref()
        .filter(|k| now - k.summary.ts <= CROWD_MAX_AGE_SECS)
        .map(|k| (k.body.clone(), k.summary));
    if let Some(k) = kept {
        store.lock().unwrap_or_else(|p| p.into_inner()).insert(install_key.to_string(), k);
    }
    write
}

/// The site sends one `G` section of at most this many bytes: a longer body is not its answer.
pub const GEAR_MAX_BYTES: usize = 23_000;
/// The addon refuses a `foreverString` longer than this (`GC.ImportString.FOREVER_MAX_LEN`, Lua's
/// `#`, so bytes), and then loses every price, not just the gear list.
pub const FOREVER_STRING_MAX_BYTES: usize = 2_000_000;
/// A kept gear list goes on being written through a site that cannot be reached, answers 5xx or
/// rate-limits (429) for at most this long since the site last sent it or confirmed it with a 304.
pub const GEAR_KEEP_SECS: i64 = 24 * 3600;

/// One install's last good gear list, for the life of the process. Only ever reused for the same
/// market and the same token: another market, or a re-pair to another account, starts over.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptGear {
    pub slug: String,
    pub token: String,
    pub body: String,
    pub etag: Option<String>,
    /// When the site last sent this body or answered 304 for it.
    pub fetched_at: i64,
}

/// `s` is 1 to `max` ASCII digits.
fn is_digits(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

/// `t` is `=`-separated runs of ASCII digits, one per width in `widths`, each at most that long.
fn is_gear_token(t: &str, widths: &[usize]) -> bool {
    let parts: Vec<&str> = t.split('=').collect();
    parts.len() == widths.len() && parts.iter().zip(widths).all(|(p, w)| is_digits(p, *w))
}

/// The site's `G` section exactly: `G:<buyPct>=<postPct>=<holdDays>[,<id>=<usual>=<buy>=<post>]*`,
/// in whole copper, at most GEAR_MAX_BYTES, and no quote, backslash or control character. Nothing
/// is trimmed here (`refresh_gear_at` drops trailing ASCII whitespace first): a newline, comma or
/// `;` fails like any other stray byte. The error says why, never what the body held.
pub fn check_gear(body: &str) -> Result<(), String> {
    if body.len() > GEAR_MAX_BYTES {
        return Err(format!("{} bytes, over the {GEAR_MAX_BYTES} byte cap", body.len()));
    }
    if body.chars().any(|c| matches!(c, '\'' | '"' | '\\') || c.is_control()) {
        return Err(format!("a quote, backslash or control character in {} bytes", body.len()));
    }
    let Some(rest) = body.strip_prefix("G:") else {
        return Err(format!("not a G section ({} bytes)", body.len()));
    };
    let mut tokens = rest.split(',');
    if !tokens.next().is_some_and(|rule| is_gear_token(rule, &[3, 3, 2])) {
        return Err(format!("no rule it can read ({} bytes)", body.len()));
    }
    if !tokens.all(|item| is_gear_token(item, &[9, 12, 12, 12])) {
        return Err(format!("an item it cannot read ({} bytes)", body.len()));
    }
    Ok(())
}

/// What `refresh_gear_at` made of one ask: the `G` section to write, if any, what became of the
/// list, and when the site last sent or confirmed the one handed back.
#[derive(Debug, Clone, PartialEq)]
pub struct GearAnswer {
    pub body: Option<String>,
    pub state: GearState,
    pub fetched_at: Option<i64>,
}

impl GearAnswer {
    #[cfg(test)]
    fn none(state: GearState) -> Self {
        GearAnswer { body: None, state, fetched_at: None }
    }
}

/// How many pieces a checked `G` section lists: one per comma, after the rule.
pub fn gear_pieces(body: &str) -> u32 {
    body.matches(',').count() as u32
}

/// Kept gear lists, by install dir and market (`kept_key`), for the life of the process.
pub fn kept_gear_store() -> &'static std::sync::Mutex<std::collections::HashMap<String, KeptGear>> {
    static KEPT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, KeptGear>>> = std::sync::OnceLock::new();
    KEPT.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// One install's Pro gear list: revalidate or fetch `GET {base}/v1/companion/forever-gear?market=`
/// under the token, keep the last good body, and hand back the `G` section to write after the
/// crowd body (or none), with what became of the list. 401, 403, 404, any other 4xx but 429 and a
/// body that fails `check_gear`
/// (after trailing ASCII whitespace is dropped) forget the kept list; a site that cannot be
/// reached, answers 5xx or rate-limits keeps it for GEAR_KEEP_SECS. Never an error: a failure is a
/// log line.
#[allow(clippy::too_many_arguments)]
pub async fn refresh_gear_at(
    client: &reqwest::Client,
    base: &str,
    store: &std::sync::Mutex<std::collections::HashMap<String, KeptGear>>,
    install_key: &str,
    slug: &str,
    token: &str,
    logger: &crate::logging::Logger,
    now: i64,
) -> GearAnswer {
    let previous = store
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(install_key)
        .filter(|k| k.slug == slug && k.token == token);
    let etag = previous.as_ref().and_then(|k| k.etag.clone());
    let request = client
        .get(format!("{base}/v1/companion/forever-gear"))
        .query(&[("market", slug)])
        .bearer_auth(token);
    let fetched = crate::region::fetch_capped(request, crate::sync::CLIENT_TIMEOUT, etag.as_deref()).await;
    let (kept, state) = match fetched {
        Ok(crate::region::Fetched::Fresh { body, etag }) => {
            // A hop on the way may end the body with a line break: trailing ASCII whitespace goes,
            // whitespace anywhere else still fails the check.
            let body = body.trim_end_matches(|c: char| c.is_ascii_whitespace());
            match check_gear(body) {
                Ok(()) => {
                    logger.info(&format!("forever gear {slug}: {} items", gear_pieces(body)));
                    (
                        Some(KeptGear { slug: slug.to_string(), token: token.to_string(), body: body.to_string(), etag, fetched_at: now }),
                        GearState::Pro,
                    )
                }
                Err(e) => {
                    logger.error(&format!("forever gear {slug}: not written ({e})"));
                    (None, GearState::Failed)
                }
            }
        }
        Ok(crate::region::Fetched::NotModified) => match previous {
            Some(k) => (Some(KeptGear { fetched_at: now, ..k }), GearState::Pro),
            None => {
                logger.error(&format!("forever gear {slug}: 304 with no list kept"));
                (None, GearState::Failed)
            }
        },
        // `fetch_capped` names any answer but 200 and 304 as "unexpected status <code>".
        Err(e) => match e.strip_prefix("unexpected status ").and_then(|c| c.trim().parse::<u16>().ok()) {
            Some(401) => {
                logger.error(&format!("forever gear {slug}: token refused (401)"));
                (None, GearState::Unpaired)
            }
            Some(403) => {
                logger.info(&format!("forever gear {slug}: not a Pro account (403)"));
                (None, GearState::NotPro)
            }
            Some(404) => {
                logger.info(&format!("forever gear {slug}: no list for this market (404)"));
                (None, GearState::NoList)
            }
            // A rate limit is an outage: it must not cost a Pro player the list.
            Some(code) if code < 500 && code != 429 => {
                logger.error(&format!("forever gear {slug}: not written (status {code})"));
                (None, GearState::Failed)
            }
            // A body over region.rs's own cap: an answer, not an outage.
            None if e.starts_with("region data ") => {
                logger.error(&format!("forever gear {slug}: not written (over the {GEAR_MAX_BYTES} byte cap)"));
                (None, GearState::Failed)
            }
            _ => {
                let kept = previous.filter(|k| now - k.fetched_at <= GEAR_KEEP_SECS);
                let note = if kept.is_some() { "; the last list is kept" } else { "" };
                logger.error(&format!("forever gear {slug} failed: {e}{note}"));
                let state = if kept.is_some() { GearState::Kept } else { GearState::Failed };
                (kept, state)
            }
        },
    };
    let answer = GearAnswer {
        body: kept.as_ref().map(|k| k.body.clone()),
        state,
        fetched_at: kept.as_ref().map(|k| k.fetched_at),
    };
    if let Some(k) = kept {
        store.lock().unwrap_or_else(|p| p.into_inner()).insert(install_key.to_string(), k);
    }
    answer
}

/// One tick's Forever leg, against goldcap.gg, remembering in `{state_dir}/forever.json`.
/// Runs after the retail `sync_once` in `sync::run_loop`, as its own passenger: it never touches
/// SyncStatus or the tray, and a failure is a log line (Decision E8).
pub async fn sync_forever(client: &reqwest::Client, config: &crate::config::Config, logger: &crate::logging::Logger, state_dir: &Path) {
    let _ = sync_forever_at(client, API_BASE, config, logger, &state_dir.join(STATE_FILE_NAME), kept_crowd_store(), crate::luafile::now_unix()).await;
}

pub async fn sync_forever_at(
    client: &reqwest::Client,
    base: &str,
    config: &crate::config::Config,
    logger: &crate::logging::Logger,
    state_path: &Path,
    store: &std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>>,
    now: i64,
) -> ForeverState {
    match crate::games::forever_root(config) {
        Some(root) => sync_forever_at_root(client, base, &root, config, logger, state_path, store, now).await,
        None => ForeverState::load_from(state_path),
    }
}

type ParsedCache = std::collections::HashMap<String, (i64, u64, (ParsedFold, ParsedFold))>;

/// (SavedVariables path → (mtime, byte length, the parse result)), for the life of the
/// process. Shared by every install: paths are absolute, so two installs never collide.
fn parsed_cache() -> &'static std::sync::Mutex<ParsedCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<ParsedCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(crate) fn file_stamp(path: &Path) -> Option<(i64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some((mtime, meta.len()))
}

/// `parse_scans`, cached by the file's (mtime, length): a tick where nothing on disk
/// changed since the fold was last looked at parses nothing at all — no read, no Lua interpreter
/// (fix round 1 M2). A file that cannot be stat'd or read right now is never cached, so the next
/// tick retries it; a file that parses to "no valid fold" (an unknown shape) IS cached as such,
/// so a genuinely bad file is not re-parsed every tick either.
fn parse_forever_fold_cached(file: &Path, logger: &crate::logging::Logger) -> Option<(ParsedFold, ParsedFold)> {
    let stamp = file_stamp(file)?;
    let file_key = file.to_string_lossy().into_owned();
    let cached = parsed_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&file_key)
        .filter(|(m, l, _)| (*m, *l) == stamp)
        .map(|(_, _, parsed)| parsed.clone());
    if cached.is_some() {
        return cached;
    }
    let src = std::fs::read_to_string(file).ok()?;
    let parsed = match parse_scans(&src) {
        Ok(v) => v,
        Err(e) => {
            logger.error(&format!("{}: not readable yet ({e})", file.display()));
            return None;
        }
    };
    parsed_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(file_key, (stamp.0, stamp.1, parsed.clone()));
    Some(parsed)
}

#[allow(clippy::too_many_arguments)]
pub async fn sync_forever_at_root(
    client: &reqwest::Client,
    base: &str,
    root: &Path,
    config: &crate::config::Config,
    logger: &crate::logging::Logger,
    state_path: &Path,
    store: &std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>>,
    now: i64,
) -> ForeverState {
    use crate::games::GameKind;
    let mut state = ForeverState::load_from(state_path);
    let retail = config.wow_retail_path.trim();
    let retail_dir = (!retail.is_empty()).then(|| std::path::PathBuf::from(retail));
    let games = crate::games::discover(root, retail_dir.as_deref());
    let mut pending: Vec<OthersDue> = Vec::new();
    let token = config.companion_token.trim().to_string();

    // Said in the log too: a player who sends it shows which of the three it is.
    if !games.iter().any(|g| g.kind == GameKind::Forever) {
        let folders = crate::games::forever_folders(root);
        let (names, root_shown) = (folders.join(", "), root.display());
        if !folders.is_empty() && crate::games::any_saved(root, &folders) {
            logger.info(&format!("forever: the GoldCap save in {names} under {root_shown} does not name its game"));
        } else if !folders.is_empty() {
            logger.info(&format!("forever: {names} under {root_shown} has no GoldCap save yet"));
        } else if !config.forever_root_is_retails() {
            logger.info(&format!("forever: no WoW: Forever client under {root_shown}"));
        }
    }

    // Never had a Forever install, and none exists now: behave exactly like 1.13.0 — no
    // forever.json is ever created, and the Status screen has no games list to show
    // (fix round 1 I1). A machine that once had one keeps its history even if that install is
    // gone this tick, same as retail's own stage rows keep their last-good state.
    if !games.iter().any(|g| g.kind == GameKind::Forever) && state.installs.is_empty() {
        return state;
    }

    let print = token_print(&token);
    for game in games.iter().filter(|g| g.kind == GameKind::Forever) {
        let key = game.dir.to_string_lossy().into_owned();
        if let Some(entry) = state.installs.get_mut(&key) {
            // A refusal belongs to the token it was for: under a new pairing (or none) this
            // install starts trusted again, and the next 401 marks it once more.
            if entry.unauthorized && entry.refused_token.as_deref() != Some(print.as_str()) {
                entry.unauthorized = false;
                entry.refused_token = None;
            }
            entry.scan_waits = false;
            // A Companion from before `markets` knew one market: kept as the first of them, before
            // this tick's scans can put another in its place.
            if entry.markets.is_empty() {
                if let (Some(market), Some(at)) = (entry.market.clone(), entry.last_scan_at) {
                    entry.scanned(&market, at);
                }
            }
        }
        // The max Forever interface seen, not whichever file happened to parse last (read_dir
        // order is arbitrary) — otherwise a second, older account can regress the TOC and make
        // the Forever client treat GoldCap_AppData as out of date (fix round 1 M3).
        let mut interface = game.interface.unwrap_or(FOREVER_MIN_INTERFACE + 1);
        // The newest good fold and the newest skipped one across this install's files: the card
        // names a skip only when it is the newest scan, so one old account's bad fold does not
        // hide another's good ones.
        let mut newest_ok: Option<i64> = None;
        let mut newest_skip: Option<(i64, &'static str)> = None;
        // The newest good fold's market facts, for `learn_market`.
        let mut newest_key: Option<(i64, MarketKey)> = None;
        // The Blackwater scans of the same files, for their own pass below.
        let mut blackwater_scans: Vec<(String, Box<ForeverUpload>)> = Vec::new();
        for file in &game.saved_vars {
            let file_key = file.to_string_lossy().into_owned();
            let Some((home, blackwater)) = parse_forever_fold_cached(file, logger) else { continue };
            if let ParsedFold::Upload(up) = blackwater {
                blackwater_scans.push((file_key.clone(), up));
            }
            let up = match home {
                ParsedFold::Upload(up) => {
                    state.skips.remove(&file_key);
                    up
                }
                ParsedFold::Skipped { at, why } => {
                    // Once per fold: the file is rewritten on every /reload, the fold is not.
                    if state.skips.get(&file_key) != Some(&at) {
                        logger.error(&format!("forever scan from {}: not sent ({}, at {at})", game.folder, why.reason()));
                        state.skips.insert(file_key, at);
                    }
                    if newest_skip.map_or(true, |(a, _)| at >= a) {
                        newest_skip = Some((at, why.player_text()));
                    }
                    continue;
                }
                ParsedFold::Absent => {
                    state.skips.remove(&file_key);
                    continue;
                }
            };
            interface = interface.max(up.client.interface);
            newest_ok = newest_ok.max(Some(up.fold.at));
            if newest_key.as_ref().map_or(true, |(at, _)| up.fold.at >= *at) {
                newest_key = Some((up.fold.at, MarketKey::of(&up.fold)));
            }
            let entry = state.installs.entry(key.clone()).or_default();
            entry.last_scan_at = entry.last_scan_at.max(Some(up.fold.at));
            if token.is_empty() || state.sent.get(&file_key) == Some(&up.fold.at) {
                continue;
            }
            // The server refuses a body over MAX_UPLOAD_BYTES whole (413) anyway, but on a slow
            // uplink the client's own request timeout fires first — a Retry, which would resend
            // this same oversized body every tick forever. Check first and mark it done locally
            // instead (fix round 1 M5).
            let body_len = serde_json::to_vec(&up).map(|b| b.len()).unwrap_or(0);
            if body_len > MAX_UPLOAD_BYTES {
                logger.error(&format!(
                    "forever scan from {}: {body_len} bytes over the {} MiB cap, not sent",
                    game.folder,
                    MAX_UPLOAD_BYTES / (1024 * 1024)
                ));
                state.sent.insert(file_key, up.fold.at);
                let entry = state.installs.entry(key.clone()).or_default();
                entry.note = Some("The last scan was too large to send".into());
                continue;
            }
            match upload_fold(client, base, &token, &up).await {
                UploadOutcome::Done { market, realm, note, impact, refused } => {
                    match &refused {
                        Some(why) => logger.error(&format!(
                            "forever scan from {}: refused by goldcap.gg ({why}): {}",
                            game.folder,
                            note.as_deref().unwrap_or("")
                        )),
                        None => logger.info(&format!("forever scan from {}: sent ({} items)", game.folder, up.fold.items.len())),
                    }
                    let entry = state.installs.entry(key.clone()).or_default();
                    // The fold's own realm, else the one the answer filed it under, else the one
                    // already shown for this same market.
                    let realm = Some(up.fold.realm.clone())
                        .filter(|r| !r.is_empty())
                        .or(realm)
                        .or_else(|| entry.realm.clone().filter(|_| market.is_some() && entry.market == market));
                    state.sent.insert(file_key.clone(), up.fold.at);
                    let scan_impact = impact.map(|(updated, only_yours, first)| ScanImpact {
                        at: up.fold.at,
                        sent_at: now,
                        updated,
                        only_yours,
                        first,
                        realm: realm.clone().unwrap_or_default(),
                        faction: up.fold.faction.clone(),
                    });
                    match &scan_impact {
                        Some(i) => state.impacts.insert(file_key, i.clone()),
                        None => state.impacts.remove(&file_key),
                    };
                    let entry = state.installs.entry(key.clone()).or_default();
                    entry.impact = scan_impact;
                    entry.last_sent_at = Some(now);
                    entry.waiting = note.as_deref() == Some(PENDING_MARKET_TEXT);
                    entry.note = note;
                    entry.unauthorized = false;
                    entry.refused_token = None;
                    entry.sent_items = Some(up.fold.items.len() as u32);
                    if let Some(market) = market {
                        entry.scanned(&market, up.fold.at);
                        entry.market = Some(market);
                        entry.market_lookup = None;
                        entry.realm = realm;
                        entry.faction = up.fold.faction.clone();
                    }
                }
                UploadOutcome::Unauthorized => {
                    logger.error(&format!("forever scan from {}: token refused (401)", game.folder));
                    refuse(state.installs.entry(key.clone()).or_default(), &print);
                }
                UploadOutcome::Retry(why) => {
                    logger.error(&format!("forever scan from {}: will retry ({why})", game.folder));
                    state.installs.entry(key.clone()).or_default().scan_waits = true;
                }
            }
        }
        // Blackwater, the neutral auction house: its scans go to a route of their own, and nothing
        // about the install's own market is learned from them.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for (file_key, up) in blackwater_scans {
                if state.blackwater_sent.get(&file_key) == Some(&up.fold.at) {
                    continue;
                }
                let body_len = serde_json::to_vec(&up).map(|b| b.len()).unwrap_or(0);
                if body_len > MAX_UPLOAD_BYTES {
                    logger.error(&format!(
                        "blackwater scan from {}: {body_len} bytes over the {} MiB cap, not sent",
                        game.folder,
                        MAX_UPLOAD_BYTES / (1024 * 1024)
                    ));
                    state.blackwater_sent.insert(file_key, up.fold.at);
                    continue;
                }
                match upload_blackwater(client, base, &token, &up).await {
                    BlackwaterOutcome::Done(answer) => {
                        logger.info(&format!("blackwater scan from {}: {answer} ({} items)", game.folder, up.fold.items.len()));
                        state.blackwater_sent.insert(file_key, up.fold.at);
                    }
                    BlackwaterOutcome::Retry(why) => logger.error(&format!("blackwater scan from {}: will retry ({why})", game.folder)),
                }
            }
        }
        // BUY 2.0: purchases made through the BUY tab in this install go up to the Forever route —
        // never a retail one. A file is parsed again only when it changed since everything in it
        // was sent.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for file in &game.saved_vars {
                let file_key = file.to_string_lossy().into_owned();
                let stamp = file_stamp(file);
                if stamp.is_some() && state.purchase_stamps.get(&file_key).copied() == stamp {
                    continue;
                }
                let mut sent = state.purchases_sent.remove(&file_key).unwrap_or_default();
                let pass = crate::forever_runs::send_run_purchases(client, base, &token, file, &mut sent, logger).await;
                state.purchases_sent.insert(file_key.clone(), sent);
                match pass {
                    crate::forever_runs::PurchasePass::Complete => {
                        if let Some(s) = stamp {
                            state.purchase_stamps.insert(file_key, s);
                        }
                    }
                    crate::forever_runs::PurchasePass::Incomplete => {}
                    crate::forever_runs::PurchasePass::Unauthorized => {
                        refuse(state.installs.entry(key.clone()).or_default(), &print);
                        break;
                    }
                }
            }
        }
        // Forever ledger: every ledger row and gold reading of the file, to its own route.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for file in &game.saved_vars {
                let file_key = file.to_string_lossy().into_owned();
                let stamp = file_stamp(file);
                if stamp.is_some() && state.ledger_stamps.get(&file_key).copied() == stamp {
                    continue;
                }
                let mut sent = state.ledger_sent.remove(&file_key).unwrap_or_default();
                let pass = crate::forever_ledger::send_ledger(client, base, &token, file, &mut sent, logger).await;
                state.ledger_sent.insert(file_key.clone(), sent);
                match pass {
                    crate::forever_runs::PurchasePass::Complete => {
                        if let Some(s) = stamp {
                            state.ledger_stamps.insert(file_key, s);
                        }
                    }
                    crate::forever_runs::PurchasePass::Incomplete => {}
                    crate::forever_runs::PurchasePass::Unauthorized => {
                        refuse(state.installs.entry(key.clone()).or_default(), &print);
                        break;
                    }
                }
            }
        }
        // Recipe sources: what the trainers and merchants of the file teach and sell. A file
        // without them (an older addon) makes no request.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for file in &game.saved_vars {
                let file_key = file.to_string_lossy().into_owned();
                let stamp = file_stamp(file);
                if stamp.is_some() && state.sources_stamps.get(&file_key).copied() == stamp {
                    continue;
                }
                let mut sent = state.sources_sent.remove(&file_key).unwrap_or_default();
                let pass = crate::forever_sources::send_sources(client, base, &token, file, &mut sent, logger).await;
                state.sources_sent.insert(file_key.clone(), sent);
                match pass {
                    crate::forever_runs::PurchasePass::Complete => {
                        if let Some(s) = stamp {
                            state.sources_stamps.insert(file_key, s);
                        }
                    }
                    crate::forever_runs::PurchasePass::Incomplete => {}
                    crate::forever_runs::PurchasePass::Unauthorized => {
                        refuse(state.installs.entry(key.clone()).or_default(), &print);
                        break;
                    }
                }
            }
        }
        // The player's own auctions, to the Forever owned-lots route: never the retail one.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for file in &game.saved_vars {
                let file_key = file.to_string_lossy().into_owned();
                let stamp = file_stamp(file);
                if stamp.is_some() && state.owned_lots_stamps.get(&file_key).copied() == stamp {
                    continue;
                }
                let mut sent = state.owned_lots_sent.remove(&file_key).unwrap_or_default();
                let pass = crate::forever_owned_lots::send_owned_lots(client, base, &token, file, &mut sent, logger).await;
                state.owned_lots_sent.insert(file_key.clone(), sent);
                match pass {
                    crate::forever_runs::PurchasePass::Complete => {
                        if let Some(s) = stamp {
                            state.owned_lots_stamps.insert(file_key, s);
                        }
                    }
                    crate::forever_runs::PurchasePass::Incomplete => {}
                    crate::forever_runs::PurchasePass::Unauthorized => {
                        refuse(state.installs.entry(key.clone()).or_default(), &print);
                        break;
                    }
                }
            }
        }
        // What the characters hold, after the ledger, to the Forever holdings route.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for file in &game.saved_vars {
                let file_key = file.to_string_lossy().into_owned();
                let stamp = file_stamp(file);
                if stamp.is_some() && state.holdings_stamps.get(&file_key).copied() == stamp {
                    continue;
                }
                let mut sent = state.holdings_sent.remove(&file_key).unwrap_or_default();
                let pass = crate::forever_holdings::send_holdings(client, base, &token, file, &mut sent, logger).await;
                if sent != crate::holdings::HoldingsSent::default() {
                    state.holdings_sent.insert(file_key.clone(), sent);
                }
                match pass {
                    crate::forever_runs::PurchasePass::Complete => {
                        if let Some(s) = stamp {
                            state.holdings_stamps.insert(file_key, s);
                        }
                    }
                    crate::forever_runs::PurchasePass::Incomplete => {}
                    crate::forever_runs::PurchasePass::Unauthorized => {
                        refuse(state.installs.entry(key.clone()).or_default(), &print);
                        break;
                    }
                }
            }
        }
        // Loot counts: what dropped from what the player looted, for drop rates on the site. A
        // file without them (an older addon, counting cleared) makes no request.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for file in &game.saved_vars {
                let file_key = file.to_string_lossy().into_owned();
                let stamp = file_stamp(file);
                if stamp.is_some() && state.loot_stamps.get(&file_key).copied() == stamp {
                    continue;
                }
                let mut sent = state.loot_sent.remove(&file_key).unwrap_or_default();
                let pass = crate::forever_loot::send_loot(client, base, &token, file, &mut sent, logger).await;
                if !sent.is_empty() {
                    state.loot_sent.insert(file_key.clone(), sent);
                }
                match pass {
                    crate::forever_runs::PurchasePass::Complete => {
                        if let Some(s) = stamp {
                            state.loot_stamps.insert(file_key, s);
                        }
                    }
                    crate::forever_runs::PurchasePass::Incomplete => {}
                    crate::forever_runs::PurchasePass::Unauthorized => {
                        refuse(state.installs.entry(key.clone()).or_default(), &print);
                        break;
                    }
                }
            }
        }
        // The names of what was looted, so the site can name what the loot counts point at.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for file in &game.saved_vars {
                let file_key = file.to_string_lossy().into_owned();
                let stamp = file_stamp(file);
                if stamp.is_some() && state.names_stamps.get(&file_key).copied() == stamp {
                    continue;
                }
                let mut sent = state.names_sent.remove(&file_key).unwrap_or_default();
                let pass = crate::forever_names::send_names(client, base, &token, file, &mut sent, logger).await;
                if !sent.is_empty() {
                    state.names_sent.insert(file_key.clone(), sent);
                }
                match pass {
                    crate::forever_runs::PurchasePass::Complete => {
                        if let Some(s) = stamp {
                            state.names_stamps.insert(file_key, s);
                        }
                    }
                    crate::forever_runs::PurchasePass::Incomplete => {}
                    crate::forever_runs::PurchasePass::Unauthorized => {
                        refuse(state.installs.entry(key.clone()).or_default(), &print);
                        break;
                    }
                }
            }
        }
        // Ended farm sessions, only while the addon says they are shared.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            for file in &game.saved_vars {
                let file_key = file.to_string_lossy().into_owned();
                let stamp = file_stamp(file);
                if stamp.is_some() && state.farm_stamps.get(&file_key).copied() == stamp {
                    continue;
                }
                let mut sent = state.farm_sent.remove(&file_key).unwrap_or_default();
                let pass = crate::forever_farm::send_farm(client, base, &token, file, &mut sent, logger).await;
                if !sent.is_empty() {
                    state.farm_sent.insert(file_key.clone(), sent);
                }
                match pass {
                    crate::forever_runs::PurchasePass::Complete => {
                        if let Some(s) = stamp {
                            state.farm_stamps.insert(file_key, s);
                        }
                    }
                    crate::forever_runs::PurchasePass::Incomplete => {}
                    crate::forever_runs::PurchasePass::Unauthorized => {
                        refuse(state.installs.entry(key.clone()).or_default(), &print);
                        break;
                    }
                }
            }
        }
        let skipped = newest_skip.filter(|(at, _)| newest_ok.map_or(true, |ok| *at > ok)).map(|(_, text)| text.to_string());
        if skipped.is_some() || state.installs.contains_key(&key) {
            state.installs.entry(key.clone()).or_default().skipped = skipped;
        }
        if let Some((at, fold_key)) = &newest_key {
            let entry = state.installs.entry(key.clone()).or_default();
            learn_market(client, base, entry, &key, fold_key, logger).await;
            if let Some(market) = entry.market.clone().filter(|_| entry.market_lookup.as_ref() == Some(fold_key)) {
                entry.scanned(&market, *at);
            }
        }
        let market = state.installs.get(&key).and_then(|e| e.market.clone());
        let addon = game.dir.join("Interface").join("AddOns").join("GoldCap");
        let format = crate::addon_folder::data_format(&addon);
        // The player's other auction houses, for an addon that looks through them. What is kept of
        // them is written with the last one's; what is due is asked for only after that file is out.
        let several = crate::addon_folder::reads_other_markets(&addon);
        let others = match state.installs.get(&key) {
            Some(entry) if several => entry.other_markets(now),
            _ => Vec::new(),
        };
        let wanted: Vec<&str> = market.iter().chain(&others).map(String::as_str).collect();
        keep_only(store, &key, &wanted);
        keep_only(kept_gear_store(), &key, &wanted);
        keep_only(others_asked(), &key, &wanted);
        let data_dir = crate::luafile::addon_dir(&game.dir);
        if several && state.installs.get(&key).is_some_and(|e| e.file_format == Some(format)) {
            read_back(store, &key, &data_dir.join(crate::luafile::LUA_FILE_NAME), &wanted, format);
        }
        let crowd = match &market {
            Some(slug) => refresh_crowd_at(client, base, store, &kept_key(&key, slug), slug, format, logger, now).await,
            None => None,
        };
        // The Pro gear list goes after everyone's prices and never alone: asked for only while
        // signed in and while the crowd body is written, and forgotten otherwise.
        let gear = match (&market, &crowd) {
            (Some(slug), Some(_)) if !token.is_empty() => {
                Some(refresh_gear_at(client, base, kept_gear_store(), &kept_key(&key, slug), slug, &token, logger, now).await)
            }
            _ => {
                if let Some(slug) = &market {
                    kept_gear_store().lock().unwrap_or_else(|p| p.into_inner()).remove(&kept_key(&key, slug));
                }
                None
            }
        };
        // Whether the list rode in the prices string this tick: only then does the card count it.
        let (forever_string, gear_carried) = match &crowd {
            Some((body, _)) => {
                let gear_body = gear.as_ref().and_then(|g| g.body.as_deref());
                let (text, carried) = with_gear(market.as_deref().unwrap_or(""), body, gear_body, logger);
                (Some(text), carried)
            }
            None => (None, false),
        };
        // A scan the game named no realm in, filed by its server: the market's own prices name
        // the realm, for the card and the addon's scan result.
        if let Some(name) = crowd.as_ref().and_then(|(body, _)| gcf1_realm(body)) {
            if state.installs.get(&key).is_some_and(|e| e.realm.is_none()) {
                let files: Vec<String> = game.saved_vars.iter().map(|f| f.to_string_lossy().into_owned()).collect();
                let entry = state.installs.entry(key.clone()).or_default();
                entry.realm = Some(name.clone());
                let unnamed = state.impacts.iter_mut().filter(|(f, _)| files.contains(f)).map(|(_, i)| i).chain(entry.impact.as_mut());
                for i in unnamed.filter(|i| i.realm.is_empty()) {
                    i.realm = name.clone();
                }
            }
        }
        // The account's open purchase lots, after this install's uploads so a sale sent this tick
        // is counted: from the Forever route only, with the same token.
        // A 401 here forgets the lots and nothing else, as the gear list's does: only an upload's
        // refusal unpairs, so a site without this route (a rollback) never stops the uploads.
        if !token.is_empty() && !state.installs.get(&key).is_some_and(|e| e.unauthorized) {
            crate::open_lots::refresh(client, base, crate::open_lots::Game::Forever, &key, &token, logger).await;
        }
        let entry = state.installs.entry(key.clone()).or_default();
        entry.crowd_items = crowd.as_ref().map(|(_, s)| s.items);
        entry.crowd_ts = crowd.as_ref().map(|(_, s)| s.ts);
        // A revoked token that 401s every tick must not keep promising "shared on your next
        // /reload" — the addon only prints that while `foreverUpload == true` (fix round 1 M8).
        let can_upload = !token.is_empty() && !entry.unauthorized;
        let has_crowd = crowd.is_some();
        let scan_waits = entry.scan_waits;
        let impacts: Vec<ScanImpact> = game
            .saved_vars
            .iter()
            .filter_map(|f| state.impacts.get(f.to_string_lossy().as_ref()).cloned())
            .collect();
        // The cost of items mailed between this install's WoW accounts: local, paired or not, and
        // only from this install's Forever saves.
        let transfers = crate::savedvars::unclaimed_transfers(&game.saved_vars, crate::savedvars::is_forever_file);
        let open_lots = if can_upload { crate::open_lots::kept(&key, &token) } else { Vec::new() };
        let beside = crate::luafile::OtherMarkets {
            prices: kept_strings(store, &key, &others, format, &token, logger, now),
            none_for: newest_key
                .filter(|(_, fold)| forever_string.is_none() && !scan_waits && !fold.realm.is_empty())
                .map(|(_, fold)| (fold.realm, fold.faction)),
        };
        let file = ForeverFile { dir: data_dir, interface, forever_string, uploads: can_upload, impacts, transfers, open_lots };
        let written = match file.write(&beside, now) {
            Ok(()) => {
                state.installs.entry(key.clone()).or_default().file_format = several.then_some(format);
                if has_crowd {
                    state.installs.entry(key.clone()).or_default().crowd_written_at = Some(now);
                }
                true
            }
            Err(e) => {
                logger.error(&format!("forever prices for {}: could not write ({e})", game.folder));
                false
            }
        };
        let entry = state.installs.entry(key.clone()).or_default();
        // Reassigned every tick, so a list from before a restart or an outage never outlives it.
        entry.gear = gear.map(|g| match (g.state, g.body.as_deref()) {
            (GearState::Pro | GearState::Kept, Some(body)) if gear_carried && written => GearStatus {
                state: g.state,
                items: Some(gear_pieces(body)),
                written_at: Some(now),
                fetched_at: g.fetched_at,
            },
            (GearState::Pro | GearState::Kept, _) => GearStatus { state: GearState::Failed, items: None, written_at: None, fetched_at: None },
            (state, _) => GearStatus { state, items: None, written_at: None, fetched_at: None },
        });
        // What the addon carries, apart from its write time: when it changes after the game last
        // saved (a /reload or logout), a running game has not loaded it yet.
        if written {
            let carried = content_print(file.forever_string.as_deref(), &file.impacts);
            if entry.content_print.as_deref() != Some(carried.as_str()) {
                entry.content_print = Some(carried);
                entry.content_changed_at = Some(now);
            }
        }
        let saved_at = game.saved_vars.iter().filter_map(|f| file_stamp(f)).map(|(mtime, _)| mtime).max();
        entry.reload_for_prices = match (entry.content_changed_at, saved_at) {
            (Some(changed), Some(saved)) => changed > saved && file.forever_string.is_some(),
            _ => false,
        };
        // BUY 2.0: this account's WoW: Forever lists, priced in this install's market, as Runs.lua
        // beside AppData.lua. Only while paired and trusted; a failure keeps the previous file.
        if can_upload {
            let fetched = crate::runs::fetch_forever_runs(client, base, &token, market.as_deref()).await;
            // The account's plan, for the window's PRO badge: the same on every game's answer.
            if let Ok(runs) = &fetched {
                crate::account::note(crate::account::plan_store(), &token, &runs.plan);
            }
            if let Err(e) = crate::runs::apply_forever_fetch_result(&crate::luafile::addon_dir(&game.dir), fetched, now) {
                logger.error(&format!("forever runs for {}: {e}", game.folder));
            }
        }
        if !others.is_empty() {
            pending.push(OthersDue { key, folder: game.folder.clone(), markets: others, format, written: beside, file });
        }
    }

    state.games = games
        .iter()
        .map(|g| GameStatus {
            folder: g.folder.clone(),
            game: g.kind,
            state: state.installs.get(&g.dir.to_string_lossy().into_owned()).cloned().unwrap_or_default(),
        })
        .collect();
    if let Err(e) = state.save_to(state_path) {
        logger.error(&format!("forever state not saved: {e}"));
    }
    refresh_others(client, base, store, pending, &token, logger, now).await;
    state
}

/// What an install's `AppData.lua` is written from, but the other markets' prices.
struct ForeverFile {
    dir: std::path::PathBuf,
    interface: i64,
    forever_string: Option<String>,
    uploads: bool,
    impacts: Vec<ScanImpact>,
    transfers: Vec<crate::savedvars::TransferLot>,
    open_lots: Vec<crate::open_lots::OpenLot>,
}

impl ForeverFile {
    fn write(&self, others: &crate::luafile::OtherMarkets, now: i64) -> std::io::Result<()> {
        crate::luafile::write_forever_app_data(
            &self.dir,
            self.interface,
            self.forever_string.as_deref(),
            others,
            self.uploads,
            &self.impacts,
            &self.transfers,
            &self.open_lots,
            now,
        )
    }
}

/// An install whose other markets may be due, and what its file was written with this tick.
struct OthersDue {
    key: String,
    folder: String,
    markets: Vec<String>,
    format: u16,
    written: crate::luafile::OtherMarkets,
    file: ForeverFile,
}

/// Install and market → when its prices were last asked for beside another's, answered or not.
fn others_asked() -> &'static std::sync::Mutex<std::collections::HashMap<String, i64>> {
    static ASKED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// The other auction houses' prices that are due, after every install has its file and the state is
/// saved: the next /reload's tick waits for this one, so a slow site gets OTHER_MARKETS_BUDGET and
/// no more, and is left alone for OTHER_MARKETS_RETRY_SECS after an ask that brought nothing. An
/// install's file is written again only when that changed what it holds.
async fn refresh_others(
    client: &reqwest::Client,
    base: &str,
    store: &std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>>,
    pending: Vec<OthersDue>,
    token: &str,
    logger: &crate::logging::Logger,
    now: i64,
) {
    let end = tokio::time::Instant::now() + OTHER_MARKETS_BUDGET;
    let within = |at: Option<i64>, secs: i64| at.is_some_and(|at| (0..secs).contains(&(now - at)));
    for due in pending {
        for slug in &due.markets {
            let kept = kept_key(&due.key, slug);
            let crowd_before = store.lock().unwrap_or_else(|p| p.into_inner()).get(&kept).cloned();
            let asked = others_asked().lock().unwrap_or_else(|p| p.into_inner()).get(&kept).copied();
            if within(crowd_before.as_ref().map(|k| k.checked_at), OTHER_MARKETS_EVERY_SECS) || within(asked, OTHER_MARKETS_RETRY_SECS) {
                continue;
            }
            others_asked().lock().unwrap_or_else(|p| p.into_inner()).insert(kept.clone(), now);
            let gear_before = kept_gear_store().lock().unwrap_or_else(|p| p.into_inner()).get(&kept).cloned();
            let ask = async {
                let crowd = refresh_crowd_at(client, base, store, &kept, slug, due.format, logger, now).await;
                if crowd.is_some() && !token.is_empty() {
                    refresh_gear_at(client, base, kept_gear_store(), &kept, slug, token, logger, now).await;
                }
            };
            if tokio::time::timeout_at(end, ask).await.is_err() {
                logger.error(&format!("forever prices {slug}: no answer in time, the last ones are kept"));
                // An ask cut short holds what it was to replace: back where it was.
                if let Some(k) = crowd_before {
                    store.lock().unwrap_or_else(|p| p.into_inner()).entry(kept.clone()).or_insert(k);
                }
                if let Some(k) = gear_before {
                    kept_gear_store().lock().unwrap_or_else(|p| p.into_inner()).entry(kept).or_insert(k);
                }
            }
        }
        let prices = kept_strings(store, &due.key, &due.markets, due.format, token, logger, now);
        if prices != due.written.prices {
            let others = crate::luafile::OtherMarkets { prices, ..due.written };
            if let Err(e) = due.file.write(&others, now) {
                logger.error(&format!("forever prices for {}: could not write the other markets' ({e})", due.folder));
            }
        }
    }
}

/// After a start of the app nothing is kept in memory, and the file the game may read any moment
/// holds the prices this is about to write without: they are read back from it, for the markets
/// still wanted, until the site has answered for each. Their gear lists are not (they belong to an
/// account, which may have changed meanwhile).
fn read_back(
    store: &std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>>,
    install: &str,
    file: &Path,
    markets: &[&str],
    format: u16,
) {
    let any_kept = store.lock().unwrap_or_else(|p| p.into_inner()).keys().any(|k| k.split_once('\n').is_some_and(|(i, _)| i == install));
    if any_kept || markets.is_empty() {
        return;
    }
    let Ok(source) = std::fs::read_to_string(file) else { return };
    let Ok(lua) = Lua::new_with(StdLib::NONE, LuaOptions::default()) else { return };
    if lua.load(source).exec().is_err() {
        return;
    }
    let Ok(Value::Table(data)) = lua.globals().get::<Value>("GoldCap_AppData") else { return };
    let mut strings: Vec<String> = crate::savedvars::opt_string(&data, "foreverString").into_iter().collect();
    if let Ok(Value::Table(others)) = data.get::<Value>("foreverOthers") {
        strings.extend(others.sequence_values::<String>().flatten());
    }
    for text in strings {
        let body = text.split_once(";G:").map_or(text.as_str(), |(crowd, _)| crowd);
        let Some(slug) = body.split(';').nth(1).filter(|s| markets.contains(s)) else { continue };
        let Ok(summary) = summarize_gcf1(body, slug) else { continue };
        let kept = KeptCrowd { slug: slug.to_string(), format, body: body.to_string(), etag: None, summary, checked_at: 0 };
        store.lock().unwrap_or_else(|p| p.into_inner()).insert(kept_key(install, slug), kept);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const REAL: &str = include_str!("../tests/fixtures/GoldCap-forever.lua");

    #[test]
    fn the_owners_real_beta_fold_becomes_the_upload_body() {
        let up = parse_forever_upload(REAL).unwrap().expect("a Forever fold");
        assert_eq!(up.client, ForeverClient { interface: 16001, build: "1.60.1.70009".into(), region_id: 90 });
        assert_eq!(up.fold.items.len(), 1974);
        assert_eq!(up.fold.items["2589"], "67,7225,289,;0x53 1x156 1x24 1x514 4x270|8,12,49");
        assert_eq!(up.fold.items["6451"], "3000,78,,b;");
        assert_eq!(up.fold.realm, "Classic Beta PvE 2");
        assert_eq!(up.fold.faction.as_deref(), Some("Horde"));
        assert_eq!((up.fold.v, up.fold.region, up.fold.interface, up.fold.rows), (2, 90, 16001, Some(72080)));
        assert_eq!(up.fold.source, "replicate+browse");
    }

    #[test]
    fn the_body_is_exactly_the_contract_and_carries_nothing_else() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let json = serde_json::to_value(&up).unwrap();
        let top: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(top, vec!["client", "fold"]);
        assert_eq!(json["client"], serde_json::json!({ "interface": 16001, "build": "1.60.1.70009", "regionId": 90 }));
        let mut fold_keys: Vec<&str> = json["fold"].as_object().unwrap().keys().map(String::as_str).collect();
        fold_keys.sort();
        assert_eq!(fold_keys, vec!["at", "build", "faction", "interface", "itemCount", "items", "realm", "region", "rows", "source", "v"]);
        let text = json.to_string();
        for leak in ["ledger", "liveObservations", "fixture-sale-1", "itemName", "\"region\":\"us\""] {
            assert!(!text.contains(leak), "{leak} must never ride a Forever upload");
        }
    }

    #[test]
    fn the_owners_forever_file_never_reaches_a_retail_route() {
        // The retail parser sees what is there — a ledger row and a live observation, region "us" —
        let data = crate::savedvars::parse_saved_variables(REAL).unwrap();
        assert_eq!(data.entries.len(), 1);
        assert_eq!(data.entries[0].region.as_deref(), Some("us"));
        assert_eq!(data.observations.len(), 1);
        // — and the passport keeps every one of them off the retail routes.
        assert!(!crate::upload::uploadable(&data));
    }

    #[test]
    fn a_retail_file_is_never_a_forever_upload() {
        let retail = r#"GoldCapDB = { client = { interface = 120100, build = "12.1.0.69933", regionId = 3 },
            foreverScan = { fold = { v = 2, at = 1, source = "replicate", itemCount = 1, region = 3, realm = "X",
            build = "12.1.0.69933", interface = 120100, items = { [1] = "1,1,1,;0x1" } } } }"#;
        assert_eq!(parse_forever_upload(retail).unwrap(), None);
        assert_eq!(parse_forever_upload(r#"GoldCapDB = { ledger = {} }"#).unwrap(), None, "no passport");
    }

    #[test]
    fn a_fold_the_server_would_refuse_whole_is_not_sent() {
        let with = |fold: &str| format!(r#"GoldCapDB = {{ client = {{ interface = 16001, build = "1.60.1.70009", regionId = 90 }}, foreverScan = {{ fold = {{ {fold} }} }} }}"#);
        let base = r#"v = 2, at = 1790464249, source = "replicate", itemCount = 1, region = 90, realm = "R", build = "1.60.1.70009", interface = 16001"#;
        // No items, a source the site does not know, an empty realm: never valid, so None.
        assert_eq!(parse_forever_upload(&with(&format!("{base}, items = {{}}"))).unwrap(), None);
        assert_eq!(parse_forever_upload(&with(&base.replace("\"replicate\"", "\"dump\"").replace(", itemCount", ", items = { [1] = \"1,1,1,;0x1\" }, itemCount"))).unwrap(), None);
        assert_eq!(parse_forever_upload(&with(&format!("{}, items = {{ [1] = \"1,1,1,;0x1\" }}", base.replace("realm = \"R\"", "realm = \" \"")))).unwrap(), None);
        // An item string past 256 characters and a non-numeric key are dropped alone; a faction the
        // site does not know is left out rather than sent.
        let up = parse_forever_upload(&with(&format!(
            "{base}, faction = \"Scourge\", items = {{ [1] = \"1,1,1,;0x1\", [2] = \"{}\", x = \"1,1,1,;0x1\" }}",
            "1".repeat(300)
        )))
        .unwrap()
        .unwrap();
        assert_eq!(up.fold.items.keys().collect::<Vec<_>>(), vec!["1"]);
        assert_eq!(up.fold.faction, None);
    }

    // fix round 1 M5: mirror the server's own bounds, so the companion never sends what it
    // would refuse anyway — `at` non-positive or more than ten years from now.
    #[test]
    fn a_fold_timestamped_far_from_now_is_not_sent() {
        let with = |fold: &str| format!(r#"GoldCapDB = {{ client = {{ interface = 16001, build = "1.60.1.70009", regionId = 90 }}, foreverScan = {{ fold = {{ {fold} }} }} }}"#);
        let base = r#"v = 2, source = "replicate", itemCount = 1, region = 90, realm = "R", build = "1.60.1.70009", interface = 16001, items = { [1] = "1,1,1,;0x1" }"#;
        let now = crate::luafile::now_unix();
        let ten_years = 10 * 365 * 24 * 3600;
        assert_eq!(parse_forever_upload(&with(&format!("{base}, at = {}", now + ten_years + 3600))).unwrap(), None, "forged clock, far future");
        assert_eq!(parse_forever_upload(&with(&format!("{base}, at = 0"))).unwrap(), None, "non-positive at");
        assert!(parse_forever_upload(&with(&format!("{base}, at = {now}"))).unwrap().is_some(), "within the window");
    }

    // fix round 1 M5: an id above Postgres int4 max can never exist in the catalogue — the
    // server drops it as unknown rather than let the lookup query crash, so the companion drops
    // it locally too, alone, the same as an over-long item string.
    #[test]
    fn an_item_id_past_postgres_int4_is_dropped_not_the_whole_fold() {
        let with = |fold: &str| format!(r#"GoldCapDB = {{ client = {{ interface = 16001, build = "1.60.1.70009", regionId = 90 }}, foreverScan = {{ fold = {{ {fold} }} }} }}"#);
        let base = r#"v = 2, at = 1790464249, source = "replicate", itemCount = 1, region = 90, realm = "R", build = "1.60.1.70009", interface = 16001"#;
        let up = parse_forever_upload(&with(&format!(
            "{base}, items = {{ [1] = \"1,1,1,;0x1\", [2147483648] = \"1,1,1,;0x1\" }}"
        )))
        .unwrap()
        .unwrap();
        assert_eq!(up.fold.items.keys().collect::<Vec<_>>(), vec!["1"]);
    }

    // fix round 1 M5: a control character in `ruleset` used to reach an INSERT and crash it
    // server-side (400 on the whole fold); dropping just the ruleset keeps the fold sendable.
    #[test]
    fn a_ruleset_with_a_control_character_is_dropped_alone() {
        let with = |fold: &str| format!(r#"GoldCapDB = {{ client = {{ interface = 16001, build = "1.60.1.70009", regionId = 90 }}, foreverScan = {{ fold = {{ {fold} }} }} }}"#);
        let base = r#"v = 2, at = 1790464249, source = "replicate", itemCount = 1, region = 90, realm = "R", build = "1.60.1.70009", interface = 16001, items = { [1] = "1,1,1,;0x1" }"#;
        let up = parse_forever_upload(&with(&format!("{base}, ruleset = \"a\\1b\""))).unwrap().unwrap();
        assert_eq!(up.fold.ruleset, None);
    }

    // fix round 1 M5: the server counts `ruleset`'s length in characters, not bytes — a byte
    // check would drop a valid non-ASCII ruleset the server would accept.
    #[test]
    fn ruleset_length_is_counted_in_characters_not_bytes() {
        let with = |fold: &str| format!(r#"GoldCapDB = {{ client = {{ interface = 16001, build = "1.60.1.70009", regionId = 90 }}, foreverScan = {{ fold = {{ {fold} }} }} }}"#);
        let base = r#"v = 2, at = 1790464249, source = "replicate", itemCount = 1, region = 90, realm = "R", build = "1.60.1.70009", interface = 16001, items = { [1] = "1,1,1,;0x1" }"#;
        // 32 two-byte Cyrillic characters: 64 bytes in UTF-8, but 32 characters.
        let ruleset = "ы".repeat(32);
        assert_eq!(ruleset.chars().count(), 32);
        assert_eq!(ruleset.len(), 64);
        let up = parse_forever_upload(&with(&format!("{base}, ruleset = \"{ruleset}\""))).unwrap().unwrap();
        assert_eq!(up.fold.ruleset.as_deref(), Some(ruleset.as_str()));
    }

    /// One canned HTTP answer on a local port; hands back the base URL and the raw request.
    pub(crate) fn serve_once(response: String) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 65536];
            // Read headers, then as much body as Content-Length says.
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 { break; }
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end].lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                        .unwrap_or(0);
                    if request.len() >= end + 4 + len { break; }
                }
            }
            tx.send(String::from_utf8_lossy(&request).into_owned()).unwrap();
            let _ = stream.write_all(response.as_bytes());
        });
        (base, rx)
    }

    /// Several canned answers on one local port, served to consecutive connections in order.
    pub(crate) fn serve_forever(responses: Vec<String>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for response in responses {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut request = Vec::new();
                let mut buf = [0u8; 65536];
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 { break; }
                    request.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len = text[..end].lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                            .unwrap_or(0);
                        if request.len() >= end + 4 + len { break; }
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&request).into_owned());
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (base, rx)
    }

    pub(crate) fn answer(status: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    #[tokio::test]
    async fn the_upload_names_the_forever_passport_and_the_token() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let (base, seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"us-beta-classic-beta-pve-2-horde","items":1974,"dropped":0}"#));
        let out = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await;
        assert_eq!(out, UploadOutcome::Done { market: Some("us-beta-classic-beta-pve-2-horde".into()), realm: None, note: None, impact: None, refused: None });
        let request = seen.recv().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.starts_with("post /v1/forever/scans "), "{}", &request[..60]);
        assert!(lower.contains("x-goldcap-client: 16001/1.60.1.70009"));
        assert!(lower.contains("authorization: bearer tok"));
        assert!(request.contains("\"realm\":\"Classic Beta PvE 2\""));
        assert!(!request.contains("fixture-sale-1"), "the ledger never rides along");
    }

    #[tokio::test]
    async fn what_the_site_says_decides_whether_the_fold_is_done() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let cases = [
            ("200 OK", r#"{"status":"quarantined","market":"m","items":1,"dropped":0,"reason":"unlinked"}"#, true),
            ("200 OK", r#"{"status":"duplicate","market":"m","items":1,"dropped":0}"#, true),
            ("422 Unprocessable Entity", r#"{"status":"rejected","reason":"stale","market":"m"}"#, true),
            ("409 Conflict", r#"{"error":"wrong_game"}"#, true),
            ("400 Bad Request", r#"{"error":"bad_request"}"#, true),
            ("413 Payload Too Large", r#"{"error":"too_large"}"#, true),
            ("401 Unauthorized", r#"{"error":"unauthorized"}"#, false),
            ("429 Too Many Requests", r#"{"error":"rate_limited","retryAfterSec":60}"#, false),
            ("502 Bad Gateway", "<html>", false),
        ];
        for (status, body, done) in cases {
            let (base, _seen) = serve_once(answer(status, body));
            let out = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await;
            assert_eq!(matches!(out, UploadOutcome::Done { .. }), done, "{status} {body}");
        }
        // Nobody listening at all: retried.
        let out = upload_fold(&crate::sync::build_client(), "http://127.0.0.1:9", "tok", &up).await;
        assert!(matches!(out, UploadOutcome::Retry(_)));
    }

    #[tokio::test]
    async fn an_unlinked_account_is_told_what_to_do() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"quarantined","market":"m","items":1,"dropped":0,"reason":"unlinked"}"#));
        let UploadOutcome::Done { note, .. } = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await else { panic!() };
        assert_eq!(note.as_deref(), Some("Link Battle.net on goldcap.gg for your scans to count in public prices"));
    }

    fn impact_of(status: &str, impact: &str) -> String {
        format!(r#"{{"status":"{status}","market":"m","items":1,"dropped":0{impact}}}"#)
    }

    #[tokio::test]
    async fn an_answer_carries_the_scan_impact_only_when_it_is_whole_and_counted() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let good = r#","impact":{"updated":412,"onlyYours":38,"firstOnMarket":false}"#;
        let cases = vec![
            (impact_of("accepted", good), Some((412, 38, false))),
            // A re-sent fold (duplicate) hands back the numbers of the first answer.
            (impact_of("duplicate", good), Some((412, 38, false))),
            (impact_of("accepted", r#","impact":{"updated":2210,"onlyYours":2210,"firstOnMarket":true}"#), Some((2210, 2210, true))),
            (impact_of("accepted", r#","impact":{"updated":0,"onlyYours":0,"firstOnMarket":false}"#), Some((0, 0, false))),
            // An old site sends none.
            (impact_of("accepted", ""), None),
            // A quarantined answer is never a number, even if the body carried one.
            (impact_of("quarantined", good), None),
            // Malformed: dropped whole, never a wrong number.
            (impact_of("accepted", r#","impact":{"updated":-1,"onlyYours":0,"firstOnMarket":false}"#), None),
            (impact_of("accepted", r#","impact":{"updated":"412","onlyYours":38,"firstOnMarket":false}"#), None),
            (impact_of("accepted", r#","impact":{"updated":412.5,"onlyYours":38,"firstOnMarket":false}"#), None),
            (impact_of("accepted", r#","impact":{"updated":4294967296,"onlyYours":38,"firstOnMarket":false}"#), None),
            (impact_of("accepted", r#","impact":{"updated":10,"onlyYours":11,"firstOnMarket":false}"#), None),
            (impact_of("accepted", r#","impact":{"updated":10,"onlyYours":5}"#), None),
            (impact_of("accepted", r#","impact":{"updated":10,"onlyYours":5,"firstOnMarket":"yes"}"#), None),
            (impact_of("accepted", r#","impact":{"onlyYours":5,"firstOnMarket":false}"#), None),
            (impact_of("accepted", r#","impact":null"#), None),
            (impact_of("accepted", r#","impact":[412,38,false]"#), None),
        ];
        for (body, want) in cases {
            let (base, _seen) = serve_once(answer("200 OK", &body));
            let UploadOutcome::Done { impact, .. } = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await else { panic!("{body}") };
            assert_eq!(impact, want, "{body}");
        }
    }

    // fix round 1 M4: a captive portal or a proxy's own error page can answer 200 with no
    // `status` field at all — that is not the site having its say, so the fold must be retried.
    #[tokio::test]
    async fn a_200_without_a_json_status_is_retried_not_sent() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"ok":true}"#));
        let out = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await;
        assert!(matches!(out, UploadOutcome::Retry(_)), "{out:?}");
    }

    // fix round 1 M7: only accepted/duplicate name the install's market — E6 wants the latest
    // *accepted* fold's market, and a quarantined or rejected answer can name another one (a
    // stale fold from another character's realm) that must not switch it.
    #[tokio::test]
    async fn the_market_is_taken_only_from_accepted_or_duplicate_answers() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"quarantined","market":"m","items":1,"dropped":0,"reason":"unlinked"}"#));
        let UploadOutcome::Done { market, .. } = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await else { panic!() };
        assert_eq!(market, None);

        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"duplicate","market":"m","items":1,"dropped":0}"#));
        let UploadOutcome::Done { market, .. } = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await else { panic!() };
        assert_eq!(market.as_deref(), Some("m"));
    }

    // fix round 1 M8: distinct from a generic Retry, so the caller can stop promising "shared on
    // your next /reload" while the token itself is bad.
    #[tokio::test]
    async fn a_401_is_unauthorized_not_a_generic_retry() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let (base, _seen) = serve_once(answer("401 Unauthorized", r#"{"error":"unauthorized"}"#));
        let out = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await;
        assert_eq!(out, UploadOutcome::Unauthorized);
    }

    // fix round 1 M8, end to end: a revoked token 401s, and until a later attempt actually
    // succeeds the Forever install's AppData must not promise sharing that is not happening.
    #[tokio::test]
    async fn foreverupload_stays_false_after_a_401_until_the_next_success() {
        let root = machine("401-then-ok");
        put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let state_path = root.join("s.json");

        let (base, _seen) = serve_once(answer("401 Unauthorized", r#"{"error":"unauthorized"}"#));
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &state_path, &store, 1).await;
        assert!(state.installs.values().next().unwrap().unauthorized);
        let lua = std::fs::read_to_string(root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData/AppData.lua")).unwrap();
        assert!(!lua.contains("foreverUpload"), "{lua}");
        assert!(!lua.contains("foreverBlackwaterUpload"), "{lua}");

        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"m","items":1974,"dropped":0}"#));
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &state_path, &store, 2).await;
        assert!(!state.installs.values().next().unwrap().unauthorized);
        let lua = std::fs::read_to_string(root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData/AppData.lua")).unwrap();
        assert!(lua.contains("foreverUpload = true, foreverBlackwaterUpload = true"), "{lua}");

        std::fs::remove_dir_all(&root).ok();
    }

    // fix round 1 M5: the server refuses a body over MAX_UPLOAD_BYTES whole (413) anyway, but on
    // a slow uplink the client's own request timeout fires first, turning it into an endless
    // Retry. The pre-check must catch it before ever sending.
    #[tokio::test]
    async fn a_body_over_two_megabytes_is_marked_done_without_being_sent() {
        let root = machine("oversized");
        let mut entries = String::new();
        for i in 1..=9000 {
            entries.push_str(&format!("[{i}] = \"{}\",", "1".repeat(MAX_ITEM_CHARS)));
        }
        let lua = format!(
            r#"GoldCapDB = {{ client = {{ interface = 16001, build = "1.60.1.70009", regionId = 90 }}, foreverScan = {{ fold = {{ v = 2, at = 1790464249, source = "replicate", itemCount = 9000, region = 90, realm = "R", build = "1.60.1.70009", interface = 16001, items = {{ {entries} }} }} }} }}"#
        );
        put(&root, "_classic_beta_", &lua);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let state_path = root.join("s.json");
        // Port 9 answers nothing at all — if the pre-check did not trip, this would be a Retry.
        let state = sync_forever_at_root(&crate::sync::build_client(), "http://127.0.0.1:9", &root, &config, &logger, &state_path, &store, 1).await;
        assert_eq!(state.sent.len(), 1, "an oversized fold must be marked done locally, never endlessly retried");
        assert_eq!(
            state.installs.values().next().unwrap().note.as_deref(),
            Some("The last scan was too large to send")
        );
        std::fs::remove_dir_all(&root).ok();
    }

    fn fold_file(client: &str, fold: &str) -> String {
        format!(r#"GoldCapDB = {{ client = {{ {client} }}, foreverScan = {{ fold = {{ {fold} }} }} }}"#)
    }
    const CLIENT: &str = r#"interface = 16001, build = "1.60.1.71037", regionId = 3"#;
    const ITEM: &str = r#"items = { [1] = "1,1,1,;0x1" }"#;

    fn good_fold(at: i64) -> String {
        format!(r#"v = 2, at = {at}, source = "replicate", itemCount = 1, region = 3, realm = "R", build = "1.60.1.71037", interface = 16001, {ITEM}"#)
    }

    #[test]
    fn every_reason_a_fold_is_skipped_is_named() {
        let at = crate::luafile::now_unix();
        let good = good_fold(at);
        let skip = |client: &str, fold: &str| match parse_forever_fold(&fold_file(client, fold)).unwrap() {
            ParsedFold::Skipped { at, why } => (at, why),
            other => panic!("expected a skip, got {other:?}"),
        };
        let cases: Vec<(String, FoldSkip)> = vec![
            (good.replace(r#"realm = "R""#, r#"realm = """#), FoldSkip::NoRealm),
            (good.replace(r#"realm = "R", "#, ""), FoldSkip::NoRealm),
            (good.replace(r#"realm = "R""#, r#"realm = "  ""#), FoldSkip::NoRealm),
            (good.replace(r#"realm = "R""#, &format!(r#"realm = "{}""#, "r".repeat(65))), FoldSkip::RealmTooLong),
            (good.replace(ITEM, "items = {}"), FoldSkip::NoItems),
            (good.replace(ITEM, r#"items = { [1] = 5 }"#), FoldSkip::NoItems),
            (good.replace(r#""replicate""#, r#""dump""#), FoldSkip::UnknownSource("dump".into())),
            (good.replace(r#"build = "1.60.1.71037", "#, ""), FoldSkip::Missing("build")),
            (good.replace("v = 2, ", ""), FoldSkip::Missing("v")),
            (good.replace("itemCount = 1", r#"itemCount = "x""#), FoldSkip::Missing("itemCount")),
        ];
        for (fold, want) in cases {
            assert_eq!(skip(CLIENT, &fold), (at, want), "{fold}");
        }
        let many: String = (1..=MAX_ITEMS + 1).map(|i| format!("[{i}] = \"1\",")).collect();
        assert_eq!(skip(CLIENT, &good.replace(ITEM, &format!("items = {{ {many} }}"))).1, FoldSkip::TooManyItems(MAX_ITEMS + 1));
        assert_eq!(skip(CLIENT, &good_fold(0)), (0, FoldSkip::BadTime));
        assert_eq!(skip(CLIENT, &good.replace(&format!("at = {at}, "), "")), (0, FoldSkip::Missing("at")), "no at: logged under 0");
        assert_eq!(skip(r#"interface = 16001, build = "x", regionId = 3"#, &good).1, FoldSkip::Client);
        assert_eq!(skip(r#"interface = 16001, build = "1.60.1.71037""#, &good).1, FoldSkip::Client);
        assert!(matches!(parse_forever_fold(&fold_file(CLIENT, &good)).unwrap(), ParsedFold::Upload(_)));
    }

    #[test]
    fn the_server_is_read_only_as_up_to_ten_digits() {
        let good = good_fold(crate::luafile::now_unix());
        let server = |value: &str| {
            let fold = good.replace(ITEM, &format!("server = {value}, {ITEM}"));
            parse_forever_upload(&fold_file(CLIENT, &fold)).unwrap().expect("sent").fold.server
        };
        assert_eq!(server(r#""6949""#).as_deref(), Some("6949"));
        assert_eq!(server(r#""1234567890""#).as_deref(), Some("1234567890"));
        for bad in [r#""""#, r#""12345678901""#, r#"" 6949""#, r#""69a9""#, r#""-1""#, r#""६९""#, "6949", "true"] {
            assert_eq!(server(bad), None, "{bad}");
        }
        let missing = parse_forever_upload(&fold_file(CLIENT, &good)).unwrap().unwrap();
        assert_eq!(missing.fold.server, None);
        assert!(serde_json::to_value(&missing).unwrap()["fold"].get("server").is_none());
    }

    // Forever 1.60.1.71037 names no realm; GoldCap 0.31.2 writes the GUID's server instead, and
    // goldcap.gg files the fold by it. Without a valid server it stays a 'no realm' skip.
    #[test]
    fn a_realmless_fold_with_a_server_is_sent_without_a_realm() {
        let realmless = good_fold(crate::luafile::now_unix()).replace(r#"realm = "R", "#, "");
        let fold = realmless.replace(ITEM, &format!(r#"server = "6949", {ITEM}"#));
        let up = parse_forever_upload(&fold_file(CLIENT, &fold)).unwrap().expect("sent by its server");
        let json = serde_json::to_value(&up).unwrap();
        let mut keys: Vec<&str> = json["fold"].as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, vec!["at", "build", "interface", "itemCount", "items", "region", "server", "source", "v"]);
        assert_eq!(json["fold"]["server"], "6949");
        let with_realm = fold.replace("region = 3, ", r#"region = 3, realm = "R", "#);
        let json = serde_json::to_value(parse_forever_upload(&fold_file(CLIENT, &with_realm)).unwrap().unwrap()).unwrap();
        assert_eq!((json["fold"]["realm"].as_str(), json["fold"]["server"].as_str()), (Some("R"), Some("6949")));
        for no_server in [realmless.clone(), realmless.replace(ITEM, &format!(r#"server = "x", {ITEM}"#))] {
            let parsed = parse_forever_fold(&fold_file(CLIENT, &no_server)).unwrap();
            assert!(matches!(parsed, ParsedFold::Skipped { why: FoldSkip::NoRealm, .. }), "{parsed:?}");
        }
    }

    #[tokio::test]
    async fn every_rejection_is_put_in_the_players_words() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let cases = [
            (r#"{"status":"rejected","reason":"unknown_realm","market":null}"#, UNKNOWN_REALM_TEXT.to_string(), "unknown_realm"),
            (r#"{"status":"rejected","reason":"stale","market":"m"}"#, "The last scan was over a day old when it was sent".into(), "stale"),
            (r#"{"status":"rejected","reason":"brand_new","market":"m"}"#, "goldcap.gg refused the last scan (brand_new)".into(), "brand_new"),
            (r#"{"status":"rejected","market":"m"}"#, "goldcap.gg refused the last scan".into(), "no reason"),
        ];
        for (body, words, reason) in cases {
            let (base, _seen) = serve_once(answer("422 Unprocessable Entity", body));
            let out = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await;
            let UploadOutcome::Done { market, realm, note, refused, .. } = out else { panic!("{out:?}") };
            assert_eq!((market, realm, note.as_deref(), refused.as_deref()), (None, None, Some(words.as_str()), Some(reason)), "{body}");
        }
    }

    #[tokio::test]
    async fn a_scan_waiting_for_its_market_is_accepted_not_refused() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"pending_market","items":1974,"dropped":0}"#));
        let out = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await;
        let UploadOutcome::Done { market, realm, note, refused, impact } = out else { panic!("{out:?}") };
        assert_eq!((market, realm, note.as_deref(), refused, impact), (None, None, Some(PENDING_MARKET_TEXT), None, None));
    }

    #[test]
    fn no_fold_or_another_games_file_is_absent_not_skipped() {
        let no_fold = r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.71037", regionId = 3 } }"#;
        assert_eq!(parse_forever_fold(no_fold).unwrap(), ParsedFold::Absent);
        let retail = fold_file(r#"interface = 120100, build = "12.1.0.69933", regionId = 3"#, r#"v = 2, at = 1, realm = """#);
        assert_eq!(parse_forever_fold(&retail).unwrap(), ParsedFold::Absent);
    }

    fn both_file(fold: &str, blackwater: &str) -> String {
        format!(r#"GoldCapDB = {{ client = {{ {CLIENT} }}, foreverScan = {{ fold = {{ {fold} }}, blackwater = {{ {blackwater} }} }} }}"#)
    }
    fn blackwater_scan(at: i64) -> String {
        good_fold(at).replace("replicate", "browse").replace(ITEM, r#"items = { [2589] = "70,12,,b;", [2592] = "150,3,,b;" }"#)
    }

    #[test]
    fn a_save_with_both_scans_gives_both_each_its_own() {
        let now = crate::luafile::now_unix();
        let (ParsedFold::Upload(home), ParsedFold::Upload(blackwater)) = parse_scans(&both_file(&good_fold(now - 60), &blackwater_scan(now))).unwrap() else { panic!() };
        assert_eq!((home.fold.at, blackwater.fold.at), (now - 60, now));
        assert_eq!(home.fold.items.keys().collect::<Vec<_>>(), vec!["1"]);
        assert_eq!(blackwater.fold.items.keys().collect::<Vec<_>>(), vec!["2589", "2592"]);
        assert_eq!(blackwater.fold.items["2589"], "70,12,,b;");
        assert_eq!((blackwater.fold.source.as_str(), &blackwater.client), ("browse", &home.client));
    }

    #[test]
    fn an_older_addons_save_has_no_blackwater_scan_and_the_same_home_one() {
        let good = good_fold(crate::luafile::now_unix());
        let (home, blackwater) = parse_scans(&fold_file(CLIENT, &good)).unwrap();
        assert_eq!(blackwater, ParsedFold::Absent);
        assert_eq!(home, parse_scans(&both_file(&good, &blackwater_scan(1))).unwrap().0);
        assert!(matches!(home, ParsedFold::Upload(_)));
    }

    #[test]
    fn a_damaged_blackwater_scan_leaves_the_home_one_whole() {
        let now = crate::luafile::now_unix();
        let good = good_fold(now - 60);
        let (home, blackwater) = parse_scans(&both_file(&good, &blackwater_scan(now).replace("v = 2, ", ""))).unwrap();
        assert_eq!(blackwater, ParsedFold::Skipped { at: now, why: FoldSkip::Missing("v") });
        assert_eq!(home, parse_forever_fold(&fold_file(CLIENT, &good)).unwrap());
    }

    #[test]
    fn both_scans_of_a_file_are_kept_together_until_it_changes() {
        let now = crate::luafile::now_unix();
        let m = Market::new("both-cached", &both_file(&good_fold(now - 60), &blackwater_scan(now)), "");
        let ats = || match parse_forever_fold_cached(&m.file, &m.logger) {
            Some((ParsedFold::Upload(home), ParsedFold::Upload(blackwater))) => (home.fold.at, blackwater.fold.at),
            other => panic!("{other:?}"),
        };
        assert_eq!(ats(), (now - 60, now));
        // The same time and length: the file is not read again, whatever is in it.
        let saved = std::fs::metadata(&m.file).unwrap().modified().unwrap();
        std::fs::write(&m.file, both_file(&good_fold(now - 50), &blackwater_scan(now - 1))).unwrap();
        std::fs::File::options().write(true).open(&m.file).unwrap().set_modified(saved).unwrap();
        assert_eq!(ats(), (now - 60, now));
        m.rewrite(&both_file(&good_fold(now - 50), &blackwater_scan(now - 1)));
        assert_eq!(ats(), (now - 50, now - 1));
    }

    #[test]
    fn the_skip_words_for_the_player_and_for_the_log() {
        assert_eq!(FoldSkip::NoRealm.player_text(), "Your last scan has no realm name, so it was not sent. Update the GoldCap addon.");
        assert_eq!(FoldSkip::NoRealm.reason(), "no realm");
        assert_eq!(FoldSkip::UnknownSource("dump".into()).reason(), r#"unknown source "dump""#);
        assert_eq!(FoldSkip::Missing("at").reason(), "missing or corrupt field `at`");
        for why in [FoldSkip::Client, FoldSkip::Missing("v"), FoldSkip::RealmTooLong, FoldSkip::NoItems, FoldSkip::TooManyItems(1), FoldSkip::BadTime] {
            assert!(why.player_text().contains("so it was not sent"), "{why:?}");
        }
    }

    // The player report: Forever 1.60.1.71037 writes folds with no realm. The Companion says why
    // in the log once per fold and on the Status card, and never files the fold under a realm it
    // already knows — not Retail's hand-picked one, not the last accepted fold's.
    #[tokio::test]
    async fn a_realmless_fold_is_logged_once_shown_on_the_card_and_never_sent() {
        let root = machine("realmless");
        let file = put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config {
            companion_token: "tok".into(),
            realm_slug: "dentarg".into(),
            realm_auto: false,
            ..crate::config::Config::default()
        };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let state_path = root.join("s.json");
        let log = || std::fs::read_to_string(root.join("logs").join(crate::logging::LOG_FILE_NAME)).unwrap_or_default();
        let tick = |base: String, now: i64| {
            let (config, logger, store, state_path, root) = (&config, &logger, &store, &state_path, &root);
            async move { sync_forever_at_root(&crate::sync::build_client(), &base, root, config, logger, state_path, store, now).await }
        };

        // A good fold first, accepted: the install now knows a realm from goldcap.gg.
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"m","items":1974,"dropped":0}"#));
        let state = tick(base, 1).await;
        assert_eq!(state.installs.values().next().unwrap().realm.as_deref(), Some("Classic Beta PvE 2"));

        // Then a realm-less one. Port 9 answers nothing: an attempt to send would log a retry.
        let at = crate::luafile::now_unix();
        let realmless = good_fold(at).replace(r#"realm = "R", "#, "");
        std::fs::write(&file, fold_file(CLIENT, &realmless)).unwrap();
        let state = tick("http://127.0.0.1:9".into(), 2).await;
        let card = state.games.iter().find(|g| g.game == crate::games::GameKind::Forever).unwrap();
        assert_eq!(card.state.skipped.as_deref(), Some(FoldSkip::NoRealm.player_text()));
        assert_eq!(state.sent.values().copied().collect::<Vec<_>>(), vec![parse_forever_upload(REAL).unwrap().unwrap().fold.at]);
        let json = serde_json::to_string(card).unwrap();
        assert!(json.contains(r#""skipped":"Your last scan has no realm name"#), "{json}");

        // A /reload rewrites the file (a new length), the fold is the same: no second line.
        std::fs::write(&file, fold_file(CLIENT, &realmless) + "\n").unwrap();
        tick("http://127.0.0.1:9".into(), 3).await;
        let lines: Vec<_> = log().lines().filter(|l| l.contains("not sent (no realm")).map(String::from).collect();
        assert_eq!(lines.len(), 1, "{}", log());
        assert!(lines[0].contains(&format!("forever scan from _classic_beta_: not sent (no realm, at {at})")), "{}", lines[0]);
        assert!(!log().contains("forever scan from _classic_beta_: will retry"), "nothing was sent: {}", log());

        // A newer good fold clears the card's reason.
        std::fs::write(&file, fold_file(CLIENT, &good_fold(at + 1))).unwrap();
        let state = tick("http://127.0.0.1:9".into(), 4).await;
        assert_eq!(state.installs.values().next().unwrap().skipped, None);
        std::fs::remove_dir_all(&root).ok();
    }

    // A fold filed by its server: goldcap.gg refuses it while it knows no realm for that server,
    // and the card and the log say so; once it does, the card names the realm the site filed it
    // under, from the answer or else from that market's own prices.
    #[tokio::test]
    async fn a_realmless_fold_is_sent_by_its_server_and_the_card_names_the_realm_goldcap_knows() {
        let root = machine("by-server");
        let file = put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let state_path = root.join("s.json");
        let tick = |base: String, now: i64| {
            let (config, logger, store, state_path, root) = (&config, &logger, &store, &state_path, &root);
            async move { sync_forever_at_root(&crate::sync::build_client(), &base, root, config, logger, state_path, store, now).await }
        };
        let at = crate::luafile::now_unix();
        let by_server = |at: i64| good_fold(at).replace(r#"realm = "R", "#, "").replace(ITEM, &format!(r#"server = "6949", {ITEM}"#));
        let card = |state: &ForeverState| state.installs.values().next().unwrap().clone();

        std::fs::write(&file, fold_file(CLIENT, &by_server(at))).unwrap();
        let (base, seen) = serve_once(answer("422 Unprocessable Entity", r#"{"status":"rejected","reason":"unknown_realm","market":null}"#));
        let state = tick(base, 1).await;
        let request = seen.recv().unwrap();
        assert!(request.contains(r#""server":"6949""#) && !request.contains(r#""realm""#), "{request}");
        let entry = card(&state);
        assert_eq!((entry.skipped, entry.note.as_deref(), entry.market, entry.realm), (None, Some(UNKNOWN_REALM_TEXT), None, None));
        let log = std::fs::read_to_string(root.join("logs").join(crate::logging::LOG_FILE_NAME)).unwrap();
        assert!(log.contains(&format!("forever scan from _classic_beta_: refused by goldcap.gg (unknown_realm): {UNKNOWN_REALM_TEXT}")), "{log}");

        // The answer names the realm.
        std::fs::write(&file, fold_file(CLIENT, &by_server(at + 1)) + "\n").unwrap();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"eu-zul-horde","realm":"Zul'jin","items":1,"dropped":0}"#));
        let entry = card(&tick(base, 2).await);
        assert_eq!((entry.note, entry.market.as_deref(), entry.realm.as_deref()), (None, Some("eu-zul-horde"), Some("Zul'jin")));

        // The same market again, its answer naming none: the realm stays.
        std::fs::write(&file, fold_file(CLIENT, &by_server(at + 2)) + &"\n".repeat(2)).unwrap();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"eu-zul-horde","items":1,"dropped":0}"#));
        assert_eq!(card(&tick(base, 3).await).realm.as_deref(), Some("Zul'jin"));

        // Another market and no realm in the answer: the market's prices name it, card and addon.
        std::fs::write(&file, fold_file(CLIENT, &by_server(at + 3)) + &"\n".repeat(3)).unwrap();
        let now = crate::luafile::now_unix();
        let (base, _seen) = serve_forever(vec![
            answer("200 OK", r#"{"status":"accepted","market":"eu-mirage-horde","items":1,"dropped":0,"impact":{"updated":1,"onlyYours":1,"firstOnMarket":false}}"#),
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}",
                body = format!("GCF1;eu-mirage-horde;3;Mirage Raceway;Horde;{now};I:1"), len = format!("GCF1;eu-mirage-horde;3;Mirage Raceway;Horde;{now};I:1").len()),
        ]);
        let state = tick(base, 4).await;
        let entry = card(&state);
        assert_eq!(entry.realm.as_deref(), Some("Mirage Raceway"));
        assert_eq!(entry.impact.map(|i| i.realm).as_deref(), Some("Mirage Raceway"));
        let lua = std::fs::read_to_string(root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData/AppData.lua")).unwrap();
        assert!(lua.contains("realm = 'Mirage Raceway'"), "{lua}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn state_round_trips_and_a_missing_or_broken_file_is_empty() {
        let dir = std::env::temp_dir().join(format!("goldcap-forever-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(STATE_FILE_NAME);
        assert_eq!(ForeverState::load_from(&path), ForeverState::default());
        let mut s = ForeverState::default();
        s.sent.insert("/x/GoldCap.lua".into(), 1790464249);
        s.installs.entry("/x".into()).or_default().market = Some("us-beta-classic-beta-pve-2-horde".into());
        s.save_to(&path).unwrap();
        assert_eq!(ForeverState::load_from(&path), s);
        std::fs::write(&path, "{nope").unwrap();
        assert_eq!(ForeverState::load_from(&path), ForeverState::default());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_gcf1_body_is_kept_only_for_its_own_market() {
        let body = "GCF1;us-beta-x-horde;90;Classic Beta PvE 2;Horde;1790000000;I:2589=68=70=69=79=7000=2=0,2592=255=269===2029=1=20";
        assert_eq!(summarize_gcf1(body, "us-beta-x-horde"), Ok(CrowdSummary { items: 2, ts: 1_790_000_000 }));
        assert!(summarize_gcf1(body, "us-beta-y-horde").is_err(), "another market");
        assert!(summarize_gcf1("GCM1;eu;1;I:1=2", "us-beta-x-horde").is_err(), "retail's payload");
        assert!(summarize_gcf1("GCF1;us-beta-x-horde;90;R;-;1;I:", "us-beta-x-horde").is_err(), "no items");
        assert!(summarize_gcf1("no_data", "us-beta-x-horde").is_err());
    }

    #[tokio::test]
    async fn prices_come_back_revalidated_and_stop_being_written_when_three_days_old() {
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let logger = crate::logging::Logger::new(&std::env::temp_dir().join(format!("goldcap-forever-log-{}", std::process::id()))).unwrap();
        let body = "GCF1;m;90;R;Horde;1790000000;I:1=2=2===3=1=0";
        let (base, _seen) = serve_once(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nETag: W/\"gcf1-m-1790000100\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ));
        let got = refresh_crowd_at(&crate::sync::build_client(), &base, &store, "/wow/_classic_beta_", "m", 1, &logger, 1_790_000_600).await;
        assert_eq!(got, Some((body.to_string(), CrowdSummary { items: 1, ts: 1_790_000_000 })));

        let (base, seen) = serve_once("HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into());
        let again = refresh_crowd_at(&crate::sync::build_client(), &base, &store, "/wow/_classic_beta_", "m", 1, &logger, 1_790_000_900).await;
        assert!(again.is_some());
        let request = seen.recv().unwrap().to_ascii_lowercase();
        assert!(request.contains("if-none-match: w/\"gcf1-m-1790000100\""), "{request}");
        assert!(request.contains("market=m "), "the first form is asked for as it always was: {request}");

        // Three days on and the site unreachable: the kept body is no longer written.
        let late = refresh_crowd_at(&crate::sync::build_client(), "http://127.0.0.1:9", &store, "/wow/_classic_beta_", "m", 1, &logger, 1_790_000_000 + CROWD_MAX_AGE_SECS + 1).await;
        assert_eq!(late, None);
    }

    #[tokio::test]
    async fn an_addon_that_reads_a_newer_form_is_asked_for_in_it_and_never_loses_its_prices_to_the_change() {
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let logger = crate::logging::Logger::new(&std::env::temp_dir().join(format!("goldcap-forever-form-log-{}", std::process::id()))).unwrap();
        let client = crate::sync::build_client();
        let answer = |body: &str, etag: &str| {
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        };
        let ask = |base: String, format: u16| {
            let (client, store, logger) = (&client, &store, &logger);
            async move { refresh_crowd_at(client, &base, store, "/wow/_forever_", "m", format, logger, 1_790_000_600).await.map(|(body, _)| body) }
        };
        let first = "GCF1;m;90;R;Horde;1790000000;I:1=2=2===3=1=0;H:168;V:1=0=1=1=5=5";
        let second = "GCF1;m;90;R;Horde;1790000000;I:1=2=2===3=1=0;H:168;K:1=0001.5";

        let (base, _seen) = serve_once(answer(first, "W/\"one\""));
        assert_eq!(ask(base, 1).await.as_deref(), Some(first));
        // The addon was updated and the site cannot be reached: the new addon reads the old form.
        assert_eq!(ask("http://127.0.0.1:9".into(), 2).await.as_deref(), Some(first));
        // Reached: asked for in the new form, with no tag of the old one.
        let (base, seen) = serve_once(answer(second, "W/\"two\""));
        assert_eq!(ask(base, 2).await.as_deref(), Some(second));
        let request = seen.recv().unwrap().to_ascii_lowercase();
        assert!(request.contains("?market=m&format=2 "), "{request}");
        assert!(!request.contains("if-none-match"), "{request}");
        let (base, seen) = serve_once("HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into());
        assert_eq!(ask(base, 2).await.as_deref(), Some(second));
        assert!(seen.recv().unwrap().to_ascii_lowercase().contains("if-none-match: w/\"two\""));

        // Back to an older addon: it cannot read the newer form, so none of it is written, and the site is
        // asked as before the update.
        assert_eq!(ask("http://127.0.0.1:9".into(), 1).await, None);
        let (base, seen) = serve_once(answer(first, "W/\"one\""));
        assert_eq!(ask(base, 1).await.as_deref(), Some(first));
        let request = seen.recv().unwrap().to_ascii_lowercase();
        assert!(request.contains("?market=m ") && !request.contains("if-none-match"), "{request}");
    }

    const GEAR_BODY: &str = "G:70=95=3,2589=7000=4900=6650,4306=15000=10500=14250";
    const NOT_MODIFIED: &str = "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    fn gear_answer(body: &str, etag: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    fn gear_logger() -> crate::logging::Logger {
        crate::logging::Logger::new(&std::env::temp_dir().join(format!("goldcap-forever-gear-log-{}", std::process::id()))).unwrap()
    }

    #[test]
    fn a_gear_body_is_used_only_when_it_is_exactly_one_g_section() {
        for good in ["G:70=95=3", GEAR_BODY, "G:100=100=14,1=1=1=1,999999999=999999999999=0=999999999999"] {
            assert_eq!(check_gear(good), Ok(()), "{good}");
        }
        let too_long = format!("G:70=95=3{}", ",123456789=123456789012=123456789012=123456789012".repeat(3000));
        assert!(too_long.len() > GEAR_MAX_BYTES);
        let bad = [
            "", "G:", "G:70=95", "G:70=95=3=1", "G:1000=95=3", "G:70=95=100", "G:70=95=3,", "G:70=95=3,1=2=3",
            "G:70=95=3,1=2=3=4=5", "G:70=95=3,1234567890=1=1=1", "G:70=95=3,1=1234567890123=1=1", "G:70==3",
            "g:70=95=3", " G:70=95=3", "G:70=95=3\n", "G:70=95=3;", "G:70=95=3;I:1=2", "G:-1=95=3", "G:7a=95=3",
            "G:70=95=3,1=2=3='4", "G:70=95=3,1=2=3=\"4", "G:70=95=3\\", "G:70=95=3\u{7}", "G:\u{663}=95=3",
            "GCF1;m;90;R;Horde;1;I:1=2=2===3=1=0", r#"{"error":"no_data"}"#, too_long.as_str(),
        ];
        for body in bad {
            assert!(check_gear(body).is_err(), "{body:?}");
        }
        assert!(check_gear(&too_long).unwrap_err().contains("byte cap"));
        assert!(!check_gear("G:70=95=3,'secret").unwrap_err().contains("secret"), "the log names the length, never the body");
    }

    #[tokio::test]
    async fn the_gear_list_is_asked_for_under_the_token_and_revalidated_by_its_etag() {
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let logger = gear_logger();
        let client = crate::sync::build_client();
        let (base, seen) = serve_once(gear_answer(GEAR_BODY, "W/\"gcg-m-1\""));
        let got = refresh_gear_at(&client, &base, &store, "/wow/_forever_", "m", "tok", &logger, 1_790_000_000).await;
        assert_eq!(got, GearAnswer { body: Some(GEAR_BODY.into()), state: GearState::Pro, fetched_at: Some(1_790_000_000) });
        let request = seen.recv().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /v1/companion/forever-gear?market=m "), "{request}");
        assert!(request.contains("authorization: bearer tok"), "{request}");
        assert!(request.contains("user-agent: goldcap-companion/"), "{request}");
        assert!(!request.contains("if-none-match"), "nothing kept yet: {request}");

        let (base, seen) = serve_once(NOT_MODIFIED.into());
        let again = refresh_gear_at(&client, &base, &store, "/wow/_forever_", "m", "tok", &logger, 1_790_000_600).await;
        assert_eq!(again.body.as_deref(), Some(GEAR_BODY), "a 304 keeps the list");
        assert_eq!((again.state, again.fetched_at), (GearState::Pro, Some(1_790_000_600)));
        assert!(seen.recv().unwrap().to_ascii_lowercase().contains("if-none-match: w/\"gcg-m-1\""));
        assert_eq!(store.lock().unwrap()["/wow/_forever_"].fetched_at, 1_790_000_600, "the 304 confirmed it now");

        // Paired again to another account: the list is not handed over, and its ETag is not sent.
        let (base, seen) = serve_once(answer("403 Forbidden", r#"{"error":"not_pro"}"#));
        let other = refresh_gear_at(&client, &base, &store, "/wow/_forever_", "m", "another", &logger, 1_790_000_900).await;
        assert_eq!(other, GearAnswer { body: None, state: GearState::NotPro, fetched_at: None });
        assert!(!seen.recv().unwrap().to_ascii_lowercase().contains("if-none-match"));
        assert!(store.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_kept_gear_list_outlives_an_outage_for_a_day_and_no_longer() {
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let logger = gear_logger();
        let client = crate::sync::build_client();
        let t0 = 1_790_000_000;
        let (base, _seen) = serve_once(gear_answer(GEAR_BODY, "W/\"gcg-m-1\""));
        assert!(refresh_gear_at(&client, &base, &store, "/wow/_forever_", "m", "tok", &logger, t0).await.body.is_some());

        // Nobody listening, then a 5xx: kept, within the day since the site sent it, and the card
        // learns from when.
        let kept = GearAnswer { body: Some(GEAR_BODY.into()), state: GearState::Kept, fetched_at: Some(t0) };
        let down = refresh_gear_at(&client, "http://127.0.0.1:9", &store, "/wow/_forever_", "m", "tok", &logger, t0 + GEAR_KEEP_SECS - 60).await;
        assert_eq!(down, kept);
        let (base, _seen) = serve_once(answer("502 Bad Gateway", "<html>"));
        let unwell = refresh_gear_at(&client, &base, &store, "/wow/_forever_", "m", "tok", &logger, t0 + GEAR_KEEP_SECS - 30).await;
        assert_eq!(unwell, kept);
        // A rate limit is an outage too: it does not cost a Pro player the list.
        let (base, _seen) = serve_once(answer("429 Too Many Requests", r#"{"error":"rate_limited"}"#));
        let limited = refresh_gear_at(&client, &base, &store, "/wow/_forever_", "m", "tok", &logger, t0 + GEAR_KEEP_SECS).await;
        assert_eq!(limited, kept);

        // A second past the day: dropped, and not kept for later either.
        let late = refresh_gear_at(&client, "http://127.0.0.1:9", &store, "/wow/_forever_", "m", "tok", &logger, t0 + GEAR_KEEP_SECS + 1).await;
        assert_eq!(late, GearAnswer { body: None, state: GearState::Failed, fetched_at: None });
        assert!(store.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn every_answer_but_an_outage_forgets_the_kept_gear_list() {
        let logger = gear_logger();
        let client = crate::sync::build_client();
        let cases = [
            (answer("401 Unauthorized", r#"{"error":"unauthorized"}"#), GearState::Unpaired),
            (answer("403 Forbidden", r#"{"error":"not_pro"}"#), GearState::NotPro),
            (answer("404 Not Found", r#"{"error":"no_data"}"#), GearState::NoList),
            (answer("400 Bad Request", r#"{"error":"bad_request"}"#), GearState::Failed),
            (gear_answer("G:70=95=3,2589=7000=4900", "W/\"gcg-m-2\""), GearState::Failed),
            (gear_answer("G:70=95=3,2589=7000=4900=6650 \n,4306=15000=10500=14250", "W/\"gcg-m-2\""), GearState::Failed),
            (NOT_MODIFIED.to_string(), GearState::Failed),
        ];
        for (refusal, state) in cases {
            let store = std::sync::Mutex::new(std::collections::HashMap::new());
            let (base, _seen) = serve_forever(vec![gear_answer(GEAR_BODY, "W/\"gcg-m-1\""), refusal.clone()]);
            assert!(refresh_gear_at(&client, &base, &store, "/wow/_forever_", "m", "tok", &logger, 1).await.body.is_some());
            // A 304 that comes back for another market's ETag is still no list for this one.
            let slug = if refusal == NOT_MODIFIED { "n" } else { "m" };
            let got = refresh_gear_at(&client, &base, &store, "/wow/_forever_", slug, "tok", &logger, 2).await;
            assert_eq!(got, GearAnswer::none(state), "{refusal}");
            assert!(store.lock().unwrap().is_empty(), "{refusal}");
        }
    }

    fn machine(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("goldcap-forever-machine-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn put(root: &std::path::Path, folder: &str, lua: &str) -> std::path::PathBuf {
        let sv = root.join(folder).join("WTF").join("Account").join("A").join("SavedVariables");
        std::fs::create_dir_all(&sv).unwrap();
        std::fs::write(sv.join("GoldCap.lua"), lua).unwrap();
        sv.join("GoldCap.lua")
    }
    fn files_under(dir: &std::path::Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.path().is_dir() { out.extend(files_under(&e.path())); } else { out.push(e.path().to_string_lossy().into_owned()); }
        }
        out.sort();
        out
    }

    #[tokio::test]
    async fn a_retail_only_machine_gets_no_request_and_no_new_file() {
        let root = machine("retail-only");
        put(&root, "_retail_", r#"GoldCapDB = { client = { interface = 120100, build = "12.1.0.69933" }, ledger = {} }"#);
        let before = files_under(&root);
        let config = crate::config::Config {
            retail_enabled: true,
            wow_retail_path: root.join("_retail_").to_string_lossy().into_owned(),
            forever_root_path: root.to_string_lossy().into_owned(),
            companion_token: "tok".into(),
            ..crate::config::Config::default()
        };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        // Port 9 answers nothing: any request would be a Retry logged; none must be made at all.
        let state = sync_forever_at(&crate::sync::build_client(), "http://127.0.0.1:9", &config, &logger, &root.join("state").join(STATE_FILE_NAME), &store, 1_790_000_000).await;
        assert_eq!(state.sent.len(), 0);
        // No Forever install ever seen: no games list either, exactly like 1.13.0 (fix round 1 I1).
        assert!(state.games.is_empty(), "{:?}", state.games);
        assert_eq!(files_under(&root), before, "nothing new under the WoW root: no forever.json, and no word in the log");
        assert!(!root.join("_retail_/Interface/AddOns/GoldCap_AppData").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn retail_and_forever_side_by_side_only_forever_is_touched() {
        let root = machine("both");
        put(&root, "_retail_", r#"GoldCapDB = { client = { interface = 120100, build = "12.1.0.69933" }, ledger = {} }"#);
        let sv = put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config {
            wow_retail_path: root.join("_retail_").to_string_lossy().into_owned(),
            forever_root_path: root.to_string_lossy().into_owned(),
            companion_token: "tok".into(),
            ..crate::config::Config::default()
        };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let (base, seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"m","items":1974,"dropped":0}"#));
        let state_path = root.join("state").join(STATE_FILE_NAME);
        let state = sync_forever_at(&crate::sync::build_client(), &base, &config, &logger, &state_path, &store, 1_790_464_500).await;
        assert!(seen.recv().unwrap().to_ascii_lowercase().starts_with("post /v1/forever/scans"));
        assert_eq!(state.sent.get(&sv.to_string_lossy().into_owned()), Some(&1_790_464_249));
        // The Forever install got its own AppData; retail's folder got nothing.
        let forever_dir = root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData");
        assert!(forever_dir.join(crate::luafile::FOREVER_TOC_FILE_NAME).is_file());
        assert!(std::fs::read_to_string(forever_dir.join(crate::luafile::LUA_FILE_NAME)).unwrap().contains("foreverUpload = true, foreverBlackwaterUpload = true"));
        assert!(!root.join("_retail_/Interface/AddOns/GoldCap_AppData").exists());
        // The same fold on the next tick is not sent again (no server is listening now).
        let again = sync_forever_at(&crate::sync::build_client(), "http://127.0.0.1:9", &config, &logger, &state_path, &store, 1_790_464_900).await;
        assert_eq!(again.installs.values().next().unwrap().market.as_deref(), Some("m"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn mailed_lots_reach_each_games_app_data_unpaired_offline_and_never_the_other_game() {
        let root = machine("transfers");
        let now = crate::luafile::now_unix();
        let lot = |key: &str, at: i64| {
            format!(r#"{{ key = "{key}", from = "Meolis-Tarren Mill", to = "Veolis", region = "eu", itemID = 108352, positionKey = "item:108352:12:0:0", qty = 38, total = 7596482, acquiredAt = 1796000000, source = "sniper", at = {at} }}"#)
        };
        let save = |folder: &str, account: &str, lua: String| {
            let sv = root.join(folder).join("WTF").join("Account").join(account).join("SavedVariables");
            std::fs::create_dir_all(&sv).unwrap();
            std::fs::write(sv.join("GoldCap.lua"), lua).unwrap();
        };
        // Each game's account A parked a lot; Forever's account B already booked another one.
        save("_retail_", "A", format!(r#"GoldCapDB = {{ client = {{ interface = 120107, build = "12.1.7.70000", regionId = 3 }}, acquisitionTransfers = {{ v = 1, lots = {{ {} }} }} }}"#, lot("retail-1", now - 600)));
        save("_forever_", "A", format!(r#"GoldCapDB = {{ client = {{ {CLIENT} }}, acquisitionTransfers = {{ v = 1, lots = {{ {}, {} }} }} }}"#, lot("forever-1", now - 600), lot("forever-booked", now - 900)));
        save("_forever_", "B", format!(r#"GoldCapDB = {{ client = {{ {CLIENT} }}, acquisitionTransfers = {{ v = 1, lots = {{}}, claimed = {{ ["forever-booked"] = {} }} }} }}"#, now - 300));
        let config = crate::config::Config {
            wow_retail_path: root.join("_retail_").to_string_lossy().into_owned(),
            forever_root_path: root.to_string_lossy().into_owned(),
            ..crate::config::Config::default()
        };
        assert!(config.companion_token.is_empty(), "never paired");
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());

        // Nothing listens on port 9: no token and no network, and the Forever leg still writes.
        sync_forever_at(&crate::sync::build_client(), "http://127.0.0.1:9", &config, &logger, &root.join("state").join(STATE_FILE_NAME), &store, now).await;
        let forever = std::fs::read_to_string(root.join("_forever_/Interface/AddOns/GoldCap_AppData").join(crate::luafile::LUA_FILE_NAME)).unwrap();
        assert!(forever.starts_with("GoldCap_AppData = { transfers = { { key = 'forever-1', "), "{forever}");
        assert!(forever.ends_with(&format!(", at = {} }} }}, writtenAt = {now} }}\n", now - 600)), "{forever}");
        assert!(!forever.contains("forever-booked") && !forever.contains("retail-1"), "{forever}");

        // Retail's prices write carries retail's lot alone.
        crate::sync::apply_import_string(&root.join("_retail_"), "GCS1;eu;x;1;I:1=2", None, &[]).unwrap();
        let retail = std::fs::read_to_string(root.join("_retail_/Interface/AddOns/GoldCap_AppData").join(crate::luafile::LUA_FILE_NAME)).unwrap();
        assert!(retail.starts_with("GoldCap_AppData = { importString = 'GCS1;eu;x;1;I:1=2', transfers = { { key = 'retail-1', "), "{retail}");
        assert!(!retail.contains("forever-"), "{retail}");
        std::fs::remove_dir_all(&root).ok();
    }

    // The two-drives case: Retail lives under one WoW folder, Forever's client under a
    // completely separate one (its own `forever_root_path`, standing in for e.g. `D:\Games\World
    // of Warcraft`). sync_forever must scan Forever's own root, never Retail's — a config that
    // only set wow_retail_path (no forever_root_path) must not fall back through it.
    #[tokio::test]
    async fn sync_forever_uses_the_forever_root_when_retail_lives_on_a_different_drive() {
        let retail_drive = machine("two-drives-retail");
        let forever_drive = machine("two-drives-forever");
        put(&retail_drive, "_retail_", r#"GoldCapDB = { client = { interface = 120100, build = "12.1.0.69933" }, ledger = {} }"#);
        let sv = put(&forever_drive, "_classic_beta_", REAL);

        let config = crate::config::Config {
            wow_retail_path: retail_drive.join("_retail_").to_string_lossy().into_owned(),
            forever_root_path: forever_drive.to_string_lossy().into_owned(),
            companion_token: "tok".into(),
            ..crate::config::Config::default()
        };
        let logger = crate::logging::Logger::new(&forever_drive.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let (base, seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"m","items":1974,"dropped":0}"#));
        let state_path = forever_drive.join("state").join(STATE_FILE_NAME);
        let state = sync_forever_at(&crate::sync::build_client(), &base, &config, &logger, &state_path, &store, 1_790_464_500).await;

        assert!(seen.recv().unwrap().to_ascii_lowercase().starts_with("post /v1/forever/scans"));
        assert_eq!(state.sent.get(&sv.to_string_lossy().into_owned()), Some(&1_790_464_249));
        // Nothing was ever written under the retail drive — it was never scanned at all.
        assert!(!retail_drive.join("_retail_/Interface/AddOns/GoldCap_AppData").exists());

        std::fs::remove_dir_all(&retail_drive).ok();
        std::fs::remove_dir_all(&forever_drive).ok();
    }

    // The Status screen's Forever card reads realm/faction/item count straight off the
    // snapshot rather than re-parsing the market slug in JS — this is where those get filled in.
    #[tokio::test]
    async fn an_accepted_fold_records_realm_faction_and_item_count_for_the_status_card() {
        let root = machine("realm-faction");
        put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"m","items":1974,"dropped":0}"#));
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        let entry = state.installs.values().next().unwrap();
        assert_eq!(entry.realm.as_deref(), Some("Classic Beta PvE 2"));
        assert_eq!(entry.faction.as_deref(), Some("Horde"));
        assert_eq!(entry.sent_items, Some(1974));
        std::fs::remove_dir_all(&root).ok();
    }

    // fix round 1 M7's rule extended to realm/faction: a quarantined answer must not overwrite
    // a good fold's realm with a stale one's.
    #[tokio::test]
    async fn a_quarantined_fold_does_not_overwrite_the_realm_or_faction() {
        let up = parse_forever_upload(REAL).unwrap().unwrap();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"quarantined","market":"m","items":1,"dropped":0,"reason":"unlinked"}"#));
        let UploadOutcome::Done { market, .. } = upload_fold(&crate::sync::build_client(), &base, "tok", &up).await else { panic!() };
        assert_eq!(market, None, "quarantined never sets a market, so nothing overwrites realm/faction either");
    }

    // "written to the addon" is local write time, distinct from crowd_ts (the site's own
    // snapshot age) — this is what the Status screen's "crowd prices written ... <age>" reads.
    #[tokio::test]
    async fn crowd_written_at_is_set_when_the_addon_file_actually_carries_prices() {
        let root = machine("crowd-written");
        put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());

        // First tick: the scan upload succeeds and returns a market, but no crowd payload is
        // ever requested from a server the test never serves a second answer from — the
        // sequential serve_once server only answers the scan POST, so refresh_crowd_at's GET
        // fails and nothing is kept: crowd_written_at must stay unset.
        let (base, _seen) = serve_once(answer("200 OK", r#"{"status":"accepted","market":"m","items":1,"dropped":0}"#));
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        let entry = state.installs.values().next().unwrap();
        assert_eq!(entry.crowd_written_at, None, "no crowd payload was ever fetched");
        std::fs::remove_dir_all(&root).ok();
    }

    // The answer's numbers reach the Status card (installs[dir].impact) and, per SavedVariables
    // file, the addon (impacts[file] -> `foreverImpact` in AppData.lua). A later answer without
    // numbers (an old site) clears both, so nothing older sits under a newer "Scan uploaded".
    #[tokio::test]
    async fn the_scan_impact_reaches_the_card_and_the_addon_and_the_next_answer_replaces_it() {
        let root = machine("impact");
        let sv = put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let state_path = root.join("s.json");
        let lua_path = root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData/AppData.lua");
        let file_key = sv.to_string_lossy().into_owned();

        let (base, _seen) = serve_once(answer("200 OK", &impact_of("accepted", r#","impact":{"updated":412,"onlyYours":38,"firstOnMarket":false}"#)));
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &state_path, &store, 1_790_464_500).await;
        let want = ScanImpact {
            at: 1_790_464_249,
            sent_at: 1_790_464_500,
            updated: 412,
            only_yours: 38,
            first: false,
            realm: "Classic Beta PvE 2".into(),
            faction: Some("Horde".into()),
        };
        assert_eq!(state.impacts.get(&file_key), Some(&want));
        assert_eq!(state.installs.values().next().unwrap().impact.as_ref(), Some(&want));
        assert_eq!(state.games[0].state.impact.as_ref(), Some(&want), "the Status screen reads it off the game row");
        assert_eq!(
            std::fs::read_to_string(&lua_path).unwrap(),
            "GoldCap_AppData = { foreverUpload = true, foreverBlackwaterUpload = true, foreverImpact = { { at = 1790464249, updated = 412, onlyYours = 38, realm = 'Classic Beta PvE 2', faction = 'Horde' } }, writtenAt = 1790464500 }\n"
        );
        // It is kept on disk: a restart still has it.
        assert_eq!(ForeverState::load_from(&state_path).impacts.get(&file_key), Some(&want));

        // A new fold, answered by a site that sends no numbers: both are cleared.
        let newer = std::fs::read_to_string(&sv).unwrap().replace("[\"at\"] = 1790464249,", "[\"at\"] = 1790464300,") + "\n-- saved again\n";
        std::fs::write(&sv, newer).unwrap();
        let (base, _seen) = serve_once(answer("200 OK", &impact_of("accepted", "")));
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &state_path, &store, 1_790_464_800).await;
        assert_eq!(state.sent.get(&file_key), Some(&1_790_464_300));
        assert!(state.impacts.is_empty());
        assert_eq!(state.installs.values().next().unwrap().impact, None);
        assert_eq!(
            std::fs::read_to_string(&lua_path).unwrap(),
            "GoldCap_AppData = { foreverUpload = true, foreverBlackwaterUpload = true, writtenAt = 1790464800 }\n",
            "no numbers, no key"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    // One install can hold two WoW accounts: each SavedVariables file keeps its own result, and
    // both go to the addon (which prints only the one whose fold it holds).
    #[tokio::test]
    async fn two_accounts_keep_one_result_each() {
        let root = machine("impact-two");
        let a = put(&root, "_classic_beta_", REAL);
        let sv_b = root.join("_classic_beta_/WTF/Account/B/SavedVariables");
        std::fs::create_dir_all(&sv_b).unwrap();
        std::fs::write(sv_b.join("GoldCap.lua"), std::fs::read_to_string(&a).unwrap().replace("[\"at\"] = 1790464249,", "[\"at\"] = 1790464300,")).unwrap();
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let (base, _seen) = serve_forever(vec![
            answer("200 OK", &impact_of("accepted", r#","impact":{"updated":10,"onlyYours":1,"firstOnMarket":false}"#)),
            answer("200 OK", &impact_of("accepted", r#","impact":{"updated":20,"onlyYours":20,"firstOnMarket":true}"#)),
        ]);
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1_790_464_500).await;
        assert_eq!(state.impacts.len(), 2);
        let lua = std::fs::read_to_string(root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData/AppData.lua")).unwrap();
        assert_eq!(lua.matches("{ at = ").count(), 2, "{lua}");
        std::fs::remove_dir_all(&root).ok();
    }

    // A forever.json from 1.15.0 (no impact keys) loads into 1.16.0, and a 1.16.0 one loads into
    // 1.15.0's shape too: unknown keys were always ignored (the structs do not deny them).
    #[test]
    fn forever_json_is_compatible_in_both_directions() {
        let old = r#"{"sent":{"/a":1},"installs":{"/w":{"market":"m","realm":"R","lastSentAt":5,"sentItems":3,"unauthorized":false}},"games":[]}"#;
        let loaded: ForeverState = serde_json::from_str(old).unwrap();
        assert!(loaded.impacts.is_empty());
        assert_eq!(loaded.installs["/w"].impact, None);
        assert_eq!(loaded.installs["/w"].sent_items, Some(3));

        let mut new = loaded.clone();
        let impact = ScanImpact { at: 9, sent_at: 10, updated: 4, only_yours: 2, first: true, realm: "R".into(), faction: None };
        new.impacts.insert("/a".into(), impact.clone());
        new.installs.get_mut("/w").unwrap().impact = Some(impact);
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<ForeverState>(&text).unwrap(), new);
        assert!(text.contains(r#""onlyYours":2"#) && text.contains(r#""sentAt":10"#), "{text}");

        // The same for the recipe sources: a file from before them loads with none, and one with
        // them comes back whole.
        assert!(loaded.sources_sent.is_empty() && loaded.sources_stamps.is_empty());
        new.sources_sent.insert("/a".into(), [("t:11044".to_string(), 1794681535), ("v:3534".to_string(), 1794700233)].into());
        new.sources_stamps.insert("/a".into(), (7, 42));
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<ForeverState>(&text).unwrap(), new);
        assert!(text.contains(r#""sources_sent":{"/a":{"t:11044":1794681535,"v:3534":1794700233}}"#), "{text}");
        assert!(text.contains(r#""sources_stamps":{"/a":[7,42]}"#), "{text}");

        // And for the player's own auctions.
        assert!(loaded.owned_lots_sent.is_empty() && loaded.owned_lots_stamps.is_empty());
        new.owned_lots_sent.insert("/a".into(), ["owned|101|1794653802|0".to_string()].into());
        new.owned_lots_stamps.insert("/a".into(), (7, 42));
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<ForeverState>(&text).unwrap(), new);
        assert!(text.contains(r#""owned_lots_sent":{"/a":["owned|101|1794653802|0"]}"#), "{text}");

        // And for the holdings.
        assert!(loaded.holdings_sent.is_empty() && loaded.holdings_stamps.is_empty());
        let readings = [("Alice-Realm|bags".to_string(), 1794600000)].into();
        new.holdings_sent.insert("/a".into(), crate::holdings::HoldingsSent { readings, sends_at: 1794597000 });
        new.holdings_stamps.insert("/a".into(), (7, 42));
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<ForeverState>(&text).unwrap(), new);
        assert!(text.contains(r#""holdings_sent":{"/a":{"readings":{"Alice-Realm|bags":1794600000},"sends_at":1794597000}}"#), "{text}");
        assert!(text.contains(r#""holdings_stamps":{"/a":[7,42]}"#), "{text}");
        let older: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(older.get("holdings_sent").is_some(), "unknown keys are ignored by older builds");

        // And for the loot counts.
        assert!(loaded.loot_sent.is_empty() && loaded.loot_stamps.is_empty());
        let taken = crate::forever_loot::LootSent { hash: "ab12".into(), region: 3, build: "1.60.1.70938".into() };
        new.loot_sent.insert("/a".into(), [("0123456789abcdef:3".to_string(), taken)].into());
        new.loot_stamps.insert("/a".into(), (7, 42));
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<ForeverState>(&text).unwrap(), new);
        assert!(text.contains(r#""loot_sent":{"/a":{"0123456789abcdef:3":{"hash":"ab12","region":3,"build":"1.60.1.70938"}}}"#), "{text}");
        assert!(text.contains(r#""loot_stamps":{"/a":[7,42]}"#), "{text}");

        // And for the loot names and the farm sessions.
        assert!(loaded.names_sent.is_empty() && loaded.names_stamps.is_empty());
        assert!(loaded.farm_sent.is_empty() && loaded.farm_stamps.is_empty());
        new.names_sent.insert("/a".into(), ["ab12".to_string()].into());
        new.farm_sent.insert("/a".into(), ["cd34".to_string()].into());
        new.farm_stamps.insert("/a".into(), (7, 42));
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<ForeverState>(&text).unwrap(), new);
        assert!(text.contains(r#""names_sent":{"/a":["ab12"]}"#) && text.contains(r#""farm_sent":{"/a":["cd34"]}"#), "{text}");

        // And for the Blackwater scans.
        assert!(loaded.blackwater_sent.is_empty());
        new.blackwater_sent.insert("/a".into(), 1794600000);
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<ForeverState>(&text).unwrap(), new);
        assert!(text.contains(r#""blackwater_sent":{"/a":1794600000}"#), "{text}");

        // And for a market looked up from the fold: a file from before it has none.
        assert_eq!(loaded.installs["/w"].market_lookup, None);
        let key = MarketKey { region: 3, server: Some("6949".into()), realm: String::new(), faction: Some("Horde".into()) };
        new.installs.get_mut("/w").unwrap().market_lookup = Some(key);
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<ForeverState>(&text).unwrap(), new);
        assert!(text.contains(r#""marketLookup":{"region":3,"server":"6949","realm":"","faction":"Horde"}"#), "{text}");
    }

    #[tokio::test]
    async fn a_paired_forever_install_sends_its_own_auctions_once_and_never_to_retail() {
        let root = machine("forever-lots");
        let sv = put(&root, "_forever_", r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70938", regionId = 3 }, ownedLots = {
          { auctionID = 101, itemID = 2589, isCommodity = true, quantity = 20, unitPrice = 1500, char = "Alice-CAMWOW EU5 Realm 7 PvE", region = "eu", seenAt = 1794653802, expiresAt = 1794680006 } } }"#);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let (base, seen) = serve_forever(vec![
            answer("200 OK", r#"{"accepted":1,"updated":0,"gone":0}"#),
            answer("200 OK", r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"free","freeLines":5,"game":"forever","runs":[]}"#),
        ]);
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        let first: Vec<String> = seen.try_iter().collect();
        assert_eq!(first.len(), 2, "{first:?}");
        assert!(first[0].to_ascii_lowercase().starts_with("post /v1/forever/owned-lots "), "{first:?}");
        assert!(!first.iter().any(|r| r.starts_with("POST /v1/owned-lots")), "{first:?}");
        let key = sv.to_string_lossy().into_owned();
        assert_eq!(state.owned_lots_sent.get(&key).map(|s| s.len()), Some(1));
        assert!(state.owned_lots_stamps.contains_key(&key));
        // Same file next tick: not re-read, not re-sent (nothing listens on port 9 anyway).
        let again = sync_forever_at_root(&crate::sync::build_client(), "http://127.0.0.1:9", &root, &config, &logger, &root.join("s.json"), &store, 2).await;
        assert_eq!(again.owned_lots_sent.get(&key).map(|s| s.len()), Some(1));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn the_forever_lists_answer_names_the_accounts_plan_and_a_failed_one_keeps_it() {
        let root = machine("forever-plan");
        put(&root, "_forever_", r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70938", regionId = 3 }, ownedLots = {
          { auctionID = 101, itemID = 2589, isCommodity = true, quantity = 20, unitPrice = 1500, char = "Alice-CAMWOW EU5 Realm 7 PvE", region = "eu", seenAt = 1794653802, expiresAt = 1794680006 } } }"#);
        // A token of its own: the plan store is the process's, shared with every other test.
        let token = "tok-forever-plan";
        let config = crate::config::Config { companion_token: token.into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        // The tick's own order: the auctions go up, the open lots come down, then the lists.
        let (base, seen) = serve_forever(vec![
            answer("200 OK", r#"{"accepted":1,"updated":0,"gone":0}"#),
            answer("404 Not Found", "{}"),
            answer("200 OK", r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"pro","freeLines":5,"game":"forever","runs":[]}"#),
        ]);
        sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        let asked: Vec<String> = seen.try_iter().collect();
        assert!(asked[1].starts_with("GET /v1/forever/ledger/open-lots/companion "), "{asked:?}");
        assert!(asked[2].starts_with("GET /v1/lists/companion?game=forever"), "{asked:?}");
        let plans = crate::account::plan_store();
        assert_eq!(crate::account::plan_for(plans, token), Some(crate::account::Plan::Pro));
        // The site cannot be reached next tick: Pro stays Pro, it never reads as Free.
        sync_forever_at_root(&crate::sync::build_client(), "http://127.0.0.1:9", &root, &config, &logger, &root.join("s.json"), &store, 2).await;
        assert_eq!(crate::account::plan_for(plans, token), Some(crate::account::Plan::Pro));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn forever_holdings_are_retried_after_a_404_and_stamped_after_a_200() {
        let root = machine("forever-holdings");
        let lua = include_str!("../tests/fixtures/GoldCap-holdings.lua")
            .replacen("[\"interface\"] = 120100,", "[\"interface\"] = 16001, [\"regionId\"] = 3,", 1)
            .replacen("12.1.0.69933", "1.60.1.70938", 1);
        let sv = put(&root, "_forever_", &lua);
        let key = sv.to_string_lossy().into_owned();
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let runs = r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"free","freeLines":5,"game":"forever","runs":[]}"#;

        // An older site: nothing marked, so the unchanged file is read again on the next tick.
        let (base, seen) = serve_forever(vec![answer("404 Not Found", "{}"), answer("200 OK", runs)]);
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        let first: Vec<String> = seen.try_iter().collect();
        assert!(first[0].starts_with("POST /v1/forever/ledger/holdings "), "{first:?}");
        assert!(state.holdings_sent.is_empty() && state.holdings_stamps.is_empty());

        let (base, seen) = serve_forever(vec![answer("200 OK", r#"{"accepted":10,"skipped":0,"sends":1}"#), answer("200 OK", runs)]);
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 2).await;
        let second: Vec<String> = seen.try_iter().collect();
        assert!(second[0].starts_with("POST /v1/forever/ledger/holdings "), "{second:?}");
        assert!(!second.iter().any(|r| r.starts_with("POST /v1/ledger/holdings")), "{second:?}");
        assert_eq!(state.holdings_sent[&key].readings.len(), 10);
        assert!(state.holdings_stamps.contains_key(&key));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn unpaired_nothing_is_uploaded_but_the_install_is_listed() {
        let root = machine("unpaired");
        put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config::default(); // no retail path, no token
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let state = sync_forever_at_root(&crate::sync::build_client(), "http://127.0.0.1:9", &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        assert!(state.sent.is_empty());
        assert_eq!(state.games[0].game, crate::games::GameKind::Forever);
        assert_eq!(state.games[0].state.last_scan_at, Some(1_790_464_249));
        let lua = std::fs::read_to_string(root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData/AppData.lua")).unwrap();
        assert_eq!(lua, "GoldCap_AppData = { writtenAt = 1 }\n", "no foreverUpload: the addon must not promise sharing");
        std::fs::remove_dir_all(&root).ok();
    }

    /// A goldcap.gg stand answering by path: the first route whose prefix the request line
    /// starts with, else a 404. Hands back the base URL and every request line it saw.
    fn serve_routes(routes: Vec<(&'static str, String)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut request = Vec::new();
                let mut buf = [0u8; 65536];
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 { break; }
                    request.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len = text[..end].lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                            .unwrap_or(0);
                        if request.len() >= end + 4 + len { break; }
                    }
                }
                let line = String::from_utf8_lossy(&request).lines().next().unwrap_or("").to_string();
                let reply = routes.iter().find(|(p, _)| line.starts_with(p)).map(|(_, a)| a.clone())
                    .unwrap_or_else(|| answer("404 Not Found", r#"{"error":"not_found"}"#));
                log.lock().unwrap().push(line);
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (base, seen)
    }

    const LOOKUP: &str = "GET /v1/addon/forever-market?";
    const CROWD: &str = "GET /v1/forever/addon-data?";
    const SCAN: &str = "POST /v1/forever/scans";
    const NOW_MARKET: i64 = 1_790_464_500;

    fn market_found(slug: &str) -> String {
        answer("200 OK", &format!(r#"{{"market":"{slug}","realm":"Classic Beta PvE 2"}}"#))
    }
    fn market_unknown() -> String {
        answer("404 Not Found", r#"{"error":"unknown_market"}"#)
    }
    fn crowd_body(slug: &str) -> String {
        format!("GCF1;{slug};3;Classic Beta PvE 2;Horde;{};I:1=2=2===3=1=0", NOW_MARKET - 60)
    }
    fn crowd_found(slug: &str) -> String {
        crowd_answer(&crowd_body(slug))
    }
    fn crowd_answer(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }
    fn horde_fold(at: i64, faction: &str) -> String {
        fold_file(CLIENT, &format!("{}, faction = \"{faction}\"", good_fold(at)))
    }

    /// One machine with one Forever install holding `lua`, ticked against stands of its own.
    struct Market {
        root: std::path::PathBuf,
        file: std::path::PathBuf,
        config: crate::config::Config,
        logger: crate::logging::Logger,
        store: std::sync::Mutex<std::collections::HashMap<String, KeptCrowd>>,
    }

    impl Market {
        fn new(label: &str, lua: &str, token: &str) -> Self {
            let root = machine(label);
            let file = put(&root, "_classic_beta_", lua);
            let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
            let config = crate::config::Config { companion_token: token.into(), ..crate::config::Config::default() };
            Market { root, file, config, logger, store: std::sync::Mutex::new(std::collections::HashMap::new()) }
        }
        fn install_key(&self) -> String {
            self.root.join("_classic_beta_").to_string_lossy().into_owned()
        }
        async fn tick(&self, routes: Vec<(&'static str, String)>) -> (ForeverState, Vec<String>) {
            self.tick_at(NOW_MARKET, routes).await
        }
        async fn tick_at(&self, now: i64, routes: Vec<(&'static str, String)>) -> (ForeverState, Vec<String>) {
            let (base, seen) = serve_routes(routes);
            let state = sync_forever_at_root(&crate::sync::build_client(), &base, &self.root, &self.config, &self.logger, &self.root.join("s.json"), &self.store, now).await;
            let seen = seen.lock().unwrap().clone();
            (state, seen)
        }
        /// The game rewrites the file: a new mtime even within the same second, as a /reload has.
        fn rewrite(&self, lua: &str) {
            let before = std::fs::metadata(&self.file).unwrap().modified().unwrap();
            std::fs::write(&self.file, lua).unwrap();
            let f = std::fs::File::options().write(true).open(&self.file).unwrap();
            f.set_modified(before + std::time::Duration::from_secs(10)).unwrap();
        }
        fn app_data(&self) -> String {
            std::fs::read_to_string(self.root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData/AppData.lua")).unwrap()
        }
        /// What the next app start sees: nothing remembered in the process.
        fn restart(&self) {
            unanswered().lock().unwrap().remove(&self.install_key());
            self.store.lock().unwrap().clear();
            keep_only(kept_gear_store(), &self.install_key(), &[]);
            keep_only(others_asked(), &self.install_key(), &[]);
        }
    }

    impl Drop for Market {
        fn drop(&mut self) {
            keep_only(kept_gear_store(), &self.install_key(), &[]);
            std::fs::remove_dir_all(&self.root).ok();
        }
    }

    /// The installed addon looks through several markets' prices (`## X-GoldCap-Markets: 1`).
    fn reads_other_markets(m: &Market) {
        let addon = m.root.join("_classic_beta_/Interface/AddOns/GoldCap");
        std::fs::create_dir_all(&addon).unwrap();
        std::fs::write(addon.join("GoldCap_Camelot.toc"), "## Interface: 16001\n## X-GoldCap-Markets: 1\n").unwrap();
    }
    fn accepted(slug: &str) -> String {
        answer("200 OK", &format!(r#"{{"status":"accepted","market":"{slug}","items":1,"dropped":0}}"#))
    }
    const CROWD_H: &str = "GET /v1/forever/addon-data?market=eu-h ";
    const CROWD_A: &str = "GET /v1/forever/addon-data?market=eu-a ";
    const AT: i64 = 1_790_464_249;
    fn prices_asked(seen: &[String]) -> Vec<&str> {
        seen.iter().filter_map(|l| l.strip_prefix("GET /v1/forever/addon-data?market=")).map(|l| l.split(' ').next().unwrap()).collect()
    }
    fn others(lua: &str) -> String {
        lua.split("foreverOthers = { ").nth(1).map(|t| t.split(" }").next().unwrap().to_string()).unwrap_or_default()
    }

    // majos3, 27.12.2026: a Horde and an Alliance character, and after every change of side no
    // prices in the game until a scan and two /reloads: the file held the last one scanned alone.
    #[tokio::test]
    async fn a_player_of_two_auction_houses_gets_the_prices_of_both() {
        let m = Market::new("markets-both", &horde_fold(AT, "Horde"), "tok");
        reads_other_markets(&m);
        let (_, seen) = m.tick(vec![(SCAN, accepted("eu-h")), (CROWD_H, crowd_found("eu-h"))]).await;
        assert_eq!(prices_asked(&seen), ["eu-h"]);
        assert!(!m.app_data().contains("foreverOthers"), "{}", m.app_data());

        // The Alliance character scanned and typed /reload: its prices come, the Horde's stay, and
        // those are not asked for again so soon.
        m.rewrite(&horde_fold(AT + 100, "Alliance"));
        let (state, seen) = m.tick(vec![(SCAN, accepted("eu-a")), (CROWD_A, crowd_found("eu-a")), (CROWD_H, crowd_found("eu-h"))]).await;
        assert_eq!(state.installs[&m.install_key()].market.as_deref(), Some("eu-a"));
        assert_eq!(prices_asked(&seen), ["eu-a"]);
        let lua = m.app_data();
        assert!(lua.contains(&format!("foreverString = '{}'", crowd_body("eu-a"))), "{lua}");
        assert_eq!(others(&lua), format!("'{}'", crowd_body("eu-h")));

        // A /reload between two scheduled syncs asks only for the last one scanned, a scheduled
        // sync for both.
        let routes = || vec![(CROWD_A, crowd_found("eu-a")), (CROWD_H, crowd_found("eu-h"))];
        let (_, seen) = m.tick_at(NOW_MARKET + 300, routes()).await;
        assert_eq!(prices_asked(&seen), ["eu-a"]);
        let (_, seen) = m.tick_at(NOW_MARKET + 1800, routes()).await;
        assert_eq!(prices_asked(&seen), ["eu-a", "eu-h"]);
        assert_eq!(others(&m.app_data()), format!("'{}'", crowd_body("eu-h")));
    }

    #[tokio::test]
    async fn the_other_prices_come_after_a_restart_and_a_failure_costs_only_them() {
        let m = Market::new("markets-restart", &horde_fold(AT, "Horde"), "tok");
        reads_other_markets(&m);
        m.tick(vec![(SCAN, accepted("eu-h")), (CROWD_H, crowd_found("eu-h"))]).await;
        m.rewrite(&horde_fold(AT + 100, "Alliance"));
        m.tick(vec![(SCAN, accepted("eu-a")), (CROWD_A, crowd_found("eu-a"))]).await;

        // The app starts while the site has no answer: what the file held is still in it.
        m.restart();
        let down = || answer("503 Service Unavailable", "{}");
        let (_, seen) = m.tick(vec![(CROWD_A, down()), (CROWD_H, down())]).await;
        assert_eq!(prices_asked(&seen), ["eu-a", "eu-h"]);
        let lua = m.app_data();
        assert!(lua.contains(&format!("foreverString = '{}'", crowd_body("eu-a"))), "{lua}");
        assert_eq!(others(&lua), format!("'{}'", crowd_body("eu-h")));

        // Nothing to read back either: only the last one's, and the other is asked for again, but
        // not on every /reload.
        m.restart();
        std::fs::remove_file(m.root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData/AppData.lua")).unwrap();
        m.tick(vec![(CROWD_A, crowd_found("eu-a")), (CROWD_H, down())]).await;
        assert!(!m.app_data().contains("foreverOthers"), "{}", m.app_data());
        let routes = || vec![(CROWD_A, crowd_found("eu-a")), (CROWD_H, crowd_found("eu-h"))];
        let (_, seen) = m.tick_at(NOW_MARKET + 60, routes()).await;
        assert_eq!(prices_asked(&seen), ["eu-a"]);
        m.tick_at(NOW_MARKET + 300, routes()).await;
        assert_eq!(others(&m.app_data()), format!("'{}'", crowd_body("eu-h")));
        // Kept: a site that cannot answer for it later changes nothing in the file.
        m.tick_at(NOW_MARKET + 2400, vec![(CROWD_A, crowd_found("eu-a")), (CROWD_H, down())]).await;
        assert_eq!(others(&m.app_data()), format!("'{}'", crowd_body("eu-h")));
    }

    // The app was closed while the player scanned the other side: the file's own first string is
    // the other market's now.
    #[tokio::test]
    async fn the_last_ones_prices_are_read_back_as_the_others() {
        let m = Market::new("markets-read-back", &horde_fold(AT, "Horde"), "tok");
        reads_other_markets(&m);
        let gear: &str = "GET /v1/companion/forever-gear?market=eu-h ";
        m.tick(vec![(SCAN, accepted("eu-h")), (CROWD_H, crowd_found("eu-h")), (gear, crowd_answer("G:95=100=3,11=5=4=5"))]).await;
        assert!(m.app_data().contains(";G:95=100=3,11=5=4=5'"));
        m.restart();
        m.rewrite(&horde_fold(AT + 100, "Alliance"));
        m.tick(vec![(SCAN, accepted("eu-a")), (CROWD_A, crowd_found("eu-a"))]).await;
        assert_eq!(others(&m.app_data()), format!("'{}'", crowd_body("eu-h")), "without the list of an account that may have changed");
    }

    // A scan where nobody else shares: the site has no prices for it, and the addon must not ask
    // for another scan to bring them.
    #[tokio::test]
    async fn the_file_says_when_the_last_scans_market_has_no_prices() {
        let m = Market::new("markets-none", &horde_fold(AT, "Horde"), "tok");
        reads_other_markets(&m);
        m.tick(vec![(SCAN, accepted("eu-h")), (CROWD_H, crowd_found("eu-h"))]).await;
        m.rewrite(&horde_fold(AT + 100, "Alliance"));
        m.tick(vec![(SCAN, accepted("eu-a")), (CROWD_A, answer("404 Not Found", "no_data"))]).await;
        let lua = m.app_data();
        assert!(!lua.contains("foreverString") && lua.contains("foreverNone = { realm = 'R', faction = 'Alliance' }"), "{lua}");
        // A scan still waiting to be sent says nothing of the kind.
        m.rewrite(&horde_fold(AT + 200, "Alliance"));
        m.tick(vec![(SCAN, answer("503 Service Unavailable", "{}")), (CROWD_A, answer("404 Not Found", "no_data"))]).await;
        assert!(!m.app_data().contains("foreverNone"), "{}", m.app_data());
    }

    #[tokio::test]
    async fn an_addon_that_does_not_look_through_them_gets_one_market_as_before() {
        let m = Market::new("markets-old-addon", &horde_fold(AT, "Horde"), "tok");
        m.tick(vec![(SCAN, accepted("eu-h")), (CROWD_H, crowd_found("eu-h"))]).await;
        m.rewrite(&horde_fold(AT + 100, "Alliance"));
        let routes = || vec![(SCAN, accepted("eu-a")), (CROWD_A, crowd_found("eu-a")), (CROWD_H, crowd_found("eu-h"))];
        m.tick(routes()).await;
        let (_, seen) = m.tick_at(NOW_MARKET + 1800, routes()).await;
        assert_eq!(prices_asked(&seen), ["eu-a"]);
        assert!(!m.app_data().contains("foreverOthers"));
    }

    #[tokio::test]
    async fn an_unpaired_player_gets_both_too() {
        let m = Market::new("markets-unpaired", &horde_fold(AT, "Horde"), "");
        reads_other_markets(&m);
        m.tick(vec![(LOOKUP, market_found("eu-h")), (CROWD_H, crowd_found("eu-h"))]).await;
        m.rewrite(&horde_fold(AT + 100, "Alliance"));
        m.tick(vec![(LOOKUP, market_found("eu-a")), (CROWD_A, crowd_found("eu-a"))]).await;
        assert_eq!(others(&m.app_data()), format!("'{}'", crowd_body("eu-h")));
    }

    // The market a Companion from before this remembered: kept as the other one, not lost to the
    // first scan of the other side after the update.
    #[tokio::test]
    async fn the_market_known_before_the_update_is_kept() {
        let m = Market::new("markets-update", &horde_fold(AT, "Horde"), "tok");
        reads_other_markets(&m);
        m.tick(vec![(SCAN, accepted("eu-h")), (CROWD_H, crowd_found("eu-h"))]).await;
        let path = m.root.join("s.json");
        let mut saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let install = m.install_key();
        assert!(saved["installs"][install.as_str()].as_object_mut().unwrap().remove("markets").is_some());
        std::fs::write(&path, saved.to_string()).unwrap();
        m.rewrite(&horde_fold(AT + 100, "Alliance"));
        m.tick(vec![(SCAN, accepted("eu-a")), (CROWD_A, crowd_found("eu-a")), (CROWD_H, crowd_found("eu-h"))]).await;
        assert_eq!(others(&m.app_data()), format!("'{}'", crowd_body("eu-h")));
    }

    #[tokio::test]
    async fn each_market_of_a_pro_account_carries_its_own_gear_list() {
        const GEAR_H: &str = "GET /v1/companion/forever-gear?market=eu-h ";
        const GEAR_A: &str = "GET /v1/companion/forever-gear?market=eu-a ";
        let (gear_h, gear_a) = ("G:95=100=3,11=5=4=5", "G:95=100=3,22=7=6=7");
        let m = Market::new("markets-gear", &horde_fold(AT, "Horde"), "tok");
        reads_other_markets(&m);
        m.tick(vec![(SCAN, accepted("eu-h")), (CROWD_H, crowd_found("eu-h")), (GEAR_H, crowd_answer(gear_h))]).await;
        m.rewrite(&horde_fold(AT + 100, "Alliance"));
        let (_, seen) = m.tick(vec![(SCAN, accepted("eu-a")), (CROWD_A, crowd_found("eu-a")), (GEAR_A, crowd_answer(gear_a))]).await;
        assert!(!seen.iter().any(|l| l.starts_with(GEAR_H)), "{seen:?}");
        let lua = m.app_data();
        assert!(lua.contains(&format!("foreverString = '{};{gear_a}'", crowd_body("eu-a"))), "{lua}");
        assert_eq!(others(&lua), format!("'{};{gear_h}'", crowd_body("eu-h")));
    }

    #[test]
    fn the_last_three_markets_of_two_weeks_are_kept_newest_first() {
        let day = 24 * 3600;
        let mut s = InstallState { market: Some("d".into()), ..InstallState::default() };
        for (slug, at) in [("a", 1), ("b", 2), ("c", 3), ("d", 4)] {
            s.scanned(slug, at * day);
        }
        assert_eq!(s.other_markets(5 * day), ["c", "b"], "three with the one last scanned");
        s.scanned("b", 5 * day);
        s.scanned("b", 2 * day);
        assert_eq!(s.other_markets(5 * day), ["b", "c"], "an older scan takes nothing back");
        assert_eq!(s.other_markets(3 * day + MARKET_KEEP_SECS), ["b", "c"]);
        assert_eq!(s.other_markets(3 * day + MARKET_KEEP_SECS + 1), ["b"]);
        s.market = None;
        assert_eq!(s.other_markets(5 * day), ["b", "d", "c"], "no last one known: three of them");
    }

    fn asked(seen: &[String]) -> Vec<&String> {
        seen.iter().filter(|l| l.starts_with(LOOKUP)).collect()
    }

    #[tokio::test]
    async fn an_unpaired_install_learns_its_market_from_its_fold_and_gets_everyones_prices() {
        let m = Market::new("market-unpaired", &horde_fold(1_790_464_249, "Horde"), "");
        let (state, seen) = m.tick(vec![(LOOKUP, market_found("us-x-horde")), (CROWD, crowd_found("us-x-horde"))]).await;
        assert_eq!(asked(&seen).len(), 1, "{seen:?}");
        assert!(seen[0].starts_with("GET /v1/addon/forever-market?region=3&faction=Horde&realm=R "), "{seen:?}");
        assert!(seen.iter().any(|l| l.starts_with("GET /v1/forever/addon-data?market=us-x-horde ")), "{seen:?}");
        assert!(!seen.iter().any(|l| l.starts_with(SCAN)), "unpaired: nothing is uploaded");
        let entry = &state.installs[&m.install_key()];
        assert_eq!(entry.market.as_deref(), Some("us-x-horde"));
        assert_eq!((entry.realm.as_deref(), entry.faction.as_deref()), (Some("Classic Beta PvE 2"), Some("Horde")));
        assert!(entry.crowd_written_at.is_some());
        let lua = m.app_data();
        assert!(lua.contains(&format!("foreverString = '{}'", crowd_body("us-x-horde"))), "{lua}");
        assert!(!lua.contains("foreverUpload"), "unpaired: the addon must not promise sharing: {lua}");
        assert!(!lua.contains("foreverBlackwaterUpload"), "unpaired: the addon must not promise sharing: {lua}");

        // The next tick, and the next app start: the same fold is not asked about again.
        let (_, seen) = m.tick(vec![(CROWD, crowd_found("us-x-horde"))]).await;
        assert!(asked(&seen).is_empty(), "{seen:?}");
        m.restart();
        let (state, seen) = m.tick(vec![(CROWD, crowd_found("us-x-horde"))]).await;
        assert!(asked(&seen).is_empty(), "{seen:?}");
        assert_eq!(state.installs[&m.install_key()].market.as_deref(), Some("us-x-horde"));
    }

    #[tokio::test]
    async fn a_market_the_site_cannot_name_yet_changes_nothing_and_is_asked_again_only_after_a_restart() {
        let m = Market::new("market-404", &horde_fold(1_790_464_249, "Horde"), "");
        let (state, seen) = m.tick(vec![(LOOKUP, market_unknown())]).await;
        assert_eq!(seen.len(), 1, "the lookup and nothing else: {seen:?}");
        assert_eq!(state.installs[&m.install_key()].market, None);
        assert_eq!(m.app_data(), format!("GoldCap_AppData = {{ writtenAt = {NOW_MARKET} }}\n"), "exactly as before the lookup existed");

        // Every later tick of this run: not asked.
        let (_, seen) = m.tick(vec![(LOOKUP, market_found("us-x-horde"))]).await;
        assert!(seen.is_empty(), "{seen:?}");

        // A 400 is remembered the same way.
        m.restart();
        let (_, seen) = m.tick(vec![(LOOKUP, answer("400 Bad Request", r#"{"error":"bad_request"}"#))]).await;
        assert_eq!(asked(&seen).len(), 1);
        let (_, seen) = m.tick(vec![(LOOKUP, market_found("us-x-horde"))]).await;
        assert!(seen.is_empty(), "{seen:?}");

        // The next app start asks again, and this time the site knows it.
        m.restart();
        let (state, seen) = m.tick(vec![(LOOKUP, market_found("us-x-horde")), (CROWD, crowd_found("us-x-horde"))]).await;
        assert_eq!(asked(&seen).len(), 1);
        assert_eq!(state.installs[&m.install_key()].market.as_deref(), Some("us-x-horde"));
    }

    #[tokio::test]
    async fn a_site_that_is_down_is_asked_again_next_tick() {
        let m = Market::new("market-5xx", &horde_fold(1_790_464_249, "Horde"), "");
        let (state, seen) = m.tick(vec![(LOOKUP, answer("503 Service Unavailable", "{}"))]).await;
        assert_eq!(asked(&seen).len(), 1);
        assert_eq!(state.installs[&m.install_key()].market, None);
        let (state, seen) = m.tick(vec![(LOOKUP, market_found("us-x-horde"))]).await;
        assert_eq!(asked(&seen).len(), 1);
        assert_eq!(state.installs[&m.install_key()].market.as_deref(), Some("us-x-horde"));
    }

    #[tokio::test]
    async fn another_faction_or_server_asks_again_and_never_keeps_the_old_markets_prices() {
        let m = Market::new("market-faction", &horde_fold(1_790_464_249, "Horde"), "");
        let (state, _) = m.tick(vec![(LOOKUP, market_found("us-x-horde"))]).await;
        assert_eq!(state.installs[&m.install_key()].market.as_deref(), Some("us-x-horde"));

        // The player scans on an Alliance character: a new fold, another market.
        m.rewrite(&horde_fold(1_790_464_300, "Alliance"));
        let (state, seen) = m.tick(vec![(LOOKUP, market_unknown())]).await;
        assert_eq!(asked(&seen).len(), 1, "{seen:?}");
        assert!(asked(&seen)[0].contains("faction=Alliance"), "{seen:?}");
        let entry = &state.installs[&m.install_key()];
        assert_eq!((&entry.market, &entry.realm, &entry.faction, &entry.market_lookup), (&None, &None, &None, &None));
        assert!(!seen.iter().any(|l| l.starts_with(CROWD)), "the Horde market's prices are not fetched: {seen:?}");

        // A realm-less fold goes by its server, and the realm is left out of the question.
        let by_server = fold_file(CLIENT, &good_fold(1_790_464_400).replace(r#"realm = "R""#, r#"server = "6949", faction = "Horde""#));
        m.rewrite(&by_server);
        let (_, seen) = m.tick(vec![(LOOKUP, market_found("us-x-horde"))]).await;
        assert!(seen[0].starts_with("GET /v1/addon/forever-market?region=3&server=6949&faction=Horde "), "{seen:?}");
    }

    #[tokio::test]
    async fn an_upload_answer_wins_over_a_looked_up_market() {
        let m = Market::new("market-upload", &horde_fold(1_790_464_249, "Horde"), "tok");
        // Paired, but the scan is waiting for its market: the lookup fills the gap.
        let pending = answer("200 OK", r#"{"status":"pending_market","items":1,"dropped":0}"#);
        let (state, seen) = m.tick(vec![(SCAN, pending), (LOOKUP, market_found("us-x-horde"))]).await;
        assert_eq!(asked(&seen).len(), 1, "{seen:?}");
        assert_eq!(state.installs[&m.install_key()].market.as_deref(), Some("us-x-horde"));

        // The next scan is accepted and the answer names the market: it replaces the looked-up one.
        m.rewrite(&horde_fold(1_790_464_300, "Horde"));
        let accepted = answer("200 OK", r#"{"status":"accepted","market":"us-y-horde","items":1,"dropped":0}"#);
        let (state, seen) = m.tick(vec![(SCAN, accepted), (LOOKUP, market_found("us-x-horde"))]).await;
        assert!(asked(&seen).is_empty(), "{seen:?}");
        let entry = &state.installs[&m.install_key()];
        assert_eq!((entry.market.as_deref(), &entry.market_lookup), (Some("us-y-horde"), &None));

        // From now on nothing is looked up, a restart included, even for another faction.
        m.restart();
        m.rewrite(&horde_fold(1_790_464_400, "Alliance"));
        let quarantined = answer("200 OK", r#"{"status":"quarantined","market":"q","items":1,"dropped":0,"reason":"unlinked"}"#);
        let (state, seen) = m.tick(vec![(SCAN, quarantined), (LOOKUP, market_found("us-x-alliance"))]).await;
        assert!(asked(&seen).is_empty(), "{seen:?}");
        assert_eq!(state.installs[&m.install_key()].market.as_deref(), Some("us-y-horde"));
    }

    const BLACKWATER: &str = "POST /v1/forever/blackwater-scans ";
    const HOME_AT: i64 = 1_790_464_249;

    fn save_with_both(blackwater_at: i64) -> String {
        both_file(&format!("{}, faction = \"Horde\"", good_fold(HOME_AT)), &blackwater_scan(blackwater_at))
    }
    fn blackwater_accepted() -> String {
        answer("200 OK", r#"{"status":"accepted"}"#)
    }
    fn blackwater_posts(seen: &[String]) -> usize {
        seen.iter().filter(|l| l.starts_with(BLACKWATER)).count()
    }
    impl Market {
        fn log(&self) -> String {
            std::fs::read_to_string(self.root.join("logs").join(crate::logging::LOG_FILE_NAME)).unwrap_or_default()
        }
    }

    #[tokio::test]
    async fn the_blackwater_upload_goes_to_its_own_route_as_the_home_one_does() {
        let (_, ParsedFold::Upload(up)) = parse_scans(&save_with_both(HOME_AT + 60)).unwrap() else { panic!() };
        let (base, seen) = serve_once(blackwater_accepted());
        let out = upload_blackwater(&crate::sync::build_client(), &base, "tok", &up).await;
        assert_eq!(out, BlackwaterOutcome::Done("accepted".into()));
        let request = seen.recv().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(request.starts_with(BLACKWATER), "{request}");
        assert!(lower.contains("x-goldcap-client: 16001/1.60.1.71037") && lower.contains("authorization: bearer tok"), "{request}");
        let body: serde_json::Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, serde_json::to_value(&up).unwrap());
    }

    #[tokio::test]
    async fn the_blackwater_answer_in_its_own_words() {
        let (_, ParsedFold::Upload(up)) = parse_scans(&save_with_both(HOME_AT + 60)).unwrap() else { panic!() };
        let done = |words: &str| BlackwaterOutcome::Done(words.into());
        let retry = |why: &str| BlackwaterOutcome::Retry(why.into());
        let cases = [
            ("200 OK", r#"{"status":"accepted","market":"m"}"#, done("accepted")),
            ("200 OK", r#"{"status":"duplicate"}"#, done("duplicate")),
            ("200 OK", r#"{"status":"quarantined","reason":"unlinked"}"#, done("quarantined unlinked")),
            ("422 Unprocessable Entity", r#"{"status":"rejected","reason":"stale"}"#, done("rejected stale")),
            ("422 Unprocessable Entity", "<html>", done("422")),
            ("400 Bad Request", r#"{"error":"bad_request"}"#, done("400 bad_request")),
            ("404 Not Found", r#"{"error":"not_found"}"#, done("404 not_found")),
            ("409 Conflict", r#"{"error":"wrong_game"}"#, done("409 wrong_game")),
            ("413 Payload Too Large", "<html>", done("413")),
            ("401 Unauthorized", r#"{"error":"unauthorized"}"#, retry("status 401")),
            ("200 OK", r#"{"ok":true}"#, retry("200 without a status")),
            ("429 Too Many Requests", r#"{"error":"rate_limited"}"#, retry("status 429")),
            ("500 Internal Server Error", "{}", retry("status 500")),
        ];
        for (status, body, want) in cases {
            let (base, _seen) = serve_once(answer(status, body));
            assert_eq!(upload_blackwater(&crate::sync::build_client(), &base, "tok", &up).await, want, "{status} {body}");
        }
        let unreached = upload_blackwater(&crate::sync::build_client(), "http://127.0.0.1:9", "tok", &up).await;
        assert!(matches!(unreached, BlackwaterOutcome::Retry(_)), "{unreached:?}");
    }

    #[tokio::test]
    async fn a_blackwater_scan_is_sent_once_and_a_new_one_again() {
        let m = Market::new("blackwater-once", &save_with_both(HOME_AT + 60), "tok");
        let routes = || vec![(SCAN, scan_accepted()), (BLACKWATER, blackwater_accepted())];
        let (state, seen) = m.tick(routes()).await;
        assert_eq!(seen.iter().take(2).map(|l| l.starts_with(BLACKWATER)).collect::<Vec<_>>(), vec![false, true], "after the home scan: {seen:?}");
        assert_eq!(blackwater_posts(&seen), 1, "{seen:?}");
        assert_eq!(state.blackwater_sent[&m.file.to_string_lossy().into_owned()], HOME_AT + 60);
        assert_eq!(m.log().matches("blackwater scan from _classic_beta_: accepted (2 items)").count(), 1, "{}", m.log());

        let (_, seen) = m.tick(routes()).await;
        assert_eq!(blackwater_posts(&seen), 0, "{seen:?}");
        // A /reload with the same scan is not a new one.
        m.rewrite(&(save_with_both(HOME_AT + 60) + "\n"));
        let (_, seen) = m.tick(routes()).await;
        assert_eq!(blackwater_posts(&seen), 0, "{seen:?}");

        m.rewrite(&save_with_both(HOME_AT + 120));
        let (state, seen) = m.tick(routes()).await;
        assert_eq!((blackwater_posts(&seen), seen.iter().filter(|l| l.starts_with(SCAN)).count()), (1, 0), "{seen:?}");
        assert_eq!(state.blackwater_sent[&m.file.to_string_lossy().into_owned()], HOME_AT + 120);
    }

    #[tokio::test]
    async fn a_final_answer_ends_a_blackwater_scan_and_an_outage_does_not() {
        for (status, body, ends) in [
            ("404 Not Found", r#"{"error":"not_found"}"#, true),
            ("422 Unprocessable Entity", r#"{"status":"rejected","reason":"stale"}"#, true),
            ("400 Bad Request", r#"{"error":"bad_request"}"#, true),
            ("500 Internal Server Error", "{}", false),
        ] {
            let m = Market::new(&format!("blackwater-{}", &status[..3]), &save_with_both(HOME_AT + 60), "tok");
            let (state, _) = m.tick(vec![(SCAN, scan_accepted()), (BLACKWATER, answer(status, body))]).await;
            assert_eq!(state.blackwater_sent.len(), usize::from(ends), "{status}");
            assert!(!state.installs[&m.install_key()].scan_waits, "the card is about the home scan: {status}");
            let (_, seen) = m.tick(vec![(BLACKWATER, blackwater_accepted())]).await;
            assert_eq!(blackwater_posts(&seen), usize::from(!ends), "{status} {seen:?}");
        }
    }

    #[tokio::test]
    async fn a_401_to_a_blackwater_scan_never_unpairs_the_install_and_the_scan_goes_again() {
        let m = Market::new("blackwater-older-site", &save_with_both(HOME_AT + 60), "tok");
        let unknown_path = answer("401 Unauthorized", r#"{"error":"unauthorized"}"#);
        let (state, _) = m.tick(vec![(SCAN, scan_accepted()), (BLACKWATER, unknown_path)]).await;
        assert!(!state.installs[&m.install_key()].unauthorized, "a site from before the route answers so");
        assert!(state.blackwater_sent.is_empty());
        assert!(m.app_data().contains("foreverUpload = true, foreverBlackwaterUpload = true"), "{}", m.app_data());
        let (state, seen) = m.tick(vec![(BLACKWATER, blackwater_accepted())]).await;
        assert_eq!((blackwater_posts(&seen), state.blackwater_sent.len()), (1, 1), "{seen:?}");
    }

    #[tokio::test]
    async fn a_refused_token_holds_the_blackwater_scan_until_the_install_is_paired_again() {
        let mut m = Market::new("blackwater-refused", &save_with_both(HOME_AT + 60), "old");
        let (state, seen) = m.tick(vec![(SCAN, answer("401 Unauthorized", "{}")), (BLACKWATER, blackwater_accepted())]).await;
        assert!(state.installs[&m.install_key()].unauthorized);
        assert_eq!((blackwater_posts(&seen), state.blackwater_sent.len()), (0, 0), "{seen:?}");
        assert!(!m.app_data().contains("foreverUpload"), "{}", m.app_data());
        assert!(!m.app_data().contains("foreverBlackwaterUpload"), "{}", m.app_data());

        m.config.companion_token = "new".into();
        let (state, seen) = m.tick(vec![(SCAN, scan_accepted()), (BLACKWATER, blackwater_accepted())]).await;
        assert_eq!((blackwater_posts(&seen), state.blackwater_sent.len()), (1, 1), "{seen:?}");
    }

    #[tokio::test]
    async fn the_install_is_the_same_with_and_without_a_blackwater_scan() {
        let accepted = || answer("200 OK", r#"{"status":"accepted","market":"us-x-horde","items":1,"dropped":0,"impact":{"updated":1,"onlyYours":1,"firstOnMarket":false}}"#);
        // Blackwater's scan is the newer one, from another realm and faction, and its answer names a
        // market it never should.
        let blackwater = blackwater_scan(HOME_AT + 60).replace(r#"realm = "R""#, r#"realm = "Other", faction = "Neutral""#);
        let home = format!("{}, faction = \"Horde\"", good_fold(HOME_AT));
        let wrong = answer("200 OK", r#"{"status":"accepted","market":"blackwater","realm":"Other","impact":{"updated":9,"onlyYours":9,"firstOnMarket":true}}"#);
        let damaged = blackwater.replace("v = 2, ", "");
        let mut entries = Vec::new();
        for (label, lua) in [
            ("same-without", fold_file(CLIENT, &home)),
            ("same-with", both_file(&home, &blackwater)),
            ("same-damaged", both_file(&home, &damaged)),
        ] {
            let m = Market::new(label, &lua, "tok");
            let (state, seen) = m.tick(vec![(SCAN, accepted()), (BLACKWATER, wrong.clone()), (CROWD, crowd_found("us-x-horde"))]).await;
            assert_eq!(blackwater_posts(&seen), usize::from(label == "same-with"), "{label} {seen:?}");
            assert_eq!(state.impacts.len(), 1, "{label}");
            entries.push(state.installs[&m.install_key()].clone());
        }
        assert_eq!((entries[0].market.as_deref(), entries[0].realm.as_deref(), entries[0].faction.as_deref()), (Some("us-x-horde"), Some("R"), Some("Horde")));
        assert_eq!((entries[0].note.as_deref(), entries[0].sent_items, entries[0].last_sent_at), (None, Some(1), Some(NOW_MARKET)));
        assert!(entries[0].impact.is_some());
        assert_eq!(entries[1], entries[0]);
        assert_eq!(entries[2], entries[0]);
    }

    #[tokio::test]
    async fn a_blackwater_scan_alone_is_sent_and_teaches_no_market() {
        let alone = fold_file(CLIENT, &blackwater_scan(HOME_AT)).replace("{ fold = {", "{ blackwater = {");
        let m = Market::new("blackwater-alone", &alone, "tok");
        let (state, seen) = m.tick(vec![(BLACKWATER, blackwater_accepted()), (LOOKUP, market_found("us-x-horde"))]).await;
        assert_eq!(blackwater_posts(&seen), 1, "{seen:?}");
        assert!(asked(&seen).is_empty(), "{seen:?}");
        let entry = &state.installs[&m.install_key()];
        assert_eq!((&entry.market, entry.last_scan_at, entry.last_sent_at, state.sent.len()), (&None, None, None, 0));

        let unpaired = Market::new("blackwater-unpaired", &alone, "");
        let (state, seen) = unpaired.tick(vec![]).await;
        assert!(seen.is_empty() && state.blackwater_sent.is_empty(), "{seen:?}");
    }

    #[tokio::test]
    async fn a_blackwater_scan_too_large_to_send_is_remembered_and_the_card_says_nothing() {
        let entries: String = (1..=9000).map(|i| format!("[{i}] = \"{}\",", "1".repeat(MAX_ITEM_CHARS))).collect();
        let m = Market::new("blackwater-large", &both_file(&good_fold(HOME_AT), &good_fold(HOME_AT + 60).replace(ITEM, &format!("items = {{ {entries} }}"))), "tok");
        let (state, seen) = m.tick(vec![(SCAN, scan_accepted()), (BLACKWATER, blackwater_accepted())]).await;
        assert_eq!((blackwater_posts(&seen), state.blackwater_sent.len()), (0, 1), "{seen:?}");
        assert_eq!(state.installs[&m.install_key()].note, None);
        assert!(m.log().contains("blackwater scan from _classic_beta_: ") && m.log().contains("over the 2 MiB cap, not sent"), "{}", m.log());
    }

    const GEAR: &str = "GET /v1/companion/forever-gear?";

    fn scan_accepted() -> String {
        answer("200 OK", r#"{"status":"accepted","market":"us-x-horde","items":1,"dropped":0}"#)
    }

    const FOREVER_LOTS: &str = "GET /v1/forever/ledger/open-lots/companion ";
    const RETAIL_LOTS: &str = "GET /v1/ledger/open-lots/companion ";

    fn open_lots_answer(game: &str, lots: &[&str]) -> String {
        answer("200 OK", &crate::open_lots::tests::body(game, lots))
    }

    #[tokio::test]
    async fn a_forever_install_gets_the_forever_routes_open_lots_after_its_uploads_and_never_retails() {
        use crate::open_lots::tests::ONE_LOT_JSON;
        let m = Market::new("open-lots", &horde_fold(1_790_464_249, "Horde"), "tok");
        let (_, seen) = m
            .tick(vec![
                (SCAN, scan_accepted()),
                (FOREVER_LOTS, open_lots_answer("forever", &[ONE_LOT_JSON])),
                (RETAIL_LOTS, open_lots_answer("retail", &[ONE_LOT_JSON])),
            ])
            .await;
        let at = |route: &str| seen.iter().position(|l| l.starts_with(route));
        assert!(at(SCAN).unwrap() < at(FOREVER_LOTS).unwrap(), "{seen:?}");
        assert_eq!(at(RETAIL_LOTS), None, "{seen:?}");
        let lua = m.app_data();
        assert!(lua.contains(", openLots = { { k = { 'mail\u{1}eu\u{1}Zul\\'jin-Tarren Mill\u{1}42', 'buyrun\u{1}x' }, c = 'Zul\\'jin-Tarren Mill', r = 'eu', i = 210796, "), "{lua}");
        assert!(!m.root.join("_retail_").exists(), "a retail install gets nothing from the Forever leg");

        // The Forever route answering for retail is refused: the last good lots are written again.
        let retail_lot = ONE_LOT_JSON.replace("210796", "777");
        let (_, seen) = m.tick(vec![(FOREVER_LOTS, open_lots_answer("retail", &[&retail_lot]))]).await;
        assert!(seen.iter().any(|l| l.starts_with(FOREVER_LOTS)), "{seen:?}");
        let lua = m.app_data();
        assert!(lua.contains("i = 210796,") && !lua.contains("i = 777,"), "{lua}");

        // A 401 forgets the lots and nothing else: only an upload's refusal unpairs, so a site
        // rolled back to a build without this route never stops the uploads.
        let (state, _) = m.tick(vec![(FOREVER_LOTS, answer("401 Unauthorized", r#"{"error":"unauthorized"}"#))]).await;
        assert!(!state.installs[&m.install_key()].unauthorized, "the open lots alone never unpair");
        let lua = m.app_data();
        assert!(!lua.contains("openLots") && lua.contains("foreverUpload"), "{lua}");
    }

    #[tokio::test]
    async fn an_unpaired_forever_install_asks_for_no_open_lots_and_writes_none() {
        let m = Market::new("open-lots-unpaired", &horde_fold(1_790_464_249, "Horde"), "");
        let lots = open_lots_answer("forever", &[crate::open_lots::tests::ONE_LOT_JSON]);
        let (_, seen) = m.tick(vec![(FOREVER_LOTS, lots)]).await;
        assert!(!seen.iter().any(|l| l.starts_with(FOREVER_LOTS)), "{seen:?}");
        assert!(!m.app_data().contains("openLots"));
    }
    fn gear_found(body: &str) -> String {
        gear_answer(body, "W/\"gcg-us-x-horde-1\"")
    }
    /// A paired install whose first tick sends its scan, gets everyone's prices and `body` as the
    /// gear list.
    async fn pro_market(label: &str, body: &str) -> Market {
        let m = Market::new(label, &horde_fold(1_790_464_249, "Horde"), "tok");
        m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_found("us-x-horde")), (GEAR, gear_found(body))]).await;
        m
    }
    /// `AppData.lua` of a paired install with `forever` as its `foreverString`, or none.
    fn paired_app_data(forever: Option<&str>, now: i64) -> String {
        match forever {
            Some(s) => format!("GoldCap_AppData = {{ foreverString = '{s}', foreverUpload = true, foreverBlackwaterUpload = true, writtenAt = {now} }}\n"),
            None => format!("GoldCap_AppData = {{ foreverUpload = true, foreverBlackwaterUpload = true, writtenAt = {now} }}\n"),
        }
    }
    fn gear_asked(seen: &[String]) -> Vec<&String> {
        seen.iter().filter(|l| l.starts_with(GEAR)).collect()
    }

    #[tokio::test]
    async fn a_pro_account_gets_the_gear_list_last_in_everyones_prices() {
        let m = Market::new("gear-pro", &horde_fold(1_790_464_249, "Horde"), "tok");
        let (_, seen) = m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_found("us-x-horde")), (GEAR, gear_found(GEAR_BODY))]).await;
        let asked = gear_asked(&seen);
        assert_eq!(asked.len(), 1, "{seen:?}");
        assert!(asked[0].starts_with("GET /v1/companion/forever-gear?market=us-x-horde "), "{seen:?}");
        let crowd_at = seen.iter().position(|l| l.starts_with(CROWD)).unwrap();
        assert!(seen.iter().position(|l| l.starts_with(GEAR)).unwrap() > crowd_at, "{seen:?}");
        let crowd = crowd_body("us-x-horde");
        assert_eq!(m.app_data(), paired_app_data(Some(&format!("{crowd};{GEAR_BODY}")), NOW_MARKET));

        // A 304 keeps it.
        let (_, seen) = m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, NOT_MODIFIED.into())]).await;
        assert_eq!(gear_asked(&seen).len(), 1, "{seen:?}");
        assert_eq!(m.app_data(), paired_app_data(Some(&format!("{crowd};{GEAR_BODY}")), NOW_MARKET));

        // A market that passes with nothing to buy today: the bare rule goes on the end the same way.
        m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, gear_found("G:70=95=5"))]).await;
        assert_eq!(m.app_data(), paired_app_data(Some(&format!("{crowd};G:70=95=5")), NOW_MARKET));

        // A line break a proxy put at the end is dropped, not the list.
        m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, gear_found(&format!("{GEAR_BODY}\r\n \n")))]).await;
        assert_eq!(m.app_data(), paired_app_data(Some(&format!("{crowd};{GEAR_BODY}")), NOW_MARKET));
    }

    #[tokio::test]
    async fn without_pro_a_list_or_a_good_token_only_everyones_prices_are_written() {
        let refusals = [
            ("gear-403", answer("403 Forbidden", r#"{"error":"not_pro"}"#)),
            ("gear-404", answer("404 Not Found", r#"{"error":"no_data"}"#)),
            ("gear-401", answer("401 Unauthorized", r#"{"error":"unauthorized"}"#)),
        ];
        let crowd = crowd_body("us-x-horde");
        for (label, refusal) in refusals {
            let m = pro_market(label, GEAR_BODY).await;
            assert_eq!(m.app_data(), paired_app_data(Some(&format!("{crowd};{GEAR_BODY}")), NOW_MARKET), "{label}");
            let (state, seen) = m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, refusal)]).await;
            assert_eq!(gear_asked(&seen).len(), 1, "{label}: {seen:?}");
            assert_eq!(m.app_data(), paired_app_data(Some(&crowd), NOW_MARKET), "{label}");
            assert!(!state.installs[&m.install_key()].unauthorized, "{label}: the gear list alone never unpairs");
            // Forgotten, not just left out: an outage next does not bring it back.
            m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, answer("503 Service Unavailable", "{}"))]).await;
            assert_eq!(m.app_data(), paired_app_data(Some(&crowd), NOW_MARKET), "{label}");
        }
    }

    #[tokio::test]
    async fn through_an_outage_the_gear_list_is_kept_for_a_day_since_the_site_last_sent_it() {
        let m = pro_market("gear-outage", GEAR_BODY).await;
        let crowd = crowd_body("us-x-horde");
        // The site drops the connection on the gear list (an empty reply), then answers 5xx: kept.
        let within = NOW_MARKET + GEAR_KEEP_SECS - 60;
        let (_, seen) = m.tick_at(within, vec![(CROWD, crowd_found("us-x-horde")), (GEAR, String::new())]).await;
        assert_eq!(gear_asked(&seen).len(), 1, "{seen:?}");
        assert_eq!(m.app_data(), paired_app_data(Some(&format!("{crowd};{GEAR_BODY}")), within));
        let unwell = NOW_MARKET + GEAR_KEEP_SECS - 30;
        m.tick_at(unwell, vec![(CROWD, crowd_found("us-x-horde")), (GEAR, answer("500 Internal Server Error", "{}"))]).await;
        assert_eq!(m.app_data(), paired_app_data(Some(&format!("{crowd};{GEAR_BODY}")), unwell));
        // A rate limit the same: the list stays.
        let edge = NOW_MARKET + GEAR_KEEP_SECS;
        m.tick_at(edge, vec![(CROWD, crowd_found("us-x-horde")), (GEAR, answer("429 Too Many Requests", r#"{"error":"rate_limited"}"#))]).await;
        assert_eq!(m.app_data(), paired_app_data(Some(&format!("{crowd};{GEAR_BODY}")), edge));

        // Past the day: everyone's prices alone.
        let past = NOW_MARKET + GEAR_KEEP_SECS + 60;
        m.tick_at(past, vec![(CROWD, crowd_found("us-x-horde")), (GEAR, String::new())]).await;
        assert_eq!(m.app_data(), paired_app_data(Some(&crowd), past));
    }

    #[tokio::test]
    async fn a_gear_body_that_fails_the_check_drops_the_list() {
        let m = pro_market("gear-bad-body", GEAR_BODY).await;
        let crowd = crowd_body("us-x-horde");
        m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, gear_found("G:70=95=3,2589=7000=4900='6650"))]).await;
        assert_eq!(m.app_data(), paired_app_data(Some(&crowd), NOW_MARKET));
        m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, String::new())]).await;
        assert_eq!(m.app_data(), paired_app_data(Some(&crowd), NOW_MARKET), "the old list is not kept either");

        // The first body is already bad (a line break inside it, not at the end): nothing is
        // written from it.
        let fresh = Market::new("gear-bad-first", &horde_fold(1_790_464_249, "Horde"), "tok");
        let inner = GEAR_BODY.replacen(',', "\n,", 1);
        fresh.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_found("us-x-horde")), (GEAR, gear_found(&inner))]).await;
        assert_eq!(fresh.app_data(), paired_app_data(Some(&crowd), NOW_MARKET));
    }

    /// Everyone's prices for `slug`, padded with a section the addon skips to exactly `len` bytes.
    fn crowd_of_length(slug: &str, len: usize) -> String {
        let head = format!("{};X:", crowd_body(slug));
        format!("{head}{}", "x".repeat(len - head.len()))
    }

    #[tokio::test]
    async fn the_tick_asks_in_the_form_the_installed_addon_reads() {
        let m = Market::new("crowd-form", &horde_fold(1_790_464_249, "Horde"), "tok");
        let addon = m.root.join("_classic_beta_").join("Interface").join("AddOns").join("GoldCap");
        std::fs::create_dir_all(&addon).unwrap();
        let toc = |line: &str| std::fs::write(addon.join("GoldCap_Camelot.toc"), format!("## Interface: 16001\n{line}## Title: GoldCap\n")).unwrap();
        let routes = || vec![(SCAN, scan_accepted()), (CROWD, crowd_found("us-x-horde"))];
        for (line, asked) in [("", "?market=us-x-horde "), ("## X-GoldCap-Data: 2\n", "?market=us-x-horde&format=2 ")] {
            toc(line);
            let (_, seen) = m.tick(routes()).await;
            assert!(seen.iter().any(|l| l.starts_with(&format!("GET /v1/forever/addon-data{asked}"))), "{line:?}: {seen:?}");
        }
    }

    #[tokio::test]
    async fn the_gear_list_goes_only_while_the_whole_string_stays_within_the_addons_limit() {
        // Exactly at the limit: written with the list.
        let at = crowd_of_length("us-x-horde", FOREVER_STRING_MAX_BYTES - 1 - GEAR_BODY.len());
        let m = Market::new("gear-cap-at", &horde_fold(1_790_464_249, "Horde"), "tok");
        m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_answer(&at)), (GEAR, gear_found(GEAR_BODY))]).await;
        let written = format!("{at};{GEAR_BODY}");
        assert_eq!(written.len(), FOREVER_STRING_MAX_BYTES);
        assert!(m.app_data() == paired_app_data(Some(&written), NOW_MARKET), "the list is missing at the limit");

        // One byte over: the addon would refuse every price, so everyone's prices go alone.
        let over = crowd_of_length("us-x-horde", FOREVER_STRING_MAX_BYTES - GEAR_BODY.len());
        let m = Market::new("gear-cap-over", &horde_fold(1_790_464_249, "Horde"), "tok");
        m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_answer(&over)), (GEAR, gear_found(GEAR_BODY))]).await;
        assert!(m.app_data() == paired_app_data(Some(&over), NOW_MARKET), "the crowd body is not written alone one byte over");
        let log = std::fs::read_to_string(m.root.join("logs").join(crate::logging::LOG_FILE_NAME)).unwrap();
        let said = format!(
            "forever gear us-x-horde: not written, {} + 1 + {} bytes is over the addon's {FOREVER_STRING_MAX_BYTES}",
            over.len(),
            GEAR_BODY.len()
        );
        assert!(log.contains(&said), "{log}");
        assert!(!log.contains(GEAR_BODY), "lengths only, never the list");
    }

    #[tokio::test]
    async fn not_signed_in_no_gear_list_is_asked_for() {
        let m = Market::new("gear-unpaired", &horde_fold(1_790_464_249, "Horde"), "");
        let routes = vec![(LOOKUP, market_found("us-x-horde")), (CROWD, crowd_found("us-x-horde")), (GEAR, gear_found(GEAR_BODY))];
        let (_, seen) = m.tick(routes).await;
        assert!(seen.iter().any(|l| l.starts_with(CROWD)), "{seen:?}");
        assert!(!seen.iter().any(|l| l.contains("/v1/companion/")), "{seen:?}");
        assert_eq!(m.app_data(), format!("GoldCap_AppData = {{ foreverString = '{}', writtenAt = {NOW_MARKET} }}\n", crowd_body("us-x-horde")));
    }

    #[tokio::test]
    async fn the_gear_list_never_goes_out_without_everyones_prices() {
        // No crowd body to write: the gear list is not even asked for.
        let m = Market::new("gear-no-crowd", &horde_fold(1_790_464_249, "Horde"), "tok");
        let routes = vec![(SCAN, scan_accepted()), (CROWD, answer("503 Service Unavailable", "{}")), (GEAR, gear_found(GEAR_BODY))];
        let (_, seen) = m.tick(routes).await;
        assert!(seen.iter().any(|l| l.starts_with(CROWD)), "{seen:?}");
        assert!(gear_asked(&seen).is_empty(), "{seen:?}");
        assert_eq!(m.app_data(), paired_app_data(None, NOW_MARKET));

        // With a list kept, everyone's prices grow too old to write: neither goes, and the list is
        // forgotten, so it cannot come back alone through an outage after.
        m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, gear_found(GEAR_BODY))]).await;
        assert!(m.app_data().contains(GEAR_BODY));
        let late = NOW_MARKET + CROWD_MAX_AGE_SECS;
        let (_, seen) = m.tick_at(late, vec![(CROWD, answer("503 Service Unavailable", "{}")), (GEAR, gear_found(GEAR_BODY))]).await;
        assert!(gear_asked(&seen).is_empty(), "{seen:?}");
        assert_eq!(m.app_data(), paired_app_data(None, late));
        assert!(!kept_gear_store().lock().unwrap().contains_key(&kept_key(&m.install_key(), "us-x-horde")));
    }

    fn gear_of(state: &ForeverState, m: &Market) -> Option<GearStatus> {
        state.installs[&m.install_key()].gear.clone()
    }

    #[tokio::test]
    async fn the_card_learns_how_many_pieces_went_into_the_addon_and_when() {
        let m = Market::new("gear-status-pro", &horde_fold(1_790_464_249, "Horde"), "tok");
        let (state, _) = m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_found("us-x-horde")), (GEAR, gear_found(GEAR_BODY))]).await;
        let pro = GearStatus { state: GearState::Pro, items: Some(2), written_at: Some(NOW_MARKET), fetched_at: Some(NOW_MARKET) };
        assert_eq!(gear_of(&state, &m), Some(pro));
        // The Status screen reads it from the same file, as camelCase.
        let json = serde_json::to_string(&state.games[0]).unwrap();
        assert!(json.contains(r#""gear":{"state":"pro","items":2,"writtenAt":1790464500,"fetchedAt":1790464500}"#), "{json}");

        // A list with nothing on it today still went in: zero pieces, not an error.
        let (state, _) = m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, gear_found("G:70=95=5"))]).await;
        assert_eq!(gear_of(&state, &m).map(|g| (g.state, g.items)), Some((GearState::Pro, Some(0))));
    }

    #[tokio::test]
    async fn the_card_learns_why_no_list_came() {
        for (label, refusal, want) in [
            ("gear-status-403", answer("403 Forbidden", r#"{"error":"not_pro"}"#), GearState::NotPro),
            ("gear-status-404", answer("404 Not Found", r#"{"error":"no_data"}"#), GearState::NoList),
            ("gear-status-401", answer("401 Unauthorized", r#"{"error":"unauthorized"}"#), GearState::Unpaired),
            ("gear-status-400", answer("400 Bad Request", "{}"), GearState::Failed),
        ] {
            let m = pro_market(label, GEAR_BODY).await;
            let (state, _) = m.tick(vec![(CROWD, crowd_found("us-x-horde")), (GEAR, refusal)]).await;
            assert_eq!(gear_of(&state, &m), Some(GearStatus { state: want, items: None, written_at: None, fetched_at: None }), "{label}");
        }
    }

    #[tokio::test]
    async fn through_an_outage_the_card_says_the_list_is_kept_and_from_when() {
        let m = pro_market("gear-status-kept", GEAR_BODY).await;
        let within = NOW_MARKET + 7200;
        let (state, _) = m.tick_at(within, vec![(CROWD, crowd_found("us-x-horde")), (GEAR, answer("503 Service Unavailable", "{}"))]).await;
        let kept = GearStatus { state: GearState::Kept, items: Some(2), written_at: Some(within), fetched_at: Some(NOW_MARKET) };
        assert_eq!(gear_of(&state, &m), Some(kept));

        // After a restart nothing is kept in memory: the card must not go on claiming the list.
        m.restart();
        let (state, _) = m.tick_at(within + 60, vec![(CROWD, crowd_found("us-x-horde")), (GEAR, answer("503 Service Unavailable", "{}"))]).await;
        assert_eq!(gear_of(&state, &m).map(|g| (g.state, g.items)), Some((GearState::Failed, None)));
    }

    #[tokio::test]
    async fn a_list_left_out_for_the_addons_limit_is_not_counted_as_written() {
        let over = crowd_of_length("us-x-horde", FOREVER_STRING_MAX_BYTES - GEAR_BODY.len());
        let m = Market::new("gear-status-over", &horde_fold(1_790_464_249, "Horde"), "tok");
        let (state, _) = m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_answer(&over)), (GEAR, gear_found(GEAR_BODY))]).await;
        assert_eq!(gear_of(&state, &m).map(|g| (g.state, g.items, g.written_at)), Some((GearState::Failed, None, None)));
    }

    #[tokio::test]
    async fn no_list_asked_for_leaves_no_gear_line() {
        let unpaired = Market::new("gear-status-unpaired", &horde_fold(1_790_464_249, "Horde"), "");
        let (state, _) = unpaired.tick(vec![(LOOKUP, market_found("us-x-horde")), (CROWD, crowd_found("us-x-horde"))]).await;
        assert_eq!(gear_of(&state, &unpaired), None);

        // Paired with a list, then everyone's prices fail for good: the line goes with them.
        let m = pro_market("gear-status-no-crowd", GEAR_BODY).await;
        let late = NOW_MARKET + CROWD_MAX_AGE_SECS;
        let (state, _) = m.tick_at(late, vec![(CROWD, answer("503 Service Unavailable", "{}"))]).await;
        assert_eq!(gear_of(&state, &m), None);
    }

    #[tokio::test]
    async fn pairing_again_lifts_a_refusal_without_waiting_for_a_new_scan() {
        let mut m = Market::new("refused-token", &horde_fold(1_790_464_249, "Horde"), "old");
        // The scan goes up; then the ledger leg is refused: the install is marked for that token.
        m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_found("us-x-horde"))]).await;
        let mut state = ForeverState::load_from(&m.root.join("s.json"));
        let entry = state.installs.get_mut(&m.install_key()).unwrap();
        refuse(entry, &token_print("old"));
        state.save_to(&m.root.join("s.json")).unwrap();
        let (state, _) = m.tick(vec![(CROWD, crowd_found("us-x-horde"))]).await;
        assert!(state.installs[&m.install_key()].unauthorized, "the same token stays refused");

        // A new pairing: the fold is already sent, so no upload would lift it; the token does.
        m.config.companion_token = "new".into();
        let (state, _) = m.tick(vec![(CROWD, crowd_found("us-x-horde"))]).await;
        let entry = &state.installs[&m.install_key()];
        assert!(!entry.unauthorized);
        assert_eq!(entry.refused_token, None);
        assert!(m.app_data().contains("foreverUpload = true, foreverBlackwaterUpload = true"), "{}", m.app_data());
        assert!(!serde_json::to_string(&state).unwrap().contains("\"new\""), "the token itself is never written");
    }

    #[tokio::test]
    async fn a_scan_the_site_could_not_take_now_waits_and_says_so_until_it_goes() {
        let m = Market::new("scan-waits", &horde_fold(1_790_464_249, "Horde"), "tok");
        let (state, _) = m.tick(vec![(SCAN, answer("503 Service Unavailable", "{}")), (LOOKUP, market_found("us-x-horde")), (CROWD, crowd_found("us-x-horde"))]).await;
        assert!(state.installs[&m.install_key()].scan_waits);
        let (state, _) = m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_found("us-x-horde"))]).await;
        assert!(!state.installs[&m.install_key()].scan_waits);
    }

    #[tokio::test]
    async fn the_reload_line_shows_only_while_what_the_addon_carries_is_newer_than_the_games_last_save() {
        let m = Market::new("reload-line", &horde_fold(1_790_464_249, "Horde"), "tok");
        let saved = |at: i64| {
            let f = std::fs::File::options().write(true).open(&m.file).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at as u64)).unwrap();
        };
        saved(NOW_MARKET - 600);
        let (state, _) = m.tick(vec![(SCAN, scan_accepted()), (CROWD, crowd_found("us-x-horde"))]).await;
        assert!(state.installs[&m.install_key()].reload_for_prices, "new prices since the game last saved");

        // The game saves (a /reload); the same prices again change nothing.
        saved(NOW_MARKET + 50);
        let (state, _) = m.tick_at(NOW_MARKET + 100, vec![(CROWD, crowd_found("us-x-horde"))]).await;
        let entry = &state.installs[&m.install_key()];
        assert!(!entry.reload_for_prices);
        assert_eq!(entry.content_changed_at, Some(NOW_MARKET), "rewriting the same prices is not a change");

        // Newer prices from the site after that save: the line is back.
        let newer = format!("GCF1;us-x-horde;3;Classic Beta PvE 2;Horde;{};I:1=2=2===3=1=0", NOW_MARKET + 150);
        let (state, _) = m.tick_at(NOW_MARKET + 200, vec![(CROWD, crowd_answer(&newer))]).await;
        assert!(state.installs[&m.install_key()].reload_for_prices);
    }

    /// Run by hand against plan 2a's local stand (Task 12: API on :8093, token
    /// `stand-forever-token`), never in CI:
    ///   GOLDCAP_E2E_API=http://localhost:8093 cargo test --locked -- --ignored forever_e2e
    /// Reads the owner's real beta SavedVariables, read-only, re-stamps the fold's `at` to now
    /// (the site refuses a fold older than a day) and sends it.
    #[tokio::test]
    #[ignore]
    async fn forever_e2e_against_the_local_stand() {
        let base = std::env::var("GOLDCAP_E2E_API").expect("GOLDCAP_E2E_API");
        let pattern = "/Applications/World of Warcraft/_classic_beta_/WTF/Account";
        let file = std::fs::read_dir(pattern).unwrap().flatten()
            .map(|a| a.path().join("SavedVariables").join("GoldCap.lua"))
            .find(|p| p.is_file()).expect("a beta GoldCap.lua");
        let mut up = parse_forever_upload(&std::fs::read_to_string(&file).unwrap()).unwrap().expect("a Forever fold");
        up.fold.at = crate::luafile::now_unix() - 60;
        let out = upload_fold(&crate::sync::build_client(), &base, "stand-forever-token", &up).await;
        let UploadOutcome::Done { market: Some(market), .. } = out else { panic!("{out:?}") };
        assert_eq!(market, "us-beta-classic-beta-pve-2-horde");
        let logger = crate::logging::Logger::new(&std::env::temp_dir().join("goldcap-e2e-log")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        // The stand aggregates on `pnpm --filter @wowa/api forever:aggregate`; run it first.
        let crowd = refresh_crowd_at(&crate::sync::build_client(), &base, &store, "e2e", &market, 1, &logger, crate::luafile::now_unix()).await;
        let (body, summary) = crowd.expect("GCF1 back from the stand: did you run forever:aggregate?");
        assert!(body.starts_with("GCF1;us-beta-classic-beta-pve-2-horde;90;Classic Beta PvE 2;Horde;"));
        assert!(summary.items > 1000);
    }

    /// Run by hand against the local stand, never in CI, from `src-tauri`:
    ///   GOLDCAP_E2E_API=http://localhost:8092 GOLDCAP_E2E_TOKEN=<a companion token of a Pro account> \
    ///     GOLDCAP_E2E_MARKET=eu-camwow-eu5-realm-7-pve-horde \
    ///     cargo test --locked -- --ignored forever_gear_e2e
    /// `GOLDCAP_E2E_MARKET` may be left out (that market is the default). The stand's addon-data for
    /// the market must be under 72 hours old, and its gear list must pass for that market.
    /// One real Forever tick (`sync_forever_at`, the app's entry point with the base passed in) over
    /// a temp WoW folder: `forever_root_path` points there and there is no retail path, so nothing
    /// is written into the real WoW folder. Its one install holds a passport and nothing else, and
    /// its `forever.json` names the market as an accepted scan would, so no scan or other upload
    /// reaches the stand: the tick only reads addon-data, forever-gear and the lists.
    #[tokio::test]
    #[ignore]
    async fn forever_gear_e2e_against_the_local_stand() {
        let base = std::env::var("GOLDCAP_E2E_API").expect("GOLDCAP_E2E_API");
        let token = std::env::var("GOLDCAP_E2E_TOKEN").expect("GOLDCAP_E2E_TOKEN");
        let market = std::env::var("GOLDCAP_E2E_MARKET").unwrap_or_else(|_| "eu-camwow-eu5-realm-7-pve-horde".into());
        let root = machine("gear-e2e");
        put(&root, "_forever_", r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.71037", regionId = 3 } }"#);
        let install = root.join("_forever_");
        let state_path = root.join("state").join(STATE_FILE_NAME);
        let mut seeded = ForeverState::default();
        seeded.installs.entry(install.to_string_lossy().into_owned()).or_default().market = Some(market.clone());
        seeded.save_to(&state_path).unwrap();
        let config = crate::config::Config {
            forever_root_path: root.to_string_lossy().into_owned(),
            companion_token: token,
            ..crate::config::Config::default()
        };
        let logs = root.join("logs");
        let logger = crate::logging::Logger::new(&logs).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        sync_forever_at(&crate::sync::build_client(), &base, &config, &logger, &state_path, &store, crate::luafile::now_unix()).await;

        let log = std::fs::read_to_string(logs.join(crate::logging::LOG_FILE_NAME)).unwrap_or_default();
        let lua = std::fs::read_to_string(install.join("Interface/AddOns/GoldCap_AppData").join(crate::luafile::LUA_FILE_NAME)).unwrap();
        let forever = lua
            .split("foreverString = '")
            .nth(1)
            .and_then(|rest| rest.split("', ").next())
            .unwrap_or_else(|| panic!("no foreverString: does the stand have addon-data under 72 hours old for {market}?\n{lua}\n{log}"));
        assert!(forever.starts_with(&format!("GCF1;{market};")), "another market's prices: {:.120}", forever);
        let last = forever.rsplit(';').next().unwrap_or_default();
        assert!(last.starts_with("G:"), "no gear list last: is the token's account Pro, and does the list pass for {market}?\n{log}");
        let said = format!("forever gear {market}: ");
        assert!(log.lines().any(|l| l.contains(&said) && l.ends_with(" items")), "{log}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_paired_forever_install_gets_its_runs_beside_appdata() {
        let root = machine("forever-runs");
        put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let runs = r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"pro","freeLines":5,"game":"forever","runs":[{"code":"abcd2345","name":"Tailoring 1 → 100","updatedAt":"2026-10-01T09:00:00.000Z","lines":[{"itemId":2589,"qty":120,"vendor":false,"nameEn":"Linen Cloth","usual":70}]}]}"#;
        let (base, seen) = serve_forever(vec![
            answer("200 OK", r#"{"status":"accepted","market":"us-beta-classic-beta-pve-2-horde","items":1974,"dropped":0}"#),
            answer("200 OK", "{}"), // the ledger rows of the file
            answer("500 Internal Server Error", "{}"), // the crowd prices: not this test's business
            answer("500 Internal Server Error", "{}"), // the open lots: not this test's business
            answer("200 OK", runs),
        ]);
        sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        let requests: Vec<String> = seen.try_iter().collect();
        assert!(requests.iter().any(|r| r.starts_with("GET /v1/lists/companion?game=forever&market=us-beta-classic-beta-pve-2-horde ")), "{requests:?}");
        let dir = root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData");
        let written = std::fs::read_to_string(dir.join(crate::luafile::RUNS_FILE_NAME)).unwrap();
        assert!(written.contains("{ i = 2589, q = 120, v = false, n = 'Linen Cloth', u = 70 }"), "{written}");
        assert!(std::fs::read_to_string(dir.join(crate::luafile::FOREVER_TOC_FILE_NAME)).unwrap().contains("\nRuns.lua\n"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn unpaired_no_runs_are_asked_for_or_written() {
        let root = machine("forever-runs-unpaired");
        put(&root, "_classic_beta_", REAL);
        let config = crate::config::Config::default();
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        sync_forever_at_root(&crate::sync::build_client(), "http://127.0.0.1:9", &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        assert!(!root.join("_classic_beta_/Interface/AddOns/GoldCap_AppData").join(crate::luafile::RUNS_FILE_NAME).exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_paired_forever_install_sends_its_buy_purchases_once() {
        let root = machine("forever-buys");
        let sv = put(&root, "_classic_beta_", r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70009", regionId = 90 }, ledger = {
          { key = "buyrun-a", kind = "buy", source = "goldcap_buy", itemID = 2589, qty = 53, total = 3551, runCode = "k7f3qzab", at = 1790000000 } } }"#);
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let (base, seen) = serve_forever(vec![
            answer("200 OK", r#"{"accepted":1,"stored":1}"#),
            answer("200 OK", "{}"),
            answer("200 OK", r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"free","freeLines":5,"game":"forever","runs":[]}"#),
        ]);
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        let first: Vec<String> = seen.try_iter().collect();
        assert!(first[0].to_ascii_lowercase().starts_with("post /v1/forever/run-purchases "), "{first:?}");
        let key = sv.to_string_lossy().into_owned();
        assert!(state.purchases_sent.get(&key).is_some_and(|s| s.contains("buyrun-a")));
        assert!(state.purchase_stamps.contains_key(&key));
        assert!(first[1].to_ascii_lowercase().starts_with("post /v1/forever/ledger/upload "), "{first:?}");
        assert!(state.ledger_sent.get(&key).is_some_and(|s| s.len() == 1));
        assert!(state.ledger_stamps.contains_key(&key));
        // Same file next tick: not re-read, not re-sent (nothing listens on port 9 anyway).
        let again = sync_forever_at_root(&crate::sync::build_client(), "http://127.0.0.1:9", &root, &config, &logger, &root.join("s.json"), &store, 2).await;
        assert!(again.purchases_sent.get(&key).is_some_and(|s| s.contains("buyrun-a")));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_paired_forever_install_sends_its_trainers_and_merchants_once() {
        let root = machine("forever-sources");
        let sv = put(&root, "_forever_", r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.70009", regionId = 90 }, ledger = {
          { key = "buyrun-a", kind = "buy", source = "goldcap_buy", itemID = 2589, qty = 53, total = 3551, runCode = "k7f3qzab", at = 1790000000 } },
          foreverSources = { v = 1,
            trainers = { [11044] = { n = "Doctor Martin Felben", m = 1458, z = "Undercity", f = "Horde", at = 1794681535, sv = { [2334] = { r = 50, c = 225, lv = 0, i = 2458 } } } },
            vendors = { [3534] = { m = 1421, z = "Silverpine Forest", at = 1794700233, it = { [1197] = { p = 2666, k = 1, a = -1 } } } } } }"#);
        std::fs::write(root.join("_forever_/WTF/Config.wtf"), "SET textLocale \"enUS\"\n").unwrap();
        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let (base, seen) = serve_forever(vec![
            answer("200 OK", r#"{"accepted":1,"stored":1}"#),
            answer("200 OK", "{}"),
            answer("200 OK", r#"{"accepted":2,"skipped":0}"#),
            answer("500 Internal Server Error", "{}"), // the open lots: not this test's business
            answer("200 OK", r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"free","freeLines":5,"game":"forever","runs":[]}"#),
        ]);
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 1).await;
        let first: Vec<String> = seen.try_iter().collect();
        assert_eq!(first.len(), 5, "{first:?}");
        assert!(first[0].to_ascii_lowercase().starts_with("post /v1/forever/run-purchases "), "{first:?}");
        assert!(first[1].to_ascii_lowercase().starts_with("post /v1/forever/ledger/upload "), "{first:?}");
        assert!(first[2].to_ascii_lowercase().starts_with("post /v1/forever/sources "), "{first:?}");
        assert!(first[2].contains(r#""locale":"enUS""#) && first[2].contains(r#""npc":11044"#) && first[2].contains(r#""npc":3534"#), "{first:?}");
        assert!(first[3].starts_with("GET /v1/forever/ledger/open-lots/companion "), "{first:?}");
        assert!(first[4].starts_with("GET /v1/lists/companion?game=forever "), "{first:?}");
        let key = sv.to_string_lossy().into_owned();
        let want: BTreeMap<String, i64> = [("t:11044".to_string(), 1794681535), ("v:3534".to_string(), 1794700233)].into();
        assert_eq!(state.sources_sent.get(&key), Some(&want));
        assert!(state.sources_stamps.contains_key(&key));
        // Same file next tick: not re-read, not re-sent. Only the open lots and the lists are asked for again.
        let (base, seen) = serve_forever(vec![answer("500 Internal Server Error", "{}"), answer("200 OK", r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"free","freeLines":5,"game":"forever","runs":[]}"#), answer("200 OK", "{}")]);
        let again = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 2).await;
        let second: Vec<String> = seen.try_iter().collect();
        assert_eq!(second.len(), 2, "{second:?}");
        assert!(second[0].starts_with("GET /v1/forever/ledger/open-lots/companion "), "{second:?}");
        assert!(second[1].starts_with("GET /v1/lists/companion"), "{second:?}");
        assert_eq!(again.sources_sent.get(&key), Some(&want));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_paired_forever_install_sends_its_loot_counts_once_and_unpaired_sends_none() {
        let root = machine("forever-loot");
        let sv = put(&root, "_forever_", r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.71309", regionId = 3 },
          foreverLoot = { v = 1, id = "0123456789abcdef", gen = 1, region = 3, build = "1.60.1.70938", since = 1794667812, n = 1,
            rows = { ["c:2053:1421"] = "11,331,18,18,0;2589:3:5" } } }"#);
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let lists = r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"free","freeLines":5,"game":"forever","runs":[]}"#;

        // Unpaired: nothing goes up (nothing listens on port 9 anyway).
        let unpaired = sync_forever_at_root(&crate::sync::build_client(), "http://127.0.0.1:9", &root, &crate::config::Config::default(), &logger, &root.join("s.json"), &store, 1).await;
        assert!(unpaired.loot_sent.is_empty() && unpaired.loot_stamps.is_empty());

        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let (base, seen) = serve_forever(vec![answer("200 OK", r#"{"stored":1}"#), answer("500 Internal Server Error", "{}"), answer("200 OK", lists)]);
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 2).await;
        let first: Vec<String> = seen.try_iter().collect();
        assert_eq!(first.len(), 3, "{first:?}");
        assert!(first[0].to_ascii_lowercase().starts_with("post /v1/forever/loot "), "{first:?}");
        assert!(first[0].contains(r#""installId":"0123456789abcdef","gen":1,"region":3,"build":"1.60.1.70938""#), "{first:?}");
        assert!(first[1].starts_with("GET /v1/forever/ledger/open-lots/companion "), "{first:?}");
        assert!(first[2].starts_with("GET /v1/lists/companion?game=forever "), "{first:?}");
        let key = sv.to_string_lossy().into_owned();
        assert_eq!(state.loot_sent.get(&key).map(|s| s.keys().cloned().collect::<Vec<_>>()), Some(vec!["0123456789abcdef:1".to_string()]));
        assert!(state.loot_stamps.contains_key(&key));

        // Same file next tick: not re-read, not re-sent. Only the open lots and the lists are asked for again.
        let (base, seen) = serve_forever(vec![answer("500 Internal Server Error", "{}"), answer("200 OK", lists), answer("200 OK", "{}")]);
        let again = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 3).await;
        let second: Vec<String> = seen.try_iter().collect();
        assert_eq!(second.len(), 2, "{second:?}");
        assert!(second[1].starts_with("GET /v1/lists/companion"), "{second:?}");
        assert_eq!(again.loot_sent.get(&key), state.loot_sent.get(&key));

        // A refused token marks the install, as every other Forever route does. The new count has
        // one more digit, so the file's stamp changes even within the same second.
        std::fs::write(&sv, std::fs::read_to_string(&sv).unwrap().replace("11,331,", "112,331,")).unwrap();
        let (base, _seen) = serve_forever(vec![answer("401 Unauthorized", r#"{"error":"unauthorized"}"#)]);
        let refused = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 4).await;
        assert!(refused.installs.values().any(|e| e.unauthorized), "{:?}", refused.installs);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_paired_forever_install_sends_its_names_and_shared_farm_sessions_once_and_unpaired_sends_none() {
        let guid = "Player-5826-0A1B2C3D";
        let lua = |share: &str| {
            format!(
                r#"GoldCapDB = {{ client = {{ interface = 16001, build = "1.60.1.71309", regionId = 3 }}, foreverLoot = {{ v = 1, id = "0123456789abcdef" }},
                  foreverSourceNames = {{ v = 1, locale = "enUS", names = {{ ["c:3100"] = "Elder Mottled Boar" }} }},
                  forever = {{ {share} farm = {{ ["{guid}"] = {{ past = {{ {{ start = 1794600000, ended = 1794603600, loots = 4, coin = 90, lootPlayed = 3500 }} }} }} }} }} }}"#
            )
        };
        let root = machine("forever-farm");
        let sv = put(&root, "_forever_", &lua("farmShare = true,"));
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let store = std::sync::Mutex::new(std::collections::HashMap::new());
        let lists = r#"{"v":3,"generatedAt":"2026-10-01T10:00:00.000Z","plan":"free","freeLines":5,"game":"forever","runs":[]}"#;

        // Unpaired: nothing goes up (nothing listens on port 9 anyway).
        let unpaired = sync_forever_at_root(&crate::sync::build_client(), "http://127.0.0.1:9", &root, &crate::config::Config::default(), &logger, &root.join("s.json"), &store, 1).await;
        assert!(unpaired.names_sent.is_empty() && unpaired.names_stamps.is_empty());
        assert!(unpaired.farm_sent.is_empty() && unpaired.farm_stamps.is_empty());

        let config = crate::config::Config { companion_token: "tok".into(), ..crate::config::Config::default() };
        let (base, seen) = serve_forever(vec![answer("200 OK", "{}"), answer("200 OK", "{}"), answer("500 Internal Server Error", "{}"), answer("200 OK", lists)]);
        let state = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 2).await;
        let first: Vec<String> = seen.try_iter().collect();
        assert_eq!(first.len(), 4, "{first:?}");
        assert!(first[0].starts_with("POST /v1/forever/loot-names "), "{first:?}");
        assert!(first[1].starts_with("POST /v1/forever/farm-sessions "), "{first:?}");
        assert!(first[1].contains(r#""installId":"0123456789abcdef","start":1794600000"#), "{first:?}");
        assert!(first.iter().all(|r| !r.contains(guid)), "{first:?}");
        let key = sv.to_string_lossy().into_owned();
        assert_eq!(state.names_sent.get(&key).map(|s| s.len()), Some(1));
        assert_eq!(state.farm_sent.get(&key).map(|s| s.len()), Some(1));
        assert!(state.names_stamps.contains_key(&key) && state.farm_stamps.contains_key(&key));
        let saved = std::fs::read_to_string(root.join("s.json")).unwrap_or_default();
        assert!(!saved.contains(guid), "{saved}");

        // Same file next tick: not re-read, not re-sent. Only the open lots and the lists are asked for again.
        let (base, seen) = serve_forever(vec![answer("500 Internal Server Error", "{}"), answer("200 OK", lists), answer("200 OK", "{}")]);
        sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 3).await;
        let second: Vec<String> = seen.try_iter().collect();
        assert_eq!(second.len(), 2, "{second:?}");
        assert!(second[0].starts_with("GET /v1/forever/ledger/open-lots/companion "), "{second:?}");

        // Not shared: the farm sessions are not read, and what was kept of them goes.
        std::fs::write(&sv, lua("")).unwrap();
        let (base, seen) = serve_forever(vec![answer("500 Internal Server Error", "{}"), answer("200 OK", lists), answer("200 OK", "{}")]);
        let without = sync_forever_at_root(&crate::sync::build_client(), &base, &root, &config, &logger, &root.join("s.json"), &store, 4).await;
        let third: Vec<String> = seen.try_iter().collect();
        assert!(third.iter().all(|r| !r.contains("farm-sessions") && !r.contains("loot-names")), "{third:?}");
        assert!(!without.farm_sent.contains_key(&key));
        std::fs::remove_dir_all(&root).ok();
    }
}
