//! WoW: Forever farm sessions. The addon keeps, per character in `GoldCapDB.forever.farm`, the
//! farm sessions that ended (`past`) and the one still open (`cur`): when, how long, how much was
//! looted and where. This module sends them to `POST /v1/forever/farm-sessions`, so the site can show
//! the player their own farms and everyone what a farm earns.
//!
//! Only while the addon shares them: `GoldCapDB.forever.farmShare` must be `true`. The addon sets it
//! once it has told the player in chat, and the player turns it off in the addon's Settings or with
//! `/gc loot off`; anything but `true` leaves the file's farm sessions unread. They go under the random id the addon drew
//! for the install (`GoldCapDB.foreverLoot.id`); the character a session belongs to is neither sent
//! nor written down anywhere. The addon closes an open session only at the next login, and the game
//! writes the file only at a logout or a reload, so the open one goes as it stands, ended at its last
//! loot: the site keeps a session by install and start, and the closed one replaces it. Each session
//! is remembered by a print of what went up, so only new or changed ones go again.

use crate::forever::{item_id, ITEM_MAX_ID};
use crate::forever_loot::{install_id, print, send_printed, with_forever_db, PassportBody};
use crate::forever_runs::PurchasePass;
use crate::savedvars::{opt_exact_int, opt_string, ClientPassport};
use mlua::{Table, Value};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub const ROUTE: &str = "/v1/forever/farm-sessions";
/// Sessions in one request; more go in several. The site takes a body of 1 MiB, and a session with
/// every point and item it may hold is about 32 KB.
pub const MAX_SESSIONS: usize = 25;
/// Points of one session, the most looted kept; the site takes no more.
const MAX_POINTS: usize = 400;
/// Times, seconds, counts and copper: exact in JSON and in JavaScript.
const MAX_NUMBER: i64 = 999_999_999_999_999;
const MAX_LEVEL: i64 = 255;
const MAX_PARTY: i64 = 40;
/// The site takes no more: 300, and what a race, a tool and an enchant add.
const MAX_SKILL: i64 = 500;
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

/// Corpses, skins, and herbs, veins or chests looted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Kinds {
    pub mob: i64,
    pub skin: i64,
    pub node: i64,
}

/// What the player can gather with, only the professions they know.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Skills {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mining: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub herbalism: Option<i64>,
}

/// Loots at one spot of a zone's map: `x` and `y` in percent from its top left, to half a percent.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Point {
    pub map: i64,
    pub x: f64,
    pub y: f64,
    pub kind: &'static str,
    pub id: i64,
    pub n: i64,
}

/// One session on the wire.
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
    pub skills: Option<Skills>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub party: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Kinds>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<Point>,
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

/// `k = { m, s, n }`: one left out is none looted.
fn kinds(t: &Table) -> Option<Kinds> {
    let k = table(t, "k")?;
    let of = |key: &str| match k.get::<Value>(key) {
        Ok(Value::Nil) => Some(0),
        Ok(v) => count_of(&v),
        Err(_) => None,
    };
    Some(Kinds { mob: of("m")?, skin: of("s")?, node: of("n")? })
}

/// `sk = { mining, herbalism }`; None when it says neither.
fn skills(t: &Table) -> Option<Skills> {
    let sk = table(t, "sk")?;
    let of = |key: &str| opt_exact_int(&sk, key).filter(|n| (1..=MAX_SKILL).contains(n));
    let skills = Skills { mining: of("mining"), herbalism: of("herbalism") };
    (skills.mining.is_some() || skills.herbalism.is_some()).then_some(skills)
}

