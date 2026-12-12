//! WoW: Forever names of what the player looted. The addon keeps, in `GoldCapDB.foreverSourceNames`
//! (shape `v = 1`), the name the game showed for each creature and each herb, vein or chest the
//! player looted, in the game's language, the instance each was looted in and those instances'
//! names and party sizes. This module sends them to `POST /v1/forever/loot-names`, so the site can
//! name what the loot counts point at. Nothing about the character goes up.
//!
//! The names go under the same conditions as the loot counts, and never while counting is turned
//! off in the addon (`GoldCapDB.forever.lootOff`). Each name and instance is remembered by a print
//! of what went up, so only new or changed ones go again.

use crate::forever::{item_id, ITEM_MAX_ID};
use crate::forever_loot::{number, print, send_printed, with_forever_db, PassportBody};
use crate::forever_runs::PurchasePass;
use crate::savedvars::{opt_exact_int, opt_string, ClientPassport};
use mlua::{Table, Value};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;

pub const ROUTE: &str = "/v1/forever/loot-names";
/// Names in one request; more go in several.
pub const MAX_NAMES: usize = 1000;
/// Instances in one request; more go in several.
pub const MAX_INSTANCES: usize = 100;
/// The longest name kept, in characters. A creature or object name is far shorter.
const MAX_NAME_CHARS: usize = 100;
/// The largest party an instance is made for: a 40-player raid.
const MAX_PARTY: i64 = 40;

/// One creature or object name on the wire.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Name {
    pub kind: &'static str,
    pub id: i64,
    pub locale: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<i64>,
}

/// One instance on the wire.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Instance {
    pub id: i64,
    pub locale: String,
    pub name: String,
    pub party: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamesStore {
    pub passport: ClientPassport,
    pub names: Vec<Name>,
    pub instances: Vec<Instance>,
}

/// `enUS`, `deDE` and the like, as the game writes its language.
fn is_locale(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 4 && b[..2].iter().all(u8::is_ascii_lowercase) && b[2..].iter().all(u8::is_ascii_uppercase)
}

/// A name the game could have shown: trimmed, not empty, not too long, no control characters.
fn clean_name(value: &Value) -> Option<String> {
    let Value::String(s) = value else { return None };
    let s = s.to_str().ok()?;
    let s = s.trim();
    let ok = !s.is_empty() && s.chars().count() <= MAX_NAME_CHARS && !s.chars().any(char::is_control);
    ok.then(|| s.to_string())
}

/// `c:<npc id>` or `o:<object id>`.
fn parse_key(key: &str) -> Option<(&'static str, i64)> {
    let (kind, id) = key.split_once(':')?;
    let kind = match kind {
        "c" => "creature",
        "o" => "object",
        _ => return None,
    };
    let id = number(id).filter(|v| (1..=ITEM_MAX_ID as u64).contains(v))?;
    Some((kind, id as i64))
}

fn table(t: &Table, key: &str) -> Option<Table> {
    match t.get::<Value>(key) {
        Ok(Value::Table(t)) => Some(t),
        _ => None,
    }
}

/// True only when the addon was told to stop counting loot.
pub(crate) fn loot_off(db: &Table) -> bool {
    table(db, "forever").is_some_and(|f| matches!(f.get::<Value>("lootOff"), Ok(Value::Boolean(true))))
}

fn read_store(db: &Table, passport: ClientPassport) -> Option<NamesStore> {
    if loot_off(db) {
        return None;
    }
    let store = table(db, "foreverSourceNames")?;
    if opt_exact_int(&store, "v") != Some(1) {
        return None;
    }
    let locale = opt_string(&store, "locale").filter(|l| is_locale(l))?;
    let at = table(&store, "at");
    let mut names = Vec::new();
    for pair in table(&store, "names")?.pairs::<Value, Value>().flatten() {
        let Value::String(key) = &pair.0 else { continue };
        let Ok(key) = key.to_str() else { continue };
        let (Some((kind, id)), Some(name)) = (parse_key(&key), clean_name(&pair.1)) else { continue };
        let instance_id = at.as_ref().and_then(|at| at.get::<Value>(&*key).ok()).and_then(|v| item_id(&v));
        names.push(Name { kind, id, locale: locale.clone(), name, instance_id });
    }
    let mut instances = Vec::new();
    if let Some(list) = table(&store, "instances") {
        for (key, value) in list.pairs::<Value, Value>().flatten() {
            let (Some(id), Value::Table(t)) = (item_id(&key), value) else { continue };
            let name = clean_name(&t.get::<Value>("n").unwrap_or(Value::Nil));
            let party = opt_exact_int(&t, "size").filter(|s| (1..=MAX_PARTY).contains(s));
            let (Some(name), Some(party)) = (name, party) else { continue };
            instances.push(Instance { id, locale: locale.clone(), name, party });
        }
    }
    if names.is_empty() && instances.is_empty() {
        return None;
    }
    // In one order, so the same file makes the same requests on every pass.
    names.sort_by(|a, b| (a.kind, a.id).cmp(&(b.kind, b.id)));
    instances.sort_by_key(|i| i.id);
    Some(NamesStore { passport, names, instances })
}

