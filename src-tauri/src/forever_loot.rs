//! WoW: Forever loot counts. The addon counts, in the Forever install's `GoldCapDB.foreverLoot`,
//! what dropped from each creature, herb, vein or chest the player looted, per zone (goldcap-addon
//! `GoldCap/Core/ForeverLoot.lua`, shape `v = 1`); this module sends those counts to
//! `POST /v1/forever/loot`, so the site can show drop rates. No character or realm name goes up:
//! a source, its zone, how often it was opened, the copper and the items it gave, and the
//! player's level range.
//!
//! The store is a snapshot in generations: `{ v, id, gen, region, build, since, n, rows, prev }`,
//! where `id` is random per install and `prev` is the generation before (one rotation kept). The
//! site replaces what it holds for (account, id, gen) with each upload, so a generation goes up
//! whole, and again only when its content changed since the site last took it.
//!
//! A generation's `region` and `build` say where and on which game build it was counted. The addon
//! writes them on the current generation only, and a generation with rows never changes them (a
//! new build or region rotates it first). So `prev` takes them from the file when a later addon
//! writes them there, else from what this Companion sent with that generation while it was the
//! current one; with neither, it does not go up: the current generation's would be wrong for it.

use crate::forever::ITEM_MAX_ID;
use crate::forever_runs::PurchasePass;
use crate::savedvars::{opt_exact_int, opt_string, ClientPassport};
use mlua::{Lua, LuaOptions, StdLib, Table, Value};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The site's cap on this route's body. A body past it would be refused (413) whatever it holds.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
/// Rows of one generation: the addon's own `MAX_KEYS`. Past it (a damaged file) the lowest keys go.
pub const MAX_ROWS: usize = 1000;
/// One row's value. The addon keeps at most 24 items a row, about 500 characters.
const MAX_VALUE_CHARS: usize = 1024;
/// Digits in one number of a row: every such number is exact in JSON and in JavaScript.
const MAX_DIGITS: usize = 15;

/// Where and on which game build a generation was counted.
#[derive(Debug, Clone, PartialEq)]
pub struct Labels {
    pub region: i64,
    pub build: String,
}

/// One generation as the file holds it. `labels` is None when the file does not say (`prev`, as
/// the addon writes it today).
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub gen: i64,
    pub since: i64,
    pub labels: Option<Labels>,
    pub rows: BTreeMap<String, String>,
}

/// Everything one file holds: the current generation first, then `prev`.
#[derive(Debug, Clone, PartialEq)]
pub struct LootStore {
    pub passport: ClientPassport,
    pub install_id: String,
    pub generations: Vec<Found>,
}

/// One generation this Companion has seen with rows: a print of what the site took of it (empty
/// until it took it), and the labels the file gave it, so the same generation found later as `prev`
/// (which carries none) goes with them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LootSent {
    pub hash: String,
    pub region: i64,
    pub build: String,
}

/// One generation on the wire, under the site's field names.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Generation {
    pub install_id: String,
    pub gen: i64,
    pub region: i64,
    pub build: String,
    pub since: i64,
    pub rows: BTreeMap<String, String>,
}

