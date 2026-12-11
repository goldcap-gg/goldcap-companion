//! The addon's sniper settings as the player has them now (`GoldCapDB.settings.sniper` in the
//! install's newest WoW: Forever save), and which stop-list items the addon already showed, sent to
//! goldcap.gg so the settings it suggests start from them. Sent only after the suggested settings
//! answered 200 this tick (`forever_advice::refresh`), and only when they changed since last sent.

use crate::forever_advice::{setting, SETTINGS};
use mlua::{Lua, LuaOptions, StdLib, Table, Value};
use serde_json::{json, Map, Number};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// At most this many shown stop-list items go up: far more than any stop list holds.
const MAX_SHOWN: usize = 5000;

/// The five settings and the shown stop-list items (item id → the listing time it overrides).
#[derive(Debug, Clone, PartialEq)]
pub struct Current {
    pub settings: Vec<(&'static str, Number)>,
    pub shown: BTreeMap<i64, i64>,
}

fn json_of(v: &Value) -> serde_json::Value {
    match v {
        Value::Integer(i) => json!(i),
        Value::Number(n) => json!(n),
        Value::String(s) => json!(s.to_string_lossy()),
        _ => serde_json::Value::Null,
    }
}

fn positive(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) if *i > 0 => Some(*i),
        Value::Number(n) if n.fract() == 0.0 && *n >= 1.0 && *n < 1e15 => Some(*n as i64),
        _ => None,
    }
}

/// The addon keeps no minimum profit the player never changed: it uses its built-in 20 copper.
const DEFAULT_MIN_PROFIT_COPPER: i64 = 20;

/// A setting as the addon may hold it: the site never suggests 2-hour posts (1), but the addon allows them.
fn held(key: &str, v: Value) -> Option<Number> {
    let v = match v {
        Value::Nil if key.ends_with("MinimumProfitCopper") => Value::Integer(DEFAULT_MIN_PROFIT_COPPER),
        v => v,
    };
    let v = json_of(&v);
    setting(key, &v).or_else(|| (key == "postDuration" && v.as_f64() == Some(1.0)).then(|| Number::from(1)))
}

/// What a save holds, or None: no sniper settings, or one of the five missing or out of range
/// (an unset minimum profit is the addon's default).
pub fn read(source: &str) -> Option<Current> {
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).ok()?;
    lua.load(source).exec().ok()?;
    let db: Table = lua.globals().get("GoldCapDB").ok()?;
    let sniper: Table = db.get::<Table>("settings").ok()?.get("sniper").ok()?;
    let settings = SETTINGS
        .into_iter()
        .map(|k| Some((k, held(k, sniper.get(k).ok()?)?)))
        .collect::<Option<Vec<_>>>()?;
    let mut shown = BTreeMap::new();
    if let Ok(t) = sniper.get::<Table>("stopListShown") {
        for (k, v) in t.pairs::<Value, Value>().flatten() {
            // The addon may key an item by its id or by the id's text.
            let item = match &k {
                Value::String(s) => s.to_str().ok().and_then(|s| s.parse().ok()).map(Value::Integer),
                _ => Some(k),
            };
            if let (Some(item), Some(at)) = (item.as_ref().and_then(crate::forever::item_id), positive(&v)) {
                shown.insert(item, at);
            }
        }
    }
    let over = shown.len().saturating_sub(MAX_SHOWN);
    shown = shown.into_iter().skip(over).collect();
    Some(Current { settings, shown })
}

/// What the install's newest save holds.
pub fn newest(files: &[PathBuf]) -> Option<Current> {
    let file = files.iter().max_by_key(|f| crate::forever::file_stamp(f))?;
    read(&std::fs::read_to_string(file).ok()?)
}

pub fn body(region: &str, current: &Current) -> String {
    let settings: Map<String, serde_json::Value> = current.settings.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
    let shown: Map<String, serde_json::Value> = current.shown.iter().map(|(i, t)| (i.to_string(), json!(t))).collect();
    json!({ "v": 1, "region": region, "settings": settings, "stopListShown": shown }).to_string()
}

/// Install dir → (token print, the body last taken by the site).
fn sent() -> &'static Mutex<HashMap<String, (String, String)>> {
    static SENT: OnceLock<Mutex<HashMap<String, (String, String)>>> = OnceLock::new();
    SENT.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Forgets what was sent: the account was unpaired.
