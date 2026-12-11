//! What goldcap.gg advises a WoW: Forever account, for the addon: the items to stop listing
//! (`stopList`) and the sniper settings suggested per market (`suggestedSettings`), in each Forever
//! install's `AppData.lua` (`render`). Only some accounts have them: for the rest the site answers
//! 403 and no key is written, so their file stays as it was.
//!
//! Asked on every sync tick while paired, with the install's own region (its market's). A 429, a
//! 5xx, no answer or an unreadable one keeps the last good value for up to 24 hours; 401, 403 or
//! any other refusal forgets it. Kept in memory per install under the token and region it came with.

use crate::luafile::escape_lua_string;
use serde_json::{Number, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

/// How long a last good value outlives failed asks.
pub const KEEP_SECS: i64 = 24 * 3600;

/// The sniper settings the site suggests and the addon reports, in the order they are written.
pub const SETTINGS: [&str; 5] = [
    "foreverMinimumProfitCopper",
    "foreverCommodityMinimumProfitCopper",
    "maxCapitalShare",
    "maxQuantity",
    "postDuration",
];

const REASONS: [&str; 6] = [
    "raise_floor_losses",
    "lower_floor_fast_market",
    "wallet_band",
    "duration_24h",
    "duration_8h",
    "quantity_cap",
];

const REGIONS: [&str; 5] = ["eu", "us", "kr", "tw", "cn"];

/// The region of a Forever market slug (`us-x-horde`), when it is one the site serves.
pub fn market_region(slug: &str) -> Option<&'static str> {
    let first = slug.split('-').next()?;
    REGIONS.into_iter().find(|r| *r == first)
}

/// One item to stop listing.
#[derive(Debug, Clone, PartialEq)]
pub struct StopItem {
    pub item_id: i64,
    pub reason: &'static str,
    pub copper: i64,
    pub lots: i64,
    pub listed_at: i64,
}

/// The settings suggested for one market, and why.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profile {
    pub settings: Vec<(&'static str, Number)>,
    pub why: Vec<(&'static str, &'static str)>,
}

/// One answer: its time and what it holds per market (`<server id>|<faction>`, as `6938|Horde`).
#[derive(Debug, Clone, PartialEq)]
pub struct Advice<T> {
    pub at: i64,
    pub markets: BTreeMap<String, T>,
}

pub type StopList = Advice<Vec<StopItem>>;
pub type Suggested = Advice<Profile>;

/// What `AppData.lua` carries for one install.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Kept {
    pub stop_list: Option<StopList>,
    pub suggested: Option<Suggested>,
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e15).map(|f| f as i64))
}

/// A setting's value when it is one the addon accepts.
pub fn setting(key: &str, v: &Value) -> Option<Number> {
    match key {
        "foreverMinimumProfitCopper" | "foreverCommodityMinimumProfitCopper" => int(v).filter(|n| *n >= 0).map(Number::from),
        "maxQuantity" => int(v).filter(|n| (1..=5000).contains(n)).map(Number::from),
        "postDuration" => int(v).filter(|n| *n == 2 || *n == 3).map(Number::from),
        "maxCapitalShare" => v.as_f64().filter(|f| (0.01..=0.20).contains(f)).and_then(Number::from_f64),
        _ => None,
    }
}

fn is_market_key(key: &str) -> bool {
    let Some((realm, faction)) = key.split_once('|') else { return false };
    !realm.trim().is_empty()
        && key.len() <= 128
        && !key.chars().any(char::is_control)
        && matches!(faction, "Alliance" | "Horde")
}

fn stop_item(v: &Value) -> Option<StopItem> {
    let positive = |k: &str| int(&v[k]).filter(|n| *n > 0);
    Some(StopItem {
        item_id: positive("i").filter(|i| *i <= crate::forever::ITEM_MAX_ID)?,
        reason: ["losing", "stuck"].into_iter().find(|r| v["r"].as_str() == Some(*r))?,
        copper: int(&v["g"]).filter(|g| *g >= 0)?,
        lots: positive("n")?,
        listed_at: positive("t")?,
    })
}

fn stop_items(v: &Value) -> Option<Vec<StopItem>> {
    let items: Vec<StopItem> = v.as_array()?.iter().filter_map(stop_item).collect();
    (!items.is_empty()).then_some(items)
}

