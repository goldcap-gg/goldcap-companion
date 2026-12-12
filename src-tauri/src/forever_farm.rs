//! WoW: Forever farm sessions. The addon keeps, per character in `GoldCapDB.forever.farm`, the
//! farm sessions that ended (`past`): when, how long, how much was looted and where. This module
//! sends them to `POST /v1/forever/farm-sessions`, so the site can show what a farm earns.
//!
//! Only while the addon shares them: `GoldCapDB.forever.farmShare` must be `true`. The addon sets it
//! once it has told the player in chat, and the player turns it off in the addon's Settings or with
//! `/gc loot off`; anything but `true` leaves the file's farm sessions unread. They go under the random id the addon drew
//! for the install (`GoldCapDB.foreverLoot.id`); the character a session belongs to is neither sent
//! nor written down anywhere. A session still running (`cur`) is never read. Each session is
//! remembered by a print of what went up, so only new or changed ones go again.

use crate::forever::{item_id, ITEM_MAX_ID};
use crate::forever_loot::{install_id, print, send_printed, with_forever_db, PassportBody};
use crate::forever_runs::PurchasePass;
use crate::savedvars::{opt_exact_int, opt_string, ClientPassport};
use mlua::{Table, Value};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub const ROUTE: &str = "/v1/forever/farm-sessions";
/// Sessions in one request; more go in several.
pub const MAX_SESSIONS: usize = 100;
/// Times, seconds, counts and copper: exact in JSON and in JavaScript.
const MAX_NUMBER: i64 = 999_999_999_999_999;
const MAX_LEVEL: i64 = 255;
const MAX_PARTY: i64 = 40;
const MAX_CLASS_CHARS: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub id: i64,
    pub n: i64,
    pub bound: bool,
}

/// The class as the addon keeps it: the game's class token (`WARRIOR`) or its class id.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Class {
    Id(i64),
    Token(String),
}

/// One ended session on the wire.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub install_id: String,
    pub start: i64,
    pub ended: i64,
    pub seconds: i64,
    pub loots: i64,
    pub coin: i64,
    pub zones: BTreeMap<String, i64>,
    pub items: Vec<Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<Class>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub party: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FarmStore {
    pub passport: ClientPassport,
    pub sessions: Vec<Session>,
}

fn table(t: &Table, key: &str) -> Option<Table> {
    match t.get::<Value>(key) {
        Ok(Value::Table(t)) => Some(t),
        _ => None,
    }
}

fn count_of(value: &Value) -> Option<i64> {
    match value {
        Value::Integer(i) if (0..=MAX_NUMBER).contains(i) => Some(*i),
        Value::Number(n) if n.fract() == 0.0 && *n >= 0.0 && *n <= MAX_NUMBER as f64 => Some(*n as i64),
        _ => None,
    }
}

fn count(t: &Table, key: &str) -> Option<i64> {
    count_of(&t.get::<Value>(key).ok()?)
}

fn class(t: &Table) -> Option<Class> {
    if let Some(id) = opt_exact_int(t, "class").filter(|c| (1..=99).contains(c)) {
        return Some(Class::Id(id));
    }
    let token = opt_string(t, "class")?;
    let ok = !token.is_empty() && token.len() <= MAX_CLASS_CHARS && token.bytes().all(|b| b.is_ascii_uppercase());
    ok.then_some(Class::Token(token))
}

/// `true`, or 1 the way some saved tables write it. Missing is not bound.
fn bound(value: Value) -> Option<bool> {
    match value {
        Value::Nil | Value::Boolean(false) | Value::Integer(0) => Some(false),
        Value::Boolean(true) | Value::Integer(1) => Some(true),
        Value::Number(n) if n == 0.0 || n == 1.0 => Some(n == 1.0),
        _ => None,
    }
}

/// `[uiMapId] = seconds`; a bad entry is left out alone.
fn zones(t: &Table) -> BTreeMap<String, i64> {
    let Some(zones) = table(t, "zones") else { return BTreeMap::new() };
    zones
        .pairs::<Value, Value>()
        .flatten()
        .filter_map(|(k, v)| Some((item_id(&k)?.to_string(), count_of(&v)?)))
        .collect()
}