pub fn forget_all() {
    sent().lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// Sends the install's current settings when they changed since the site last took them. A 400
/// counts as taken too, so the same body is not sent again every tick; anything else is tried
/// again on the next tick.
pub async fn send(
    client: &reqwest::Client,
    base: &str,
    install: &str,
    token: &str,
    region: &str,
    files: &[PathBuf],
    logger: &crate::logging::Logger,
) {
    let Some(current) = newest(files) else { return };
    let body = body(region, &current);
    let print = crate::forever::token_print(token);
    let mark = (print, body);
    if sent().lock().unwrap_or_else(|p| p.into_inner()).get(install) == Some(&mark) {
        return;
    }
    let resp = client
        .post(format!("{base}/v1/companion/settings"))
        .bearer_auth(token)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(mark.1.clone())
        .timeout(crate::sync::CLIENT_TIMEOUT)
        .send()
        .await;
    let code = match resp {
        Ok(r) => r.status().as_u16(),
        Err(e) => {
            logger.error(&format!("sniper settings not sent: {}", crate::sync::describe_err(&e, crate::sync::CLIENT_TIMEOUT)));
            return;
        }
    };
    match code {
        200 => logger.info("sniper settings sent"),
        400 => logger.error("sniper settings refused (400)"),
        _ => {
            logger.error(&format!("sniper settings not sent: status {code}"));
            return;
        }
    }
    sent().lock().unwrap_or_else(|p| p.into_inner()).insert(install.to_string(), mark);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::forever::tests::{answer, serve_forever};

    pub(crate) fn fixture() -> String {
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/GoldCap-forever-sniper.lua")).unwrap()
    }

    fn logger(label: &str) -> crate::logging::Logger {
        let dir = std::env::temp_dir().join(format!("goldcap-settings-{label}-{}", std::process::id()));
        crate::logging::Logger::new(&dir).unwrap()
    }

    fn save(label: &str, lua: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("goldcap-settings-save-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("GoldCap.lua");
        std::fs::write(&file, lua).unwrap();
        file
    }

    #[test]
    fn the_five_settings_and_the_shown_items_read_from_a_save() {
        let c = read(&fixture()).unwrap();
        assert_eq!(
            c.settings,
            vec![
                ("foreverMinimumProfitCopper", Number::from(20)),
                ("foreverCommodityMinimumProfitCopper", Number::from(20)),
                ("maxCapitalShare", Number::from_f64(0.05).unwrap()),
                ("maxQuantity", Number::from(200)),
                ("postDuration", Number::from(3)),
            ],
            "an unset minimum profit is the addon's 20 copper"
        );
        assert_eq!(c.shown, BTreeMap::from([(2589, 1795990000), (9765, 1795980000)]), "a bad entry is dropped alone");
        assert_eq!(
            body("eu", &c),
            r#"{"region":"eu","settings":{"foreverCommodityMinimumProfitCopper":20,"foreverMinimumProfitCopper":20,"maxCapitalShare":0.05,"maxQuantity":200,"postDuration":3},"stopListShown":{"2589":1795990000,"9765":1795980000},"v":1}"#
        );
    }

    #[test]
    fn a_changed_minimum_profit_and_2_hour_posts_are_read_as_held() {
        let f = fixture().replace("[\"maxCapitalShare\"]", "[\"foreverMinimumProfitCopper\"] = 5000,\n[\"foreverCommodityMinimumProfitCopper\"] = 1500,\n[\"maxCapitalShare\"]");
        let c = read(&f.replace("[\"postDuration\"] = 3,", "[\"postDuration\"] = 1,")).unwrap();
        assert_eq!(c.settings[..2], [("foreverMinimumProfitCopper", Number::from(5000)), ("foreverCommodityMinimumProfitCopper", Number::from(1500))]);
        assert_eq!(c.settings[4], ("postDuration", Number::from(1)));
        assert!(body("eu", &c).contains(r#""postDuration":1"#));
    }

    #[test]
    fn without_all_five_settings_nothing_is_read() {
        let f = fixture();
        assert!(read(&f.replace("[\"maxQuantity\"] = 200,", "")).is_none());
        assert!(read(&f.replace("[\"postDuration\"] = 3,", "[\"postDuration\"] = 4,")).is_none());
        assert!(read(&f.replace("[\"maxCapitalShare\"]", "[\"foreverMinimumProfitCopper\"] = -1,\n[\"maxCapitalShare\"]")).is_none());
        assert!(read(include_str!("../tests/fixtures/GoldCap-forever.lua")).is_none(), "no sniper settings");
        assert!(read("GoldCapDB = { settings = {} }").is_none());
        assert!(read("not lua").is_none());
        let none_shown = read(&f.replace("stopListShown", "other")).unwrap();
        assert!(none_shown.shown.is_empty());
    }

    #[tokio::test]
    async fn sent_once_until_it_changes_and_again_after_a_failure() {
        let install = "test-settings-send";
        let log = logger("send");
        let file = save("send", &fixture());
        let client = crate::sync::build_client();
        let (base, seen) = serve_forever(vec![
            answer("503 Service Unavailable", "{}"),
            answer("200 OK", r#"{"stored":true}"#),
            answer("200 OK", r#"{"stored":true}"#),
        ]);
        let files = [file.clone()];
        send(&client, &base, install, "tok", "eu", &files, &log).await;
        send(&client, &base, install, "tok", "eu", &files, &log).await;
        send(&client, &base, install, "tok", "eu", &files, &log).await;
        std::fs::write(&file, fixture().replace("[\"maxQuantity\"] = 200", "[\"maxQuantity\"] = 300")).unwrap();
        send(&client, &base, install, "tok", "eu", &files, &log).await;
        let asked: Vec<String> = seen.try_iter().collect();
        assert_eq!(asked.len(), 3, "{asked:?}");
        assert!(asked[0].starts_with("POST /v1/companion/settings "));
        assert!(asked[0].to_ascii_lowercase().contains("authorization: bearer tok"));
        assert!(asked[2].contains(r#""maxQuantity":300"#));
    }
}