/// `["<map>:<x>:<y>:<m|s|n>:<id>"] = loots`, x and y in half percents; a bad entry is left out alone.
/// The most looted first, then in one order.
fn points(t: &Table) -> Vec<Point> {
    let Some(pts) = table(t, "pts") else { return Vec::new() };
    let mut out: Vec<Point> = pts
        .pairs::<Value, Value>()
        .flatten()
        .filter_map(|(k, v)| {
            let Value::String(key) = k else { return None };
            let key = key.to_str().ok()?.to_string();
            let mut parts = key.split(':');
            let mut number = |range: std::ops::RangeInclusive<i64>| parts.next()?.parse::<i64>().ok().filter(|n| range.contains(n));
            let (map, x, y) = (number(1..=ITEM_MAX_ID)?, number(0..=200)?, number(0..=200)?);
            let kind = match parts.next()? {
                "m" => "mob",
                "s" => "skin",
                "n" => "node",
                _ => return None,
            };
            let id = parts.next()?.parse::<i64>().ok().filter(|n| (1..=ITEM_MAX_ID).contains(n))?;
            let n = count_of(&v).filter(|n| *n > 0)?;
            parts.next().is_none().then_some(Point { map, x: x as f64 / 2.0, y: y as f64 / 2.0, kind, id, n })
        })
        .collect();
    out.sort_by(|a, b| {
        (b.n, a.map, a.kind, a.id).cmp(&(a.n, b.map, b.kind, b.id)).then(a.x.total_cmp(&b.x)).then(a.y.total_cmp(&b.y))
    });
    out.truncate(MAX_POINTS);
    out
}