/// Digits only, and few enough of them to stay exact.
pub(crate) fn number(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > MAX_DIGITS || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn id_at_least(s: &str, min: u64) -> bool {
    number(s).is_some_and(|v| (min..=ITEM_MAX_ID as u64).contains(&v))
}

/// `c:<npc>:<map>`, `o:<object>:<map>` or `s:<npc>:<map>:<spell>`, as `GC.ForeverLoot.Key` writes
/// them. The map is 0 when the game would not say where the player stood.
fn is_row_key(key: &str) -> bool {
    let mut parts = key.split(':');
    let ids: Vec<&str> = match parts.next() {
        Some("c") | Some("o") | Some("s") => parts.collect(),
        _ => return false,
    };
    let want = if key.starts_with("s:") { 3 } else { 2 };
    ids.len() == want && id_at_least(ids[0], 1) && id_at_least(ids[1], 0) && ids.get(2).map_or(true, |spell| id_at_least(spell, 1))
}

/// `<opens>,<copper>,<minLevel>,<maxLevel>,<skipped>;<item>:<drops>:<units> ...`, exactly as
/// `GC.ForeverLoot.EncodeRow` writes it: the two levels may be empty, and so may the item list.
fn is_row_value(value: &str) -> bool {
    if value.len() > MAX_VALUE_CHARS {
        return false;
    }
    let Some((head, items)) = value.split_once(';') else { return false };
    let fields: Vec<&str> = head.split(',').collect();
    if fields.len() != 5 || ![0, 1, 4].iter().all(|&i| number(fields[i]).is_some()) {
        return false;
    }
    if ![2, 3].iter().all(|&i| fields[i].is_empty() || number(fields[i]).is_some()) {
        return false;
    }
    items.is_empty()
        || items.split(' ').all(|item| {
            let parts: Vec<&str> = item.split(':').collect();
            parts.len() == 3 && id_at_least(parts[0], 1) && number(parts[1]).is_some() && number(parts[2]).is_some()
        })
}

/// The rows of a generation the addon could have written; anything else in the table is skipped
/// alone. In key order, so the body and its print come out the same on every pass.
fn read_rows(generation: &Table) -> BTreeMap<String, String> {
    let Ok(Value::Table(rows)) = generation.get::<Value>("rows") else { return BTreeMap::new() };
    let mut out = BTreeMap::new();
    for pair in rows.pairs::<Value, Value>() {
        let Ok((Value::String(key), Value::String(value))) = pair else { continue };
        let (Ok(key), Ok(value)) = (key.to_str(), value.to_str()) else { continue };
        if is_row_key(&key) && is_row_value(&value) {
            out.insert(key.to_string(), value.to_string());
        }
    }
    out.into_iter().take(MAX_ROWS).collect()
}

/// A generation with a number and a start, or None. Its labels only when both are readable.
fn read_generation(t: &Table) -> Option<Found> {
    let gen = opt_exact_int(t, "gen").filter(|g| (1..=ITEM_MAX_ID).contains(g))?;
    let since = opt_exact_int(t, "since").filter(|s| *s > 0)?;
    let region = opt_exact_int(t, "region").filter(|r| (1..=ITEM_MAX_ID).contains(r));
    let build = opt_string(t, "build").map(|b| b.trim().to_string()).filter(|b| crate::savedvars::is_valid_passport_build(b));
    let labels = region.zip(build).map(|(region, build)| Labels { region, build });
    Some(Found { gen, since, labels, rows: read_rows(t) })
}

/// The 16 lowercase hex digits the addon draws once per install.
pub(crate) fn is_install_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The loot store one SavedVariables file holds, or None: not a WoW: Forever file, no
/// `foreverLoot`, a store of another version or without an install id, or no row in any
/// generation.
pub fn read_loot(lua_source: &str) -> Result<Option<LootStore>, String> {
    with_forever_db(lua_source, read_loot_store)
}

/// Runs `read` on the `GoldCapDB` of a SavedVariables file, loaded with no Lua library at all, and
/// only when the file says it is WoW: Forever's. An unstamped one is unknown, not Forever.
pub(crate) fn with_forever_db<T>(lua_source: &str, read: impl FnOnce(&Table, ClientPassport) -> Option<T>) -> Result<Option<T>, String> {
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).map_err(|e| e.to_string())?;
    lua.load(lua_source).exec().map_err(|e| e.to_string())?;
    let Ok(Value::Table(db)) = lua.globals().get::<Value>("GoldCapDB") else { return Ok(None) };
    let Some(passport) = crate::savedvars::read_client(&db).filter(|p| crate::forever::is_forever_interface(p.interface)) else {
        return Ok(None);
    };
    Ok(read(&db, passport))
}

fn read_loot_store(db: &Table, passport: ClientPassport) -> Option<LootStore> {
    let Ok(Value::Table(store)) = db.get::<Value>("foreverLoot") else { return None };
    if opt_exact_int(&store, "v") != Some(1) {
        return None;
    }
    let install_id = install_id(db)?;
    let current = read_generation(&store);
    let prev = match store.get::<Value>("prev") {
        // The same number twice would make the two one generation on the site.
        Ok(Value::Table(prev)) => read_generation(&prev).filter(|p| current.as_ref().map_or(true, |c| c.gen != p.gen)),
        _ => None,
    };
    let generations: Vec<Found> = current.into_iter().chain(prev).collect();
    if generations.iter().all(|g| g.rows.is_empty()) {
        return None;
    }
    Some(LootStore { passport, install_id, generations })
}

/// `GoldCapDB.foreverLoot.id`, the random id the addon drew for this install, when it is one.
pub(crate) fn install_id(db: &Table) -> Option<String> {
    let Ok(Value::Table(store)) = db.get::<Value>("foreverLoot") else { return None };
    opt_string(&store, "id").filter(|id| is_install_id(id))
}

/// The key a generation is remembered under: a cleared store starts again at gen 1 under a new id.
fn sent_key(install_id: &str, gen: i64) -> String {
    format!("{install_id}:{gen}")
}

/// A print of one entry exactly as it goes up. The passport is not in it: a new client build alone
/// changes nothing the site holds.
pub(crate) fn print<T: Serialize>(entry: &T) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(serde_json::to_vec(entry).unwrap_or_default());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The `client` of every Forever body.
#[derive(Serialize)]
pub(crate) struct PassportBody<'a> {
    interface: i64,
    build: &'a str,
}

impl<'a> PassportBody<'a> {
    pub(crate) fn of(passport: &'a ClientPassport) -> Self {
        PassportBody { interface: passport.interface, build: &passport.build }
    }
}

#[derive(Serialize)]
struct UploadBody<'a> {
    client: PassportBody<'a>,
    stores: &'a [&'a Generation],
}

fn body(passport: &ClientPassport, stores: &[&Generation]) -> Vec<u8> {
    let body = UploadBody { client: PassportBody::of(passport), stores };
    serde_json::to_vec(&body).unwrap_or_default()
}

/// The requests one pass makes: none with nothing to send, both generations in one while the body
/// fits under the site's cap, else one each.
fn requests<'a>(passport: &ClientPassport, ready: &'a [(Generation, String)]) -> Vec<(Vec<&'a (Generation, String)>, Vec<u8>)> {
    if ready.is_empty() {
        return Vec::new();
    }
    let all: Vec<&Generation> = ready.iter().map(|(g, _)| g).collect();
    let together = body(passport, &all);
    if ready.len() < 2 || together.len() <= MAX_BODY_BYTES {
        return vec![(ready.iter().collect(), together)];
    }
    ready.iter().map(|r| (vec![r], body(passport, &[&r.0]))).collect()
}