/// The names one SavedVariables file holds, or None: not a WoW: Forever file, loot counting turned
/// off, no `foreverSourceNames` or one of another version or language, or nothing in it.
pub fn read_names(lua_source: &str) -> Result<Option<NamesStore>, String> {
    with_forever_db(lua_source, read_store)
}

#[derive(Serialize)]
struct UploadBody<'a> {
    client: PassportBody<'a>,
    names: &'a [&'a Name],
    instances: &'a [&'a Instance],
}

/// Pending names and instances, as many requests as the larger list needs, each with its prints.
fn requests(passport: &ClientPassport, names: &[(&Name, String)], instances: &[(&Instance, String)]) -> Vec<(Vec<u8>, Vec<String>)> {
    let count = names.len().div_ceil(MAX_NAMES).max(instances.len().div_ceil(MAX_INSTANCES));
    (0..count)
        .map(|i| {
            let n: Vec<_> = names.iter().skip(i * MAX_NAMES).take(MAX_NAMES).collect();
            let s: Vec<_> = instances.iter().skip(i * MAX_INSTANCES).take(MAX_INSTANCES).collect();
            let body = UploadBody {
                client: PassportBody::of(passport),
                names: &n.iter().map(|(e, _)| *e).collect::<Vec<_>>(),
                instances: &s.iter().map(|(e, _)| *e).collect::<Vec<_>>(),
            };
            let prints = n.iter().map(|(_, p)| p.clone()).chain(s.iter().map(|(_, p)| p.clone())).collect();
            (serde_json::to_vec(&body).unwrap_or_default(), prints)
        })
        .collect()
}