/// One session, or None when one of its own numbers is missing or wrong. A bad optional field is
/// left out alone. An open one (`end_key` is its last loot) counts as ended there.
fn session(t: &Table, install_id: &str, end_key: &str) -> Option<Session> {
    let start = count(t, "start").filter(|s| *s > 0)?;
    let ended = count(t, end_key).filter(|e| *e >= start)?;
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
        skills: skills(t),
        party: opt_exact_int(t, "party").filter(|p| (1..=MAX_PARTY).contains(p)),
        instance_id: opt_exact_int(t, "inst").filter(|i| (1..=ITEM_MAX_ID).contains(i)),
        kinds: kinds(t),
        points: points(t),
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
        if let Some(open) = table(&character, "cur") {
            sessions.extend(session(&open, &install_id, "lastLoot"));
        }
        let Some(past) = table(&character, "past") else { continue };
        for (_, entry) in past.pairs::<Value, Value>().flatten() {
            if let Value::Table(t) = entry {
                sessions.extend(session(&t, &install_id, "ended"));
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

/// The farm sessions one SavedVariables file holds, or None: not a WoW: Forever file, sharing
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
        lvl = 18, class = "MAGE", sk = { mining = 155, herbalism = 0, skinning = 3 }, party = 1, inst = 289,
        k = { m = 30, s = 12 },
        pts = { ["1421:87:40:m:3098"] = 7, ["1421:87:40:s:3098"] = 9, ["1422:0:200:n:1617"] = 1, ["1421:201:0:m:1"] = 1, ["1421:1:1:x:1"] = 1,
          ["1421:1:1:m:1:2"] = 1, ["1421:1:1:m"] = 1, ["1421:1.5:1:m:1"] = 1, ["1421:1:1:m:2"] = 0, [5] = 1 } }"#;

    fn fixture(share: &str) -> String {
        format!(
            r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ v = 1, id = "{ID}" }}, forever = {{ {share} lootOff = true,
              farm = {{ ["{GUID}"] = {{ name = "Alicebank", cur = {{ start = 1794700000, loots = 1, coin = 1, lootPlayed = 1 }},
                past = {{
                  {GOOD},
                  {{ start = 1794500000, ended = 1794500600, loots = 3, coin = 0, lootPlayed = 600, lvl = 0, class = "mage", sk = {{ mining = 501, herbalism = "80" }}, party = 0 }},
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
            "level": 18, "class": "MAGE", "skills": { "mining": 155 }, "party": 1, "instanceId": 289,
            "kinds": { "mob": 30, "skin": 12, "node": 0 },
            "points": [
                { "map": 1421, "x": 43.5, "y": 20.0, "kind": "skin", "id": 3098, "n": 9 },
                { "map": 1421, "x": 43.5, "y": 20.0, "kind": "mob", "id": 3098, "n": 7 },
                { "map": 1422, "x": 0.0, "y": 100.0, "kind": "node", "id": 1617, "n": 1 }
            ]
        })
    }

    fn short_json() -> serde_json::Value {
        serde_json::json!({ "installId": ID, "start": 1794500000, "ended": 1794500600, "seconds": 600, "loots": 3, "coin": 0, "zones": {}, "items": [] })
    }

    async fn pass(base: &str, file: &Path, sent: &mut BTreeSet<String>, logger: &crate::logging::Logger) -> PurchasePass {
        send_farm(&crate::sync::build_client(), base, "tok", file, sent, logger).await
    }

    #[tokio::test]
    async fn sessions_go_up_once_without_the_character_and_bad_ones_are_skipped_alone() {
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
    async fn a_session_cut_by_a_logout_goes_up_as_it_stands_and_again_once_the_addon_closes_it() {
        let lua = |farm: &str| format!(r#"GoldCapDB = {{ {CLIENT}, foreverLoot = {{ id = "{ID}" }}, forever = {{ farmShare = true, farm = {{ ["{GUID}"] = {{ {farm} }} }} }} }}"#);
        let body = "start = 1794600000, lastLoot = 1794601800, loots = 90, coin = 500, lootPlayed = 1750, zones = { [1421] = 1750 }, items = {}, k = { m = 90 }";
        let (root, file) = install("farm-open", &lua(&format!("cur = {{ {body}, played = 1800, pz = {{ [1421] = 50 }} }}, past = {{}}")));
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeSet::new();
        let (base, seen) = serve_once(answer("200 OK", "{}"));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let open = body_of(&seen.recv().unwrap())["sessions"].clone();
        assert_eq!(open[0]["ended"], 1794601800, "ended at its last loot");
        assert_eq!(open[0]["seconds"], 1750);

        // The player farmed on: the same session, longer, goes again.
        std::fs::write(&file, lua(&format!("cur = {{ {} }}", body.replace("1794601800", "1794602700").replace("loots = 90", "loots = 130")))).unwrap();
        let (base, seen) = serve_once(answer("200 OK", "{}"));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let longer = body_of(&seen.recv().unwrap())["sessions"].clone();
        assert_eq!((&longer[0]["start"], &longer[0]["ended"]), (&open[0]["start"], &serde_json::json!(1794602700)));

        // Closed as it last stood: nothing new to say (nothing listens on port 9).
        std::fs::write(&file, lua(&format!("past = {{ {{ {}, ended = 1794602700 }} }}", body.replace("1794601800", "1794602700").replace("loots = 90", "loots = 130")))).unwrap();
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(sent.len(), 1);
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
            ("an open session with no last loot alone", fixture("farmShare = true,").replace("past = {", "old = {")),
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

        // The first request is taken, the last session is tried again next pass.
        let (base, seen) = serve_forever(vec![answer("200 OK", "{}"), answer("500 Internal Server Error", "{}")]);
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Incomplete));
        let sizes: Vec<usize> = seen.try_iter().map(|r| body_of(&r)["sessions"].as_array().unwrap().len()).collect();
        assert_eq!(sizes, vec![MAX_SESSIONS, 1]);
        assert_eq!(sent.len(), MAX_SESSIONS);

        let (base, seen) = serve_once(answer("200 OK", "{}"));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(body_of(&seen.recv().unwrap())["sessions"][0]["start"], 1794000000 + (MAX_SESSIONS as i64 + 1) * 1000);
        assert_eq!(sent.len(), MAX_SESSIONS + 1);
        std::fs::remove_dir_all(&root).ok();
    }
}