pub enum LootOutcome {
    /// Taken, or refused for good as it is (400/413/422).
    Done,
    /// 409: not a game or a region the site takes. 404: a site that does not have the route yet.
    /// Nothing is marked sent; the file goes up again only when it changes.
    Refused,
    Unauthorized,
    Retry(String),
}

/// One request to a Forever route under the pairing token and the file's own Forever passport.
pub async fn post_forever(client: &reqwest::Client, base: &str, route: &str, token: &str, passport: &ClientPassport, body: Vec<u8>) -> LootOutcome {
    let sent = client
        .post(format!("{base}{route}"))
        .bearer_auth(token)
        .header(crate::upload::CLIENT_HEADER, passport.header_value())
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await;
    match sent {
        Err(e) => LootOutcome::Retry(crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT)),
        Ok(res) => match res.status().as_u16() {
            // 400/413/422: what was sent will never be taken as they are, so resending them
            // every tick helps nobody. Marked sent like a 200; a changed generation goes again.
            200 | 400 | 413 | 422 => LootOutcome::Done,
            404 | 409 => LootOutcome::Refused,
            401 => LootOutcome::Unauthorized,
            code => LootOutcome::Retry(format!("status {code}")),
        },
    }
}

/// One file's pass: read it, forget generations it no longer holds, send each generation whose
/// content changed since the site took it. A file with nothing to send (an older addon, another
/// game, counting turned off and cleared) makes no request at all.
pub async fn send_loot(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    file: &Path,
    sent: &mut BTreeMap<String, LootSent>,
    logger: &crate::logging::Logger,
) -> PurchasePass {
    let Ok(source) = std::fs::read_to_string(file) else { return PurchasePass::Incomplete };
    let store = match read_loot(&source) {
        Ok(Some(s)) => s,
        Ok(None) => {
            sent.clear();
            return PurchasePass::Complete;
        }
        Err(e) => {
            logger.error(&format!("{}: not readable yet ({e})", file.display()));
            return PurchasePass::Incomplete;
        }
    };
    sent.retain(|k, _| store.generations.iter().any(|g| sent_key(&store.install_id, g.gen) == *k));
    // Labels are kept from the first time a generation shows them, taken or not: one the site has
    // not taken yet (a 404 before the route exists, a 5xx) can rotate into `prev` before it is. Only
    // a generation with rows: until its first row the addon may still relabel it.
    for found in store.generations.iter().filter(|g| !g.rows.is_empty()) {
        if let Some(labels) = &found.labels {
            let entry = sent.entry(sent_key(&store.install_id, found.gen)).or_insert_with(|| LootSent {
                hash: String::new(),
                region: labels.region,
                build: labels.build.clone(),
            });
            entry.region = labels.region;
            entry.build = labels.build.clone();
        }
    }
    let mut ready: Vec<(Generation, String)> = Vec::new();
    let mut unlabeled = 0usize;
    for found in store.generations.iter().filter(|g| !g.rows.is_empty()) {
        let key = sent_key(&store.install_id, found.gen);
        let labels = found
            .labels
            .clone()
            .or_else(|| sent.get(&key).map(|s| Labels { region: s.region, build: s.build.clone() }));
        let Some(labels) = labels else {
            unlabeled += 1;
            continue;
        };
        let generation = Generation {
            install_id: store.install_id.clone(),
            gen: found.gen,
            region: labels.region,
            build: labels.build,
            since: found.since,
            rows: found.rows.clone(),
        };
        let hash = print(&generation);
        if sent.get(&key).is_some_and(|s| s.hash == hash) {
            continue;
        }
        ready.push((generation, hash));
    }
    if unlabeled > 0 {
        logger.info(&format!(
            "forever loot from {}: {unlabeled} generation kept back, the file does not say which region and game build it was counted on",
            file.display()
        ));
    }
    let mut taken = 0usize;
    for (batch, bytes) in requests(&store.passport, &ready) {
        let outcome = if bytes.len() > MAX_BODY_BYTES {
            // The site would refuse it (413); nothing is gained by sending it first.
            logger.error(&format!("forever loot from {}: too big to send ({} bytes)", file.display(), bytes.len()));
            LootOutcome::Done
        } else {
            post_forever(client, base, "/v1/forever/loot", token, &store.passport, bytes).await
        };
        match outcome {
            LootOutcome::Done => {
                for (g, hash) in &batch {
                    let lootsent = LootSent { hash: hash.clone(), region: g.region, build: g.build.clone() };
                    sent.insert(sent_key(&g.install_id, g.gen), lootsent);
                    taken += g.rows.len();
                }
            }
            LootOutcome::Refused => break,
            LootOutcome::Unauthorized => return PurchasePass::Unauthorized,
            LootOutcome::Retry(why) => {
                logger.error(&format!("forever loot from {}: will retry ({why})", file.display()));
                return PurchasePass::Incomplete;
            }
        }
    }
    if taken > 0 {
        logger.info(&format!("forever loot from {}: sent ({taken} sources)", file.display()));
    }
    PurchasePass::Complete
}