fn profile(v: &Value) -> Option<Profile> {
    let p = Profile {
        settings: SETTINGS.into_iter().filter_map(|k| Some((k, setting(k, v["settings"].get(k)?)?))).collect(),
        why: SETTINGS
            .into_iter()
            .filter_map(|k| {
                let code = v["why"].get(k)?.as_str()?;
                Some((k, REASONS.into_iter().find(|r| *r == code)?))
            })
            .collect(),
    };
    (p != Profile::default()).then_some(p)
}

/// A 200 answer: refused whole when it is not version 1 with a time and markets; a market key,
/// item, setting or reason that does not read is dropped alone, and so is a market left empty.
pub fn parse<T>(body: &str, market: fn(&Value) -> Option<T>) -> Result<Advice<T>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("not JSON ({e})"))?;
    if v["v"].as_i64() != Some(1) {
        return Err(format!("version {}", v["v"]));
    }
    let at = int(&v["generatedAt"]).filter(|t| *t > 0).ok_or("no generatedAt")?;
    let markets = v["markets"]
        .as_object()
        .ok_or("no markets")?
        .iter()
        .filter(|(k, _)| is_market_key(k))
        .filter_map(|(k, m)| Some((k.clone(), market(m)?)))
        .collect();
    Ok(Advice { at, markets })
}

pub fn parse_stop_list(body: &str) -> Result<StopList, String> {
    parse(body, stop_items)
}

pub fn parse_suggested(body: &str) -> Result<Suggested, String> {
    parse(body, profile)
}

struct Held {
    /// `forever::token_print` of the token, and the region, it was asked with.
    token: String,
    region: &'static str,
    stop_list: Option<(i64, StopList)>,
    suggested: Option<(i64, Suggested)>,
}

fn store() -> &'static Mutex<HashMap<String, Held>> {
    static HELD: OnceLock<Mutex<HashMap<String, Held>>> = OnceLock::new();
    HELD.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Forgets every install's advice: the account was unpaired.