/// `[itemId] = { n, q, b }`; a bad entry is left out alone. In item order.
fn items(t: &Table) -> Vec<Item> {
    let Some(items) = table(t, "items") else { return Vec::new() };
    let mut out: Vec<Item> = items
        .pairs::<Value, Value>()
        .flatten()
        .filter_map(|(k, v)| {
            let Value::Table(item) = v else { return None };
            let n = count(&item, "n").filter(|n| *n > 0)?;
            Some(Item { id: item_id(&k)?, n, bound: bound(item.get::<Value>("b").ok()?)? })
        })
        .collect();
    out.sort_by_key(|i| i.id);
    out
}

/// One ended session, or None when one of its own numbers is missing or wrong. A bad optional
/// field is left out alone.
fn session(t: &Table, install_id: &str) -> Option<Session> {
    let start = count(t, "start").filter(|s| *s > 0)?;
    let ended = count(t, "ended").filter(|e| *e >= start)?;
    Some(Session {
        install_id: install_id.to_string(),
        start,
        ended,
        seconds: count(t, "lootPlayed")?,
        loots: count(t, "loots")?,
        coin: count(t, "coin")?,
        zones: zones(t),
        items: items(t),
        level: opt_exact_int(t, "lvl").filter(|l| (1..=MAX_LEVEL).contains(l)),
        class: class(t),
        party: opt_exact_int(t, "party").filter(|p| (1..=MAX_PARTY).contains(p)),
        instance_id: opt_exact_int(t, "inst").filter(|i| (1..=ITEM_MAX_ID).contains(i)),
    })
}

fn read_store(db: &Table, passport: ClientPassport) -> Option<FarmStore> {
    let forever = table(db, "forever")?;
    if !matches!(forever.get::<Value>("farmShare"), Ok(Value::Boolean(true))) {
        return None;
    }
    let install_id = install_id(db)?;
    let mut sessions = Vec::new();
    // The character key is only walked through, never kept.
    for (_, character) in table(&forever, "farm")?.pairs::<Value, Value>().flatten() {
        let Value::Table(character) = character else { continue };
        let Some(past) = table(&character, "past") else { continue };
        for (_, entry) in past.pairs::<Value, Value>().flatten() {
            if let Some(s) = match entry {
                Value::Table(t) => session(&t, &install_id),
                _ => None,
            } {
                sessions.push(s);
            }
        }
    }
    if sessions.is_empty() {
        return None;
    }
    // In one order, so the same file makes the same requests on every pass.
    sessions.sort_by_cached_key(|s| (s.start, s.ended, print(s)));
    Some(FarmStore { passport, sessions })
}

/// The ended farm sessions one SavedVariables file holds, or None: not a WoW: Forever file, sharing
/// not on in the addon, no install id, or no session.
pub fn read_farm(lua_source: &str) -> Result<Option<FarmStore>, String> {
    with_forever_db(lua_source, read_store)
}

#[derive(Serialize)]
struct UploadBody<'a> {
    client: PassportBody<'a>,
    sessions: Vec<&'a Session>,
}