/// One file's pass: read it, forget prints of what it no longer holds, send what is new or
/// changed. A file with nothing to send makes no request at all.
pub async fn send_names(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    file: &Path,
    sent: &mut BTreeSet<String>,
    logger: &crate::logging::Logger,
) -> PurchasePass {
    let Ok(source) = std::fs::read_to_string(file) else { return PurchasePass::Incomplete };
    let store = match read_names(&source) {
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
    let names: Vec<(&Name, String)> = store.names.iter().map(|n| (n, print(n))).collect();
    let instances: Vec<(&Instance, String)> = store.instances.iter().map(|i| (i, print(i))).collect();
    sent.retain(|p| names.iter().any(|(_, q)| q == p) || instances.iter().any(|(_, q)| q == p));
    let names: Vec<_> = names.into_iter().filter(|(_, p)| !sent.contains(p)).collect();
    let instances: Vec<_> = instances.into_iter().filter(|(_, p)| !sent.contains(p)).collect();
    let label = format!("forever loot names from {}", file.display());
    let requests = requests(&store.passport, &names, &instances);
    let (pass, taken) = send_printed(client, base, ROUTE, token, &store.passport, requests, sent, logger, &label).await;
    if taken > 0 {
        logger.info(&format!("{label}: sent ({taken} names and instances)"));
    }
    pass
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forever::tests::{answer, serve_forever, serve_once};
    use crate::forever_loot::tests::{body_of, install};

    const CLIENT: &str = r#"client = { interface = 16001, build = "1.60.1.71309", regionId = 3 }"#;

    fn fixture() -> String {
        format!(
            r#"GoldCapDB = {{ {CLIENT}, forever = {{ lootOff = false }}, foreverSourceNames = {{ v = 1, locale = "enUS",
              names = {{
                ["c:3100"] = "Elder Mottled Boar",
                ["o:1618"] = "Peacebloom",
                ["c:10508"] = "  Ras Frostwhisper ",
                ["x:5"] = "Nobody",
                ["c:0"] = "Zero",
                ["c:12x"] = "Bad id",
                ["c:7"] = "",
                ["c:8"] = 5,
                ["c:9"] = "line\nbreak",
                ["c:11"] = "{long}",
                [12] = "Numbered",
              }},
              at = {{ ["c:10508"] = 289, ["o:1618"] = -1 }},
              instances = {{ [289] = {{ n = "Scholomance", size = 5 }}, [0] = {{ n = "Zero", size = 5 }}, [300] = {{ n = "No size" }}, [301] = "Flat" }} }} }}"#,
            long = "a".repeat(MAX_NAME_CHARS + 1)
        )
    }

    fn names_json() -> serde_json::Value {
        serde_json::json!([
            { "kind": "creature", "id": 3100, "locale": "enUS", "name": "Elder Mottled Boar" },
            { "kind": "creature", "id": 10508, "locale": "enUS", "name": "Ras Frostwhisper", "instanceId": 289 },
            { "kind": "object", "id": 1618, "locale": "enUS", "name": "Peacebloom" }
        ])
    }

    async fn pass(base: &str, file: &Path, sent: &mut BTreeSet<String>, logger: &crate::logging::Logger) -> PurchasePass {
        send_names(&crate::sync::build_client(), base, "tok", file, sent, logger).await
    }

    #[tokio::test]
    async fn names_go_up_once_under_the_forever_passport_and_bad_ones_are_skipped_alone() {
        let (root, file) = install("names", &fixture());
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        let mut sent = BTreeSet::new();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":4}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let request = seen.recv().unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.starts_with("post /v1/forever/loot-names "), "{request}");
        assert!(lower.contains("x-goldcap-client: 16001/1.60.1.71309"), "{request}");
        assert!(lower.contains("authorization: bearer tok"), "{request}");
        assert_eq!(
            body_of(&request),
            serde_json::json!({
                "client": { "interface": 16001, "build": "1.60.1.71309" },
                "names": names_json(),
                "instances": [{ "id": 289, "locale": "enUS", "name": "Scholomance", "party": 5 }]
            })
        );
        assert_eq!(sent.len(), 4);

        // Nothing changed: no request at all (nothing listens on port 9).
        assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete));

        // One new name: it goes alone.
        std::fs::write(&file, fixture().replace(r#"["o:1618"] = "Peacebloom","#, r#"["o:1618"] = "Peacebloom", ["o:1617"] = "Silverleaf","#)).unwrap();
        let (base, seen) = serve_once(answer("200 OK", r#"{"stored":1}"#));
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let body = body_of(&seen.recv().unwrap());
        assert_eq!(body["names"], serde_json::json!([{ "kind": "object", "id": 1617, "locale": "enUS", "name": "Silverleaf" }]));
        assert_eq!(body["instances"], serde_json::json!([]));
        assert_eq!(sent.len(), 5);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_file_with_nothing_to_send_makes_no_request() {
        let full = fixture();
        let cases = [
            ("loot counting turned off", full.replace("lootOff = false", "lootOff = true")),
            ("another version", full.replace("v = 1,", "v = 2,")),
            ("no locale", full.replace(r#"locale = "enUS","#, "")),
            ("a locale the game does not write", full.replace("enUS", "english")),
            ("retail", full.replace(r#"interface = 16001, build = "1.60.1.71309""#, r#"interface = 120100, build = "12.1.0.69933""#)),
            ("no store", format!("GoldCapDB = {{ {CLIENT} }}")),
            ("the addon's item names, another table", full.replace("foreverSourceNames", "foreverNames")),
            ("only bad entries", format!(r#"GoldCapDB = {{ {CLIENT}, foreverSourceNames = {{ v = 1, locale = "enUS", names = {{ ["x:1"] = "A" }}, instances = {{ [0] = {{ n = "B", size = 5 }} }} }} }}"#)),
        ];
        let (root, file) = install("names-silent", "");
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();
        for (what, lua) in cases {
            assert!(read_names(&lua).unwrap().is_none(), "{what}");
            std::fs::write(&file, &lua).unwrap();
            let mut sent: BTreeSet<String> = ["old".to_string()].into();
            assert!(matches!(pass("http://127.0.0.1:9", &file, &mut sent, &logger).await, PurchasePass::Complete), "{what}");
            assert!(sent.is_empty(), "{what}");
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn more_than_a_request_holds_goes_in_several_and_a_missing_route_marks_nothing() {
        let names: String = (1..=MAX_NAMES + 1).map(|i| format!(r#"["c:{i}"] = "Boar {i}","#)).collect();
        let instances: String = (1..=MAX_INSTANCES + 1).map(|i| format!(r#"[{i}] = {{ n = "Dungeon {i}", size = 5 }},"#)).collect();
        let lua = format!(r#"GoldCapDB = {{ {CLIENT}, foreverSourceNames = {{ v = 1, locale = "deDE", names = {{ {names} }}, instances = {{ {instances} }} }} }}"#);
        let (root, file) = install("names-split", &lua);
        let logger = crate::logging::Logger::new(&root.join("logs")).unwrap();

        // A site without the route yet: the first request comes back 404, nothing is marked, no
        // second request is made, and the pass is complete so the file waits for its next change.
        let mut sent = BTreeSet::new();
        let (base, seen) = serve_forever(vec![answer("404 Not Found", "{}"), answer("200 OK", "{}")]);
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        assert_eq!(seen.try_iter().count(), 1);
        assert!(sent.is_empty());

        let (base, seen) = serve_forever(vec![answer("200 OK", "{}"), answer("200 OK", "{}")]);
        assert!(matches!(pass(&base, &file, &mut sent, &logger).await, PurchasePass::Complete));
        let bodies: Vec<serde_json::Value> = seen.try_iter().map(|r| body_of(&r)).collect();
        let sizes: Vec<(usize, usize)> = bodies.iter().map(|b| (b["names"].as_array().unwrap().len(), b["instances"].as_array().unwrap().len())).collect();
        assert_eq!(sizes, vec![(MAX_NAMES, MAX_INSTANCES), (1, 1)]);
        assert_eq!(sent.len(), MAX_NAMES + MAX_INSTANCES + 2);
        std::fs::remove_dir_all(&root).ok();
    }
}