pub fn forget_all() {
    store().lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// What to write for `install` under `token` at `now`: nothing unpaired, under another pairing,
/// or past 24 hours since the last good answer.
pub fn kept(install: &str, token: &str, now: i64) -> Kept {
    let print = crate::forever::token_print(token);
    let fresh = |at: i64| now.saturating_sub(at) <= KEEP_SECS;
    store()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(install)
        .filter(|h| !token.is_empty() && h.token == print)
        .map(|h| Kept {
            stop_list: h.stop_list.as_ref().filter(|(at, _)| fresh(*at)).map(|(_, s)| s.clone()),
            suggested: h.suggested.as_ref().filter(|(at, _)| fresh(*at)).map(|(_, s)| s.clone()),
        })
        .unwrap_or_default()
}

enum Answer<T> {
    Good(T),
    /// Refused: forget the last value.
    Gone,
    /// Unanswered for now: keep the last value.
    Failed,
}

async fn ask<T>(
    client: &reqwest::Client,
    url: String,
    region: &str,
    token: &str,
    parse: fn(&str) -> Result<Advice<T>, String>,
    logger: &crate::logging::Logger,
) -> Answer<Advice<T>> {
    let request = client.get(&url).query(&[("region", region)]).bearer_auth(token);
    match crate::region::fetch_capped(request, crate::sync::CLIENT_TIMEOUT, None).await {
        Ok(crate::region::Fetched::Fresh { body, .. }) => match parse(&body) {
            Ok(a) => Answer::Good(a),
            Err(e) => {
                logger.error(&format!("{url}: unreadable answer ({e})"));
                Answer::Failed
            }
        },
        Ok(crate::region::Fetched::NotModified) => Answer::Failed,
        Err(e) => {
            // `fetch_capped` names any answer but 200 and 304 as "unexpected status <code>".
            let code = e.strip_prefix("unexpected status ").and_then(|c| c.parse::<u16>().ok());
            match code {
                Some(c) if c != 429 && c < 500 => {
                    if c != 403 {
                        logger.error(&format!("{url}: status {c}"));
                    }
                    Answer::Gone
                }
                _ => {
                    logger.error(&format!("{url} failed: {e}; the last answer is kept"));
                    Answer::Failed
                }
            }
        }
    }
}

fn settle<T>(previous: Option<(i64, Advice<T>)>, answer: Answer<Advice<T>>, now: i64) -> Option<(i64, Advice<T>)> {
    match answer {
        Answer::Good(a) => Some((now, a)),
        Answer::Gone => None,
        Answer::Failed => previous.filter(|(at, _)| now.saturating_sub(*at) <= KEEP_SECS),
    }
}

/// One install's ask of both lists. Returns whether the suggested settings answered 200 this
/// time: only then may the addon's own settings go up (`forever_settings`).
pub async fn refresh(
    client: &reqwest::Client,
    base: &str,
    install: &str,
    token: &str,
    region: Option<&'static str>,
    now: i64,
    logger: &crate::logging::Logger,
) -> bool {
    let print = crate::forever::token_print(token);
    let previous = store().lock().unwrap_or_else(|p| p.into_inner()).remove(install);
    let (Some(region), false) = (region, token.is_empty()) else { return false };
    let previous = previous.filter(|h| h.token == print && h.region == region);
    let (stop_before, suggested_before) = previous.map_or((None, None), |h| (h.stop_list, h.suggested));
    let stop = ask(client, format!("{base}/v1/companion/stoplist"), region, token, parse_stop_list, logger).await;
    let suggested = ask(client, format!("{base}/v1/companion/profile"), region, token, parse_suggested, logger).await;
    let answered = matches!(suggested, Answer::Good(_));
    let held = Held {
        token: print,
        region,
        stop_list: settle(stop_before, stop, now),
        suggested: settle(suggested_before, suggested, now),
    };
    if held.stop_list.is_some() || held.suggested.is_some() {
        store().lock().unwrap_or_else(|p| p.into_inner()).insert(install.to_string(), held);
    }
    answered
}

fn table(items: Vec<String>) -> String {
    if items.is_empty() {
        "{}".to_string()
    } else {
        format!("{{ {} }}", items.join(", "))
    }
}

fn render_one<T>(name: &str, advice: Option<&Advice<T>>, market: impl Fn(&T) -> String) -> Option<String> {
    let a = advice.filter(|a| !a.markets.is_empty())?;
    let markets = a.markets.iter().map(|(k, m)| format!("['{}'] = {}", escape_lua_string(k), market(m))).collect();
    Some(format!("{name} = {{ v = 1, at = {}, markets = {} }}", a.at, table(markets)))
}

/// `stopList = { v = 1, at = …, markets = { ['6938|Horde'] = { { i = …, r = '…', g = …, n = …, t = … } } } }`
/// and `suggestedSettings = { v = 1, at = …, markets = { ['6938|Horde'] = { settings = { … }, why = { … } } } }`,
/// each only while it holds a market.
pub fn render(kept: &Kept) -> Vec<String> {
    let stop = render_one("stopList", kept.stop_list.as_ref(), |items| {
        table(
            items
                .iter()
                .map(|s| format!("{{ i = {}, r = '{}', g = {}, n = {}, t = {} }}", s.item_id, s.reason, s.copper, s.lots, s.listed_at))
                .collect(),
        )
    });
    let suggested = render_one("suggestedSettings", kept.suggested.as_ref(), |p| {
        let settings = p.settings.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        let why = p.why.iter().map(|(k, r)| format!("{k} = '{r}'")).collect();
        format!("{{ settings = {}, why = {} }}", table(settings), table(why))
    });
    stop.into_iter().chain(suggested).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::forever::tests::{answer, serve_forever};

    pub(crate) const STOP_LIST: &str = r#"{"v":1,"generatedAt":1796000000,"markets":{
        "6938|Horde":[{"i":2589,"r":"losing","g":4500,"n":3,"t":1795990000}],
        "6938|Alliance":[{"i":9765,"r":"stuck","g":120,"n":1,"t":1795980000},{"i":4461,"r":"losing","g":0,"n":2,"t":1795970000}]}}"#;

    pub(crate) const PROFILE: &str = r#"{"v":1,"generatedAt":1796000100,"markets":{
        "6938|Horde":{"settings":{"foreverMinimumProfitCopper":5000,"foreverCommodityMinimumProfitCopper":2000,"maxCapitalShare":0.05,"maxQuantity":200,"postDuration":3},
                         "why":{"foreverMinimumProfitCopper":"raise_floor_losses","postDuration":"duration_24h"}},
        "6938|Alliance":{"settings":{"maxQuantity":40},"why":{}}}}"#;

    fn logger(label: &str) -> crate::logging::Logger {
        let dir = std::env::temp_dir().join(format!("goldcap-advice-{label}-{}", std::process::id()));
        crate::logging::Logger::new(&dir).unwrap()
    }

    #[test]
    fn the_region_is_the_markets_own() {
        assert_eq!(market_region("us-x-horde"), Some("us"));
        assert_eq!(market_region("cn-x-horde"), Some("cn"));
        assert_eq!(market_region("beta-x-horde"), None);
        assert_eq!(market_region(""), None);
    }

    #[test]
    fn both_lists_read_for_two_markets() {
        let stop = parse_stop_list(STOP_LIST).unwrap();
        assert_eq!(stop.at, 1796000000);
        assert_eq!(stop.markets.len(), 2);
        assert_eq!(
            stop.markets["6938|Horde"],
            vec![StopItem { item_id: 2589, reason: "losing", copper: 4500, lots: 3, listed_at: 1795990000 }]
        );
        let suggested = parse_suggested(PROFILE).unwrap();
        let p = &suggested.markets["6938|Horde"];
        assert_eq!(p.settings.len(), 5);
        assert_eq!(p.why, vec![("foreverMinimumProfitCopper", "raise_floor_losses"), ("postDuration", "duration_24h")]);
        assert_eq!(suggested.markets["6938|Alliance"].settings, vec![("maxQuantity", Number::from(40))]);
    }

    #[test]
    fn a_bad_entry_is_dropped_alone_and_a_bad_answer_whole() {
        let bad_items = [
            r#"{"i":0,"r":"losing","g":1,"n":1,"t":1}"#,
            r#"{"i":1,"r":"cheap","g":1,"n":1,"t":1}"#,
            r#"{"i":1,"r":"losing","g":-1,"n":1,"t":1}"#,
            r#"{"i":1,"r":"losing","g":1,"n":0,"t":1}"#,
            r#"{"i":1,"r":"losing","g":1,"n":1}"#,
            r#""x""#,
        ];
        for b in bad_items {
            let body = format!(r#"{{"v":1,"generatedAt":5,"markets":{{"6938|Horde":[{b},{{"i":7,"r":"stuck","g":1,"n":1,"t":1}}]}}}}"#);
            assert_eq!(parse_stop_list(&body).unwrap().markets["6938|Horde"].len(), 1, "{b}");
        }
        let keys = r#"{"v":1,"generatedAt":5,"markets":{"6938|Neutral":[{"i":7,"r":"stuck","g":1,"n":1,"t":1}],"6938":[],"|Horde":[],"6938|Horde":[]}}"#;
        assert!(parse_stop_list(keys).unwrap().markets.is_empty(), "bad keys and empty markets go");

        let settings = r#"{"v":1,"generatedAt":5,"markets":{"6938|Horde":{"settings":{"maxCapitalShare":0.5,"maxQuantity":0,"postDuration":1,
            "foreverMinimumProfitCopper":-5,"foreverCommodityMinimumProfitCopper":"9","other":1,"maxQuantity2":3},"why":{"maxQuantity":"nope","other":"wallet_band","postDuration":"duration_8h"}}}}"#;
        let p = &parse_suggested(settings).unwrap().markets["6938|Horde"];
        assert_eq!((p.settings.len(), p.why.clone()), (0, vec![("postDuration", "duration_8h")]));

        for whole in ["<html>", r#"{"v":2,"generatedAt":5,"markets":{}}"#, r#"{"v":1,"markets":{}}"#, r#"{"v":1,"generatedAt":5}"#] {
            assert!(parse_stop_list(whole).is_err() && parse_suggested(whole).is_err(), "{whole}");
        }
    }

    #[test]
    fn two_markets_render_as_lua_the_addon_reads() {
        let kept = Kept { stop_list: Some(parse_stop_list(STOP_LIST).unwrap()), suggested: Some(parse_suggested(PROFILE).unwrap()) };
        let fields = render(&kept);
        assert_eq!(
            fields[0],
            "stopList = { v = 1, at = 1796000000, markets = { ['6938|Alliance'] = { { i = 9765, r = 'stuck', g = 120, n = 1, t = 1795980000 }, \
{ i = 4461, r = 'losing', g = 0, n = 2, t = 1795970000 } }, ['6938|Horde'] = { { i = 2589, r = 'losing', g = 4500, n = 3, t = 1795990000 } } } }"
        );
        assert_eq!(
            fields[1],
            "suggestedSettings = { v = 1, at = 1796000100, markets = { ['6938|Alliance'] = { settings = { maxQuantity = 40 }, why = {} }, \
['6938|Horde'] = { settings = { foreverMinimumProfitCopper = 5000, foreverCommodityMinimumProfitCopper = 2000, maxCapitalShare = 0.05, \
maxQuantity = 200, postDuration = 3 }, why = { foreverMinimumProfitCopper = 'raise_floor_losses', postDuration = 'duration_24h' } } } }"
        );
        let lua = mlua::Lua::new();
        lua.load(format!("T = {{ {} }}", fields.join(", "))).exec().unwrap();
        let t: mlua::Table = lua.globals().get("T").unwrap();
        let share: f64 = lua.load("return T.suggestedSettings.markets[\"6938|Horde\"].settings.maxCapitalShare").eval().unwrap();
        assert_eq!(share, 0.05);
        let r: String = lua.load("return T.stopList.markets['6938|Alliance'][2].r").eval().unwrap();
        assert_eq!(r, "losing");
        assert!(t.contains_key("stopList").unwrap());

        let empty = Kept { stop_list: Some(Advice { at: 1, markets: BTreeMap::new() }), suggested: Some(Advice { at: 1, markets: BTreeMap::new() }) };
        assert!(render(&empty).is_empty());
        assert!(render(&Kept::default()).is_empty());
    }

    #[tokio::test]
    async fn a_failure_keeps_the_last_answer_for_24_hours_and_a_403_forgets_it() {
        let install = "test-advice-keep";
        let log = logger("keep");
        let client = crate::sync::build_client();
        let (base, seen) = serve_forever(vec![
            answer("200 OK", STOP_LIST),
            answer("200 OK", PROFILE),
            answer("503 Service Unavailable", "{}"),
            answer("429 Too Many Requests", "{}"),
            answer("200 OK", "{ not json"),
            answer("500 Internal Server Error", "{}"),
            answer("403 Forbidden", r#"{"error":"not_entitled"}"#),
            answer("403 Forbidden", r#"{"error":"not_entitled"}"#),
        ]);
        let t0 = 1_796_000_000;
        assert!(refresh(&client, &base, install, "tok", Some("eu"), t0, &log).await);
        assert!(!refresh(&client, &base, install, "tok", Some("eu"), t0 + 60, &log).await);
        let k = kept(install, "tok", t0 + 60);
        assert!(k.stop_list.is_some() && k.suggested.is_some());
        assert_eq!(kept(install, "other", t0 + 60), Kept::default(), "another pairing never sees it");
        assert_eq!(kept(install, "tok", t0 + KEEP_SECS + 1), Kept::default(), "past 24 hours");
        assert!(!refresh(&client, &base, install, "tok", Some("eu"), t0 + KEEP_SECS + 1, &log).await);
        assert_eq!(kept(install, "tok", t0 + KEEP_SECS + 1), Kept::default());

        // A fresh pair of answers, then 403: nothing kept.
        let (base2, _) = serve_forever(vec![answer("200 OK", STOP_LIST), answer("200 OK", PROFILE)]);
        refresh(&client, &base2, install, "tok", Some("eu"), t0, &log).await;
        assert!(!refresh(&client, &base, install, "tok", Some("eu"), t0 + 60, &log).await);
        assert_eq!(kept(install, "tok", t0 + 60), Kept::default());

        let asked: Vec<String> = seen.try_iter().collect();
        assert!(asked[0].starts_with("GET /v1/companion/stoplist?region=eu "), "{}", asked[0]);
        assert!(asked[1].starts_with("GET /v1/companion/profile?region=eu "), "{}", asked[1]);
        assert!(asked[0].to_ascii_lowercase().contains("authorization: bearer tok"));
    }

    #[tokio::test]
    async fn without_a_region_or_a_token_nothing_is_asked_and_another_region_starts_over() {
        let install = "test-advice-region";
        let log = logger("region");
        let client = crate::sync::build_client();
        let (base, seen) = serve_forever(vec![answer("200 OK", STOP_LIST), answer("200 OK", PROFILE), answer("503 Service Unavailable", "{}"), answer("503 Service Unavailable", "{}")]);
        refresh(&client, &base, install, "tok", Some("eu"), 1, &log).await;
        refresh(&client, &base, install, "tok", Some("us"), 2, &log).await;
        assert_eq!(kept(install, "tok", 2), Kept::default(), "the EU lists are not the US's");
        refresh(&client, &base, install, "tok", None, 3, &log).await;
        refresh(&client, &base, install, "", Some("eu"), 3, &log).await;
        assert_eq!(seen.try_iter().count(), 4);
    }
}