/// One file's pass: read it, forget prints of sessions it no longer holds, send what is new or
/// changed. A file with nothing to send makes no request at all.
pub async fn send_farm(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    file: &Path,
    sent: &mut BTreeSet<String>,
    logger: &crate::logging::Logger,
) -> PurchasePass {
    let Ok(source) = std::fs::read_to_string(file) else { return PurchasePass::Incomplete };
    let store = match read_farm(&source) {
        Ok(Some(s)) => s,
        Ok(None) => {
            sent.clear();
            return PurchasePass::Complete;
        }
        // The reader's own message can quote the file, so it stays out of the log.
        Err(_) => {
            logger.error(&format!("{}: farm sessions not readable yet", file.display()));
            return PurchasePass::Incomplete;
        }
    };
    let all: Vec<(&Session, String)> = store.sessions.iter().map(|s| (s, print(s))).collect();
    sent.retain(|p| all.iter().any(|(_, q)| q == p));
    let pending: Vec<_> = all.into_iter().filter(|(_, p)| !sent.contains(p)).collect();
    let requests = pending
        .chunks(MAX_SESSIONS)
        .map(|chunk| {
            let body = UploadBody { client: PassportBody::of(&store.passport), sessions: chunk.iter().map(|(s, _)| *s).collect() };
            (serde_json::to_vec(&body).unwrap_or_default(), chunk.iter().map(|(_, p)| p.clone()).collect())
        })
        .collect();
    let label = format!("forever farm sessions from {}", file.display());
    let (pass, taken) = send_printed(client, base, ROUTE, token, &store.passport, requests, sent, logger, &label).await;
    if taken > 0 {
        logger.info(&format!("{label}: sent ({taken} sessions)"));
    }
    pass
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forever::tests::{answer, serve_forever, serve_once};
    use crate::forever_loot::tests::{body_of, install};

    const CLIENT: &str = r#"client = { interface = 16001, build = "1.60.1.71309", regionId = 3 }"#;
    const ID: &str = "0123456789abcdef";
    const GUID: &str = "Player-5826-0A1B2C3D";

    const GOOD: &str = r#"{ start = 1794600000, ended = 1794603600, loots = 42, coin = 12345, lootPlayed = 3300,
        zones = { [1421] = 3000, [1422] = 300, [0] = 5, [1423] = -1 },
        items = { [2589] = { n = 30, q = 1, b = false }, [4306] = { n = 2, q = 1, b = true }, [7] = { n = 0, q = 1 }, [8] = { q = 1 }, [9] = 3 },
        lvl = 18, class = "MAGE", party = 1, inst = 289 }"#;

    fn fixture(share: &str) -> String {
        format!(
            r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}" }}, forever = {{ {share} lootOff = true,
              farm = {{ ["{GUID}"] = {{ name = "Alicebank", cur = {{ start = 1794700000, loots = 1, coin = 1, lootPlayed = 1 }},
                past = {{
                  {GOOD},
                  {{ start = 1794500000, ended = 1794500600, loots = 3, coin = 0, lootPlayed = 600, lvl = 0, class = "mage", party = 0 }},
                  {{ start = 1794400000, ended = 1794300000, loots = 3, coin = 0, lootPlayed = 1 }},
                  {{ start = 1794400000, ended = 1794400100, loots = -3, coin = 0, lootPlayed = 1 }},
                  {{ start = 1794400000, ended = 1794400100, loots = 3, lootPlayed = 1 }},
                  {{ ended = 1794400100, loots = 3, coin = 0, lootPlayed = 1 }},
                  "flat",
                }} }} }} }} }}"#
        )
    }

    fn good_json() -> serde_json::Value {
        serde_json::json!({
            "installId": ID, "start": 1794600000, "ended": 1794603600, "seconds": 3300, "loots": 42, "coin": 12345,
            "zones": { "1421": 3000, "1422": 300 },
            "items": [{ "id": 2589, "n": 30, "bound": false }, { "id": 4306, "n": 2, "bound": true }],
            "level": 18, "class": "MAGE", "party": 1, "instanceId": 289
        })
    }

    fn short_json() -> serde_json::Value {
        serde_json::json!({ "installId": ID, "start": 1794500000, "ended": 1794500600, "seconds": 600, "loots": 3, "coin": 0, "zones": {}, "items": [] })
    }

    async fn pass(base: &str, file: &Path, sent: &mut BTreeSet<String>, logger: &crate::logging::Logger) -> PurchasePass {
        send_farm(&crate::sync::build_client(), base, "tok", file, sent, logger).await
    }

    #[tokio::test]
    async fn ended_sessions_go_up_once_without_the_character_and_bad_ones_are_skipped_alone() {
        let (root, file) = install("farm", &fixture("farmShare = true,"));
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeSet::new();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":2}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let request = seen.recv().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.starts_with("post /v1/forever/farm-sessions "), "{request}");
        assert!(lower.contains("x-goldcap-client: 16001/1.60.1.71309"), "{request}");
        assert!(lower.contains("authorization: bearer tok"), "{request}");
        assert!(!request.contains(GUID) && !request.contains("Alicebank"), "{request}");
        assert_eq!(
            body_of(&request),
            serde_json::json!({ "client": { "interface": 16001, "build": "1.60.1.71309" }, "sessions": [short_json(), good_json()] })
        );
        assert_eq!(sent.len(), 2);
        assert!(!sent.iter().any(|p| p.contains(GUID)));
        let log = std::fs::read_to_string(root.join("logs").join(crate::logging::LOG_FILE_NAME)).unwrap();
        assert!(log.contains("sent (2 sessions)") && !log.contains(GUID) && !log.contains("Alicebank"), "{log}");

        // Nothing changed: no request at all (nothing listens on port 9).
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete));

        // A session that changed goes again, alone.
        std::fs::write(&file, fixture("farmShare = true,").replace("loots = 42,", "loots = 43,")).unwrap();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":1}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let body = body_of(&seen.recv().unwrap());
        let mut want = good_json();
        want["loots"] = 43.into();
        assert_eq!(body["sessions"], serde_json::json!([want]));
        assert_eq!(sent.len(), 2);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn nothing_is_read_or_sent_unless_the_addon_shares() {
        let cases = [
            ("no farmShare", fixture("")),
            ("farmShare false", fixture("farmShare = false,")),
            ("farmShare 1", fixture("farmShare = 1,")),
            ("farmShare as text", fixture(r#"farmShare = "true","#)),
            ("no install id", fixture("farmShare = true,").replace(&format!(r#"id = "{ID}""#), "")),
            ("an install id the addon does not draw", fixture("farmShare = true,").replace(ID, "0123456789ABCDEF")),
            ("retail", fixture("farmShare = true,").replace(r#"interface = 16001, build = "1.60.1.71309""#, r#"interface = 120100, build = "12.1.0.69933""#)),
            ("only an open session", fixture("farmShare = true,").replace("past = {", "old = {")),
        ];
        let (root, file) = install("farm-silent", "");
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        for (what, lua) in cases {
            assert!(read_farm(&lua).unwrap().is_none(), "{what}");
            std::fs::write(&file, &lua).unwrap();
            let mut sent: BTreeSet<String> = ["old".to_string()].into();
            assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete), "{what}");
            assert!(sent.is_empty(), "{what}");
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn more_than_a_hundred_go_in_several_and_answers_mean_what_they_mean_for_loot() {
        let past: String = (1..=MAX_SESSIONS as i64 + 1)
            .map(|i| format!("{{ start = {}, ended = {}, loots = 1, coin = 0, lootPlayed = 60 }},", 1794000000 + i * 1000, 1794000060 + i * 1000))
            .collect();
        let lua = format!(r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ id = "{ID}" }}, forever = {{ farmShare = true, farm = {{ ["{GUID}"] = {{ past = {{ {past} }} }} }} }} }}"#);
        let (root, file) = install("farm-split", &lua);
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeSet::new();

        // A site without the route yet: nothing marked, no second request, the file waits.
        let (base, seen) = serve_forever(vec![answer("404 Not Found", "{}"), answer("200 OK", "{}")]);
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(seen.try_iter().count(), 1);
        assert!(sent.is_empty());

        // A refused token stops the pass.
        let (base, _seen) = serve_once(answer("401 Unauthorized", "{}"));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Unauthorized));

        // The first hundred are taken, the last one is tried again next pass.
        let (base, seen) = serve_forever(vec![answer("200 OK", "{}"), answer("500 Internal Server Error", "{}")]);
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Incomplete));
        let sizes: Vec<usize> = seen.try_iter().map(|r| body_of(&r)["sessions"].as_array().unwrap().len()).collect();
        assert_eq!(sizes, vec![MAX_SESSIONS, 1]);
        assert_eq!(sent.len(), MAX_SESSIONS);

        let (base, seen) = serve_once(answer("200 OK", "{}"));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(body_of(&seen.recv().unwrap())["sessions"][0]["start"], 1794000000 + 101 * 1000);
        assert_eq!(sent.len(), MAX_SESSIONS + 1);
        std::fs::remove_dir_all(&root).ok();
    }
}