/// Requests whose entries are remembered by print, sent one after the other: a request's prints
/// join `sent` once the site took it or refused it for good. One past the site's cap is not sent
/// and counts as refused for good. Gives the pass and how many entries the site took.
pub(crate) async fn send_printed(
    client: &reqwest::Client,
    base: &str,
    route: &str,
    token: &str,
    passport: &ClientPassport,
    requests: Vec<(Vec<u8>, Vec<String>)>,
    sent: &mut BTreeSet<String>,
    logger: &crate::logging::Logger,
    label: &str,
) -> (PurchasePass, usize) {
    let mut taken = 0usize;
    for (bytes, prints) in requests {
        let outcome = if bytes.len() > MAX_BODY_BYTES {
            logger.error(&format!("{label}: too big to send ({} bytes)", bytes.len()));
            LootOutcome::Done
        } else {
            post_forever(client, base, route, token, passport, bytes).await
        };
        match outcome {
            LootOutcome::Done => {
                taken += prints.len();
                sent.extend(prints);
            }
            LootOutcome::Refused => break,
            LootOutcome::Unauthorized => return (PurchasePass::Unauthorized, taken),
            LootOutcome::Retry(why) => {
                logger.error(&format!("{label}: will retry ({why})"));
                return (PurchasePass::Incomplete, taken);
            }
        }
    }
    (PurchasePass::Complete, taken)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::forever::tests::{answer, serve_forever, serve_once};

    const CLIENT: &str = r#"client = { interface = 16001, build = "1.60.1.71309", regionId = 3 }"#;
    const ID: &str = "0123456789abcdef";

    /// A current generation with every kind of row the addon writes and things a damaged file can
    /// hold, and a `prev` as the addon writes it today: no region, no build.
    fn fixture() -> String {
        format!(
            r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 3, region = 3, build = "1.60.1.70938", since = 1794667812, n = 4,
              rows = {{
                ["c:2053:1421"] = "11,331,18,18,0;2589:3:5 4306:1:1",
                ["s:1924:1421:8617"] = "30,0,18,18,0;2318:20:20 2934:10:10",
                ["o:1594:1421"] = "1,0,17,17,0;",
                ["c:100:0"] = "2,7,,,1;",
                ["x:1:1421"] = "1,0,1,1,0;",
                ["c:1"] = "1,0,1,1,0;",
                ["c:0:1421"] = "1,0,1,1,0;",
                ["s:5:1421"] = "1,0,1,1,0;",
                ["c:6:1421:8617"] = "1,0,1,1,0;",
                ["c:7:1421"] = "1,0,1,1,0",
                ["c:8:1421"] = "1,0,1,1;",
                ["c:9:1421"] = "1,0,1,1,0;2589:3",
                ["c:10:1421"] = "1,0,1,1,0;2589:3:5  4306:1:1",
                ["c:11:1421"] = "-1,0,1,1,0;",
                ["c:12:1421"] = "1.5,0,1,1,0;",
                ["c:13:1421"] = "1,0,1,1,0;0:1:1",
                ["c:14:1421"] = "1,0,1,1,0;2589:3:5 ",
                ["c:15:1421"] = "1,0,1,1,0;{long}",
                ["c:16:1421"] = 5,
                ["c:17:1421"] = {{ }},
                [18] = "1,0,1,1,0;",
              }},
              prev = {{ gen = 2, since = 1794047517, to = 1794667812, n = 2,
                rows = {{ ["c:1888:1421"] = "8,338,18,18,0;1815:1:1 2589:3:4", ["c:1923:1421"] = "11,0,18,18,0;2672:9:12" }} }} }} }}"#,
            long = "2589:1:1 ".repeat(120).trim_end()
        )
    }

    fn current_rows() -> serde_json::Value {
        serde_json::json!({
            "c:100:0": "2,7,,,1;",
            "c:2053:1421": "11,331,18,18,0;2589:3:5 4306:1:1",
            "o:1594:1421": "1,0,17,17,0;",
            "s:1924:1421:8617": "30,0,18,18,0;2318:20:20 2934:10:10"
        })
    }

    fn prev_rows() -> serde_json::Value {
        serde_json::json!({ "c:1888:1421": "8,338,18,18,0;1815:1:1 2589:3:4", "c:1923:1421": "11,0,18,18,0;2672:9:12" })
    }

    /// `<root>/_forever_/WTF/Account/A/SavedVariables/GoldCap.lua`.
    pub(crate) fn install(label: &str, lua: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("goldcap-forever-loot-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sv = root.join("_forever_").join("WTF").join("Account").join("A").join("SavedVariables");
        std::fs::create_dir_all(&sv).unwrap();
        let file = sv.join("GoldCap.lua");
        std::fs::write(&file, lua).unwrap();
        (root, file)
    }

    pub(crate) fn body_of(request: &str) -> serde_json::Value {
        serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    }

    fn gens(body: &serde_json::Value) -> Vec<i64> {
        body["stores"].as_array().unwrap().iter().map(|s| s["gen"].as_i64().unwrap()).collect()
    }

    /// What the site was told it took of a generation earlier: its labels, under a print that
    /// matches nothing, so the generation goes again.
    fn seen_before(gen: i64, region: i64, build: &str) -> (String, LootSent) {
        (sent_key(ID, gen), LootSent { hash: "old".into(), region, build: build.into() })
    }

    /// The generations the site took, by key.
    fn taken(sent: &BTreeMap<String, LootSent>) -> Vec<String> {
        sent.iter().filter(|(_, s)| !s.hash.is_empty()).map(|(k, _)| k.clone()).collect()
    }

    async fn pass(base: &str, file: &Path, sent: &mut BTreeMap<String, LootSent>, logger: &crate::logging::Logger) -> PurchasePass {
        send_loot(&crate::sync::build_client(), base, "tok", file, sent, logger).await
    }

    #[test]
    fn only_rows_the_addon_could_have_written_are_read() {
        let store = read_loot(&fixture()).unwrap().expect("a store");
        assert_eq!(store.install_id, ID);
        assert_eq!(store.passport.header_value(), "16001/1.60.1.71309");
        let current = &store.generations[0];
        assert_eq!((current.gen, current.since), (3, 1794667812));
        assert_eq!(current.labels, Some(Labels { region: 3, build: "1.60.1.70938".into() }), "the store's own build, not the client's");
        assert_eq!(serde_json::to_value(&current.rows).unwrap(), current_rows());
        let prev = &store.generations[1];
        assert_eq!((prev.gen, prev.since, prev.labels.clone()), (2, 1794047517, None));
        assert_eq!(serde_json::to_value(&prev.rows).unwrap(), prev_rows());
    }

    #[test]
    fn a_generation_carries_labels_only_when_both_are_readable() {
        let with = |labels: &str| {
            let lua = format!(r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 1, since = 5, {labels} rows = {{ ["c:1:1"] = "1,0,1,1,0;" }} }} }}"#);
            read_loot(&lua).unwrap().unwrap().generations[0].labels.clone()
        };
        assert_eq!(with(r#"region = 3, build = "1.60.1.70938","#), Some(Labels { region: 3, build: "1.60.1.70938".into() }));
        assert_eq!(with(r#"region = 3,"#), None);
        assert_eq!(with(r#"build = "1.60.1.70938","#), None);
        assert_eq!(with(r#"region = 0, build = "1.60.1.70938","#), None);
        assert_eq!(with(r#"region = 3.5, build = "1.60.1.70938","#), None);
        assert_eq!(with(r#"region = 3, build = "1.60.x","#), None);
        assert_eq!(with(r#"region = 3, build = 7,"#), None);
    }

    #[test]
    fn a_generation_has_at_most_the_addons_thousand_rows_lowest_keys_first() {
        let rows: String = (1..=MAX_ROWS + 20).rev().map(|i| format!(r#"["c:{i}:1"] = "1,0,1,1,0;","#)).collect();
        let lua = format!(r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 1, since = 5, region = 3, build = "1.60.1.1", rows = {{ {rows} }} }} }}"#);
        let rows = &read_loot(&lua).unwrap().unwrap().generations[0].rows;
        assert_eq!(rows.len(), MAX_ROWS);
        // Key order is string order, where ':' sorts after every digit: the twenty that go run
        // from "c:983:1" to "c:999:1", "c:99:1" and "c:9:1".
        assert!(rows.contains_key("c:1:1") && rows.contains_key("c:1000:1") && rows.contains_key("c:982:1"));
        assert!(!rows.contains_key("c:9:1") && !rows.contains_key("c:999:1") && !rows.contains_key("c:983:1"));
    }

    #[tokio::test]
    async fn a_file_with_nothing_to_send_makes_no_request() {
        let full = fixture();
        let empty = |current: &str, prev: &str| {
            format!(
                r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 2, region = 3, build = "1.60.1.70938", since = 5, n = 0, rows = {{ {current} }}, prev = {{ gen = 1, since = 4, n = 0, rows = {{ {prev} }} }} }} }}"#
            )
        };
        // (what, read as no store at all, the file)
        let cases = [
            ("another version", true, full.replace("v = 1,", "v = 2,")),
            ("no version", true, full.replace("v = 1,", "")),
            ("no install id", true, full.replace(&format!(r#"id = "{ID}","#), "")),
            ("an install id the addon does not draw", true, full.replace(ID, "0123456789ABCDEF")),
            ("a short install id", true, full.replace(ID, "0123")),
            ("no store", true, format!("GoldCapDB = {{ {CLIENT}, ledger = {{ }} }}")),
            ("a store that is not a table", true, format!("GoldCapDB = {{ {CLIENT}, foreverLoot = true }}")),
            ("both generations empty", true, empty("", "")),
            ("only rows that are skipped", true, empty(r#"["x:1:1"] = "1,0,1,1,0;""#, r#"["c:1:1"] = 5"#)),
            ("rows that are not tables", true, full.replace("rows = {", "rows = 3, junk = {")),
            ("retail", true, full.replace(r#"interface = 16001, build = "1.60.1.71309""#, r#"interface = 120100, build = "12.1.0.69933""#)),
            ("no passport", true, full.replace(&format!("{CLIENT},"), "")),
            ("no GoldCapDB", true, "GoldCapOther = { }".to_string()),
            // Rows are left, but nothing says where or on which build they were counted.
            ("a current generation without a number, prev without labels", false, full.replace("gen = 3,", "")),
            ("a current generation without labels", false, full.replace("region = 3, build = \"1.60.1.70938\",", "").replace("prev = {", "old = {")),
        ];
        let (root, file) = install("silent", "");
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        for (what, none, lua) in cases {
            assert_eq!(read_loot(&lua).unwrap().is_none(), none, "{what}");
            std::fs::write(&file, &lua).unwrap();
            // What was remembered for a generation the file no longer holds is forgotten. A
            // generation still in the file would go with the labels remembered for it (the
            // rotation test), so that case starts with none.
            let mut sent: BTreeMap<String, LootSent> = [seen_before(3, 3, "1.60.1.70938")].into();
            if what == "a current generation without labels" {
                sent.clear();
            }
            // Nothing listens on port 9: a request would come back as Incomplete.
            let outcome = pass("http://127.0.0.1:9", &file, &mut sent, &logger).await;
            assert!(matches!(outcome, PurchasePass::Complete), "{what}");
            assert!(sent.is_empty(), "{what}");
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn the_current_generation_goes_up_under_the_forever_passport_and_prev_without_labels_waits() {
        let (root, file) = install("route", &fixture());
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeMap::new();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":4}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let request = seen.recv().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.starts_with("post /v1/forever/loot "), "{request}");
        assert!(lower.contains("x-goldcap-client: 16001/1.60.1.71309"), "{request}");
        assert!(lower.contains("authorization: bearer tok"), "{request}");
        assert!(lower.contains("content-type: application/json"), "{request}");
        assert_eq!(
            body_of(&request),
            serde_json::json!({
                "client": { "interface": 16001, "build": "1.60.1.71309" },
                "stores": [
                    { "installId": ID, "gen": 3, "region": 3, "build": "1.60.1.70938", "since": 1794667812, "rows": current_rows() }
                ]
            })
        );
        assert_eq!(sent.keys().cloned().collect::<Vec<_>>(), vec![sent_key(ID, 3)]);
        assert_eq!((sent[&sent_key(ID, 3)].region, sent[&sent_key(ID, 3)].build.as_str()), (3, "1.60.1.70938"));
        let log = std::fs::read_to_string(root.join("logs").join(crate::logging::LOG_FILE_NAME)).unwrap();
        assert!(log.contains("1 generation kept back"), "{log}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn prev_goes_with_the_labels_it_was_sent_with_as_the_current_generation() {
        let (root, file) = install("prev-from-state", &fixture());
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent: BTreeMap<String, LootSent> = [seen_before(2, 3, "1.60.1.70009")].into();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":6}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(
            body_of(&seen.recv().unwrap()),
            serde_json::json!({
                "client": { "interface": 16001, "build": "1.60.1.71309" },
                "stores": [
                    { "installId": ID, "gen": 3, "region": 3, "build": "1.60.1.70938", "since": 1794667812, "rows": current_rows() },
                    { "installId": ID, "gen": 2, "region": 3, "build": "1.60.1.70009", "since": 1794047517, "rows": prev_rows() }
                ]
            })
        );
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[&sent_key(ID, 2)].build, "1.60.1.70009");
        assert_ne!(sent[&sent_key(ID, 2)].hash, "old");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn prev_goes_with_its_own_labels_when_the_file_has_them() {
        let lua = fixture().replace("prev = { gen = 2,", r#"prev = { gen = 2, region = 1, build = "1.60.1.69000","#);
        let (root, file) = install("prev-own-labels", &lua);
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        // The file wins over what this Companion remembers.
        let mut sent: BTreeMap<String, LootSent> = [seen_before(2, 3, "1.60.1.70009")].into();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":6}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let body = body_of(&seen.recv().unwrap());
        assert_eq!(gens(&body), vec![3, 2]);
        assert_eq!((body["stores"][1]["region"].as_i64(), body["stores"][1]["build"].as_str()), (Some(1), Some("1.60.1.69000")));
        assert_eq!(sent[&sent_key(ID, 2)].build, "1.60.1.69000");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_generation_goes_again_only_when_its_content_changed() {
        let (root, file) = install("unchanged", &fixture());
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent: BTreeMap<String, LootSent> = [seen_before(2, 3, "1.60.1.70009")].into();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"stored":6}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let after_first = sent.clone();

        // Nothing changed: no request at all (nothing listens on port 9).
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(sent, after_first);

        // A new client build alone changes nothing the site holds.
        std::fs::write(&file, fixture().replace(r#"build = "1.60.1.71309""#, r#"build = "1.60.1.72000""#)).unwrap();
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(sent, after_first);

        // One more creature looted: the current generation goes again, alone and whole.
        let more = fixture().replace(r#"["o:1594:1421"] = "1,0,17,17,0;""#, r#"["o:1594:1421"] = "2,0,17,17,0;""#);
        std::fs::write(&file, &more).unwrap();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":4}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let body = body_of(&seen.recv().unwrap());
        assert_eq!(gens(&body), vec![3]);
        assert_eq!(body["stores"][0]["rows"]["o:1594:1421"], "2,0,17,17,0;");
        assert_eq!(body["stores"][0]["rows"].as_object().unwrap().len(), 4);
        assert_ne!(sent[&sent_key(ID, 3)].hash, after_first[&sent_key(ID, 3)].hash);
        assert_eq!(sent[&sent_key(ID, 2)], after_first[&sent_key(ID, 2)]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn after_a_rotation_prev_goes_again_only_if_it_grew_and_under_its_old_labels() {
        let gen1 = |opens: u32| format!(r#"["c:1888:1421"] = "{opens},338,18,18,0;1815:1:1 2589:3:4""#);
        let (root, file) = install("rotation", "");
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeMap::new();

        // Gen 1 is current and goes up with its labels.
        std::fs::write(&file, format!(r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 1, region = 3, build = "1.60.1.70009", since = 100, n = 1, rows = {{ {} }} }} }}"#, gen1(8))).unwrap();
        let (base, _seen) = serve_once(answer("200 OK", r#"{"stored":1}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));

        // A patch: gen 1 becomes prev, as the addon writes it, without labels; gen 2 is new.
        let rotated = |prev_rows: String| {
            format!(
                r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 2, region = 3, build = "1.60.1.70938", since = 200, n = 1,
                  rows = {{ ["c:2053:1421"] = "1,5,19,19,0;" }}, prev = {{ gen = 1, since = 100, to = 200, n = 1, rows = {{ {prev_rows} }} }} }} }}"#
            )
        };
        std::fs::write(&file, rotated(gen1(8))).unwrap();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":1}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(gens(&body_of(&seen.recv().unwrap())), vec![2], "prev is what the site already has");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[&sent_key(ID, 1)].build, "1.60.1.70009");

        // Gen 1 had grown in the game before it rotated: it goes again, under the build it was
        // counted on, not the current one.
        std::fs::write(&file, rotated(gen1(9))).unwrap();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":1}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let body = body_of(&seen.recv().unwrap());
        assert_eq!(gens(&body), vec![1]);
        assert_eq!((body["stores"][0]["build"].as_str(), body["stores"][0]["since"].as_i64()), (Some("1.60.1.70009"), Some(100)));

        // The next rotation drops gen 1 from the file, and from what is remembered.
        std::fs::write(
            &file,
            format!(r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 3, region = 3, build = "1.60.1.71309", since = 300, n = 0, rows = {{ }}, prev = {{ gen = 2, since = 200, n = 1, rows = {{ ["c:2053:1421"] = "1,5,19,19,0;" }} }} }} }}"#),
        )
        .unwrap();
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(sent.keys().cloned().collect::<Vec<_>>(), vec![sent_key(ID, 2)]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_batch_refused_for_good_is_marked_like_a_taken_one() {
        let (root, file) = install("refused-for-good", &fixture());
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        for status in ["200 OK", "400 Bad Request", "413 Payload Too Large", "422 Unprocessable Entity"] {
            let mut sent: BTreeMap<String, LootSent> = [seen_before(2, 3, "1.60.1.70009")].into();
            let (base, _seen) = serve_once(answer(status, r#"{"error":"bad_request"}"#));
            assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete), "{status}");
            assert_eq!(sent.len(), 2, "{status}");
            assert!(sent.values().all(|s| s.hash != "old"), "{status}");
            // And not sent again.
            assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete), "{status}");
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_refused_token_stops_the_pass_and_a_site_that_will_not_take_it_marks_nothing() {
        let (root, file) = install("refusals", &fixture());
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();

        let mut sent = BTreeMap::new();
        let (base, _seen) = serve_once(answer("401 Unauthorized", r#"{"error":"unauthorized"}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Unauthorized));
        assert!(taken(&sent).is_empty());

        // 404 is a site without the route yet, 409 one that does not take this game or region.
        // Complete, so the file's stamp is kept and it goes again only when it changes; nothing is
        // marked sent, so a site that learns the route later still gets every generation.
        for status in ["404 Not Found", "409 Conflict"] {
            let (base, seen) = serve_forever(vec![answer(status, r#"{"error":"nope"}"#), answer("200 OK", "{}")]);
            assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete), "{status}");
            assert!(taken(&sent).is_empty(), "{status}");
            assert_eq!(seen.try_iter().count(), 1, "{status}");
        }

        // Anything else is tried again next tick, with nothing marked.
        for status in ["429 Too Many Requests", "500 Internal Server Error", "502 Bad Gateway"] {
            let (base, _seen) = serve_once(answer(status, "{}"));
            assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Incomplete), "{status}");
            assert!(taken(&sent).is_empty(), "{status}");
        }
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Incomplete), "nobody listening at all");
        assert!(taken(&sent).is_empty());
        // What is kept all along is the current generation's labels, for the day it becomes prev.
        assert_eq!(sent.keys().cloned().collect::<Vec<_>>(), vec![sent_key(ID, 3)]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_generation_the_site_has_not_taken_yet_still_lends_its_labels_to_prev() {
        let lua = |current: &str, prev: &str| {
            format!(r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", {current}, prev = {{ {prev} }} }} }}"#)
        };
        let gen1_rows = r#"rows = { ["c:1888:1421"] = "8,338,18,18,0;" }"#;
        let (root, file) = install("labels-before-taken", "");
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeMap::new();

        // A generation without a row yet has labels the addon may still change: none are kept.
        let fresh = lua(r#"gen = 2, region = 3, build = "1.60.1.70938", since = 200, n = 0, rows = { }"#, &format!("gen = 1, since = 100, n = 1, {gen1_rows}"));
        std::fs::write(&file, fresh).unwrap();
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert!(sent.is_empty());

        // Gen 1 with rows, and a site without the route yet: nothing is taken, the labels are kept.
        let current = format!(r#"gen = 1, region = 3, build = "1.60.1.70009", since = 100, n = 1, {gen1_rows}"#);
        std::fs::write(&file, lua(&current, "gen = 0")).unwrap();
        let (base, _seen) = serve_once(answer("404 Not Found", r#"{"error":"not_found"}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(sent[&sent_key(ID, 1)], LootSent { hash: String::new(), region: 3, build: "1.60.1.70009".into() });

        // A patch comes before the route: gen 1 is prev now, without labels. Once the route is
        // there, both go, gen 1 under the build it was counted on.
        let rotated = lua(
            r#"gen = 2, region = 3, build = "1.60.1.70938", since = 200, n = 1, rows = { ["c:2053:1421"] = "1,5,19,19,0;" }"#,
            &format!("gen = 1, since = 100, to = 200, n = 1, {gen1_rows}"),
        );
        std::fs::write(&file, rotated).unwrap();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":2}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let body = body_of(&seen.recv().unwrap());
        assert_eq!(gens(&body), vec![2, 1]);
        assert_eq!((body["stores"][1]["build"].as_str(), body["stores"][1]["since"].as_i64()), (Some("1.60.1.70009"), Some(100)));
        assert_eq!(taken(&sent), vec![sent_key(ID, 1), sent_key(ID, 2)]);
        std::fs::remove_dir_all(&root).ok();
    }

    /// `count` rows of `items` items each: `c:<n>:1421` keys, or the longest keys an `s` row can
    /// have.
    fn big_rows(count: usize, items: usize, long_keys: bool) -> String {
        let value = format!("9,999,60,60,0;{}", vec!["211785:9999:99999"; items].join(" "));
        (1..=count)
            .map(|i| match long_keys {
                true => format!(r#"["s:{}:2000000000:2000000000"] = "{value}","#, 2_000_000_000 + i),
                false => format!(r#"["c:{i}:1421"] = "{value}","#),
            })
            .collect()
    }

    #[tokio::test]
    async fn two_generations_too_big_for_one_body_go_one_each() {
        // About 640 KB each: one fits under the cap, both together do not.
        let lua = format!(
            r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 2, region = 3, build = "1.60.1.70938", since = 200, n = 1000, rows = {{ {} }},
              prev = {{ gen = 1, region = 3, build = "1.60.1.70009", since = 100, n = 1000, rows = {{ {} }} }} }} }}"#,
            big_rows(1000, 34, false),
            big_rows(1000, 34, false)
        );
        let (root, file) = install("split", &lua);
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeMap::new();
        let (base, seen) = serve_forever(vec![answer("200 OK", r#"{"stored":1000}"#), answer("500 Internal Server Error", "{}")]);
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Incomplete));
        let requests: Vec<String> = seen.try_iter().collect();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|r| r.split("\r\n\r\n").nth(1).unwrap().len() <= MAX_BODY_BYTES));
        assert_eq!((gens(&body_of(&requests[0])), gens(&body_of(&requests[1]))), (vec![2], vec![1]));
        assert_eq!(taken(&sent), vec![sent_key(ID, 2)], "the taken one stays taken");

        // Next pass: only the one the site did not take.
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":1000}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(gens(&body_of(&seen.recv().unwrap())), vec![1]);
        assert_eq!(taken(&sent), vec![sent_key(ID, 1), sent_key(ID, 2)]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_generation_past_the_cap_on_its_own_is_never_sent() {
        // 1000 rows of 1021 characters under 34-character keys: past 1 MiB alone.
        let lua = format!(
            r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}", gen = 1, region = 3, build = "1.60.1.70938", since = 100, n = 1000, rows = {{ {} }} }} }}"#,
            big_rows(1000, 56, true)
        );
        let store = read_loot(&lua).unwrap().unwrap();
        assert_eq!(store.generations[0].rows.len(), 1000, "every row is one the addon could write");
        let (root, file) = install("past-cap", &lua);
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeMap::new();
        // Nothing listens on port 9: a request would come back as Incomplete.
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(sent.len(), 1, "marked like the 413 it would get");
        let log = std::fs::read_to_string(root.join("logs").join(crate::logging::LOG_FILE_NAME)).unwrap();
        assert!(log.contains("too big to send"), "{log}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// Run by hand, never in CI: sends the owner's real WoW: Forever SavedVariables, read-only,
    /// through this module's pass, to a local API (or anything that answers on that port):
    ///   GOLDCAP_E2E_API=http://localhost:8093 GOLDCAP_E2E_TOKEN=stand-forever-token \
    ///     cargo test --locked -- --ignored forever_loot_e2e --nocapture
    #[tokio::test]
    #[ignore]
    async fn forever_loot_e2e_against_the_local_stand() {
        let base = std::env::var("GOLDCAP_E2E_API").expect("GOLDCAP_E2E_API");
        let token = std::env::var("GOLDCAP_E2E_TOKEN").expect("GOLDCAP_E2E_TOKEN");
        let accounts = "/Applications/World of Warcraft/_forever_/WTF/Account";
        let file = std::fs::read_dir(accounts).unwrap().flatten()
            .map(|a| a.path().join("SavedVariables").join("GoldCap.lua"))
            .find(|p| p.is_file()).expect("a WoW: Forever GoldCap.lua");
        let store = read_loot(&std::fs::read_to_string(&file).unwrap()).unwrap().expect("a loot store");
        for g in &store.generations {
            println!("gen {} since {} labels {:?}: {} rows", g.gen, g.since, g.labels, g.rows.len());
        }
        let dir = std::env::temp_dir().join("goldcap-e2e-loot-log");
        let logger = crate::logging::Logger::new(&dir).unwrap();
        let mut sent = BTreeMap::new();
        let outcome = send_loot(&crate::sync::build_client(), &base, &token, &file, &mut sent, &logger).await;
        println!("{}", std::fs::read_to_string(dir.join(crate::logging::LOG_FILE_NAME)).unwrap_or_default());
        assert!(matches!(outcome, PurchasePass::Complete));
        assert!(!sent.is_empty(), "nothing went up");
    }
}
