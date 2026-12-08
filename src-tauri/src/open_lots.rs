//! The account's open purchase lots on goldcap.gg (FIFO over both computers' ledger rows), for the
//! addon to cost units bought on another computer: `openLots` in each install's `AppData.lua`
//! (`luafile::render_open_lots`). Asked on the sync tick after the game's uploads, with the token
//! the ledger summary uses. Kept in memory per install under the token it came with, revalidated
//! with its ETag; a failed or malformed answer keeps the last good lots.

use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Game {
    Retail,
    Forever,
}

impl Game {
    fn route(self) -> &'static str {
        match self {
            Game::Retail => "/v1/ledger/open-lots/companion",
            Game::Forever => "/v1/forever/ledger/open-lots/companion",
        }
    }

    fn wire(self) -> &'static str {
        match self {
            Game::Retail => "retail",
            Game::Forever => "forever",
        }
    }
}

/// One open lot, as the addon reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenLot {
    pub keys: Vec<String>,
    pub character: String,
    pub region: String,
    pub item_id: i64,
    pub open: i64,
    pub open_cost: i64,
    pub bought_at: i64,
    pub source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireLot {
    keys: Vec<String>,
    character: String,
    region: String,
    item_id: i64,
    open: i64,
    open_cost: i64,
    bought_at: String,
    source: String,
}

#[derive(Deserialize)]
struct WireAnswer {
    game: String,
    lots: Vec<serde_json::Value>,
}

/// At most this many lots go to the addon, the newest: the site sends no more either.
pub const MAX_OPEN_LOTS: usize = 5000;

/// The lots of a 200 answer from `game`'s route, oldest first. The whole answer is refused when it
/// is not that JSON or names another game; a lot that does not read is dropped alone.
pub fn parse(body: &str, game: Game) -> Result<Vec<OpenLot>, String> {
    let answer: WireAnswer = serde_json::from_str(body).map_err(|e| format!("not an open-lots answer ({e})"))?;
    if answer.game != game.wire() {
        return Err(format!("an answer for game {:?}", answer.game));
    }
    let mut lots: Vec<OpenLot> = answer
        .lots
        .into_iter()
        .filter_map(|v| open_lot(serde_json::from_value(v).ok()?))
        .collect();
    lots.sort_by_key(|l| l.bought_at);
    lots.drain(..lots.len().saturating_sub(MAX_OPEN_LOTS));
    Ok(lots)
}

fn open_lot(w: WireLot) -> Option<OpenLot> {
    let sane = !w.character.is_empty() && w.item_id > 0 && w.open > 0 && w.open_cost >= 0;
    sane.then_some(())?;
    Some(OpenLot {
        bought_at: crate::ledger_summary::parse_iso_utc(&w.bought_at)?,
        keys: w.keys,
        character: w.character,
        region: w.region,
        item_id: w.item_id,
        open: w.open,
        open_cost: w.open_cost,
        source: w.source,
    })
}

struct Kept {
    /// `forever::token_print` of the token the lots came with.
    token: String,
    etag: Option<String>,
    lots: Vec<OpenLot>,
}

/// Kept lots by install dir, for the life of the process.
fn store() -> &'static Mutex<HashMap<String, Kept>> {
    static KEPT: OnceLock<Mutex<HashMap<String, Kept>>> = OnceLock::new();
    KEPT.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The lots to write for `install` under `token`: none unpaired, under another pairing, or before
/// any answer.
pub fn kept(install: &str, token: &str) -> Vec<OpenLot> {
    if token.is_empty() {
        return Vec::new();
    }
    let print = crate::forever::token_print(token);
    store()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(install)
        .filter(|k| k.token == print)
        .map(|k| k.lots.clone())
        .unwrap_or_default()
}

/// What one ask did: whether the lots to write changed, and whether the site refused the token.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Refreshed {
    pub changed: bool,
    pub unauthorized: bool,
}

/// One install's ask: `GET {base}{route}` with the token, `If-None-Match` while lots are kept
/// under it. 200 replaces the kept lots, 304 keeps them; 401 and an empty token forget them; any
/// other failure, an answer for another game or one that does not read keeps them and logs.
pub async fn refresh(
    client: &reqwest::Client,
    base: &str,
    game: Game,
    install: &str,
    token: &str,
    logger: &crate::logging::Logger,
) -> Refreshed {
    let print = crate::forever::token_print(token);
    let previous = store().lock().unwrap_or_else(|p| p.into_inner()).remove(install);
    // What the last write carried: the kept lots under this token, none under another (`kept`).
    // Lots of another pairing may still be on disk from before it, so they count as a change.
    let (mine, stale) = match previous {
        Some(k) if k.token == print => (Some(k), false),
        Some(k) => (None, !k.lots.is_empty()),
        None => (None, false),
    };
    let had = |k: &Option<Kept>| k.as_ref().is_some_and(|k| !k.lots.is_empty());
    if token.is_empty() {
        return Refreshed { changed: stale || had(&mine), unauthorized: false };
    }
    let request = client.get(format!("{base}{}", game.route())).bearer_auth(token);
    let etag = mine.as_ref().and_then(|k| k.etag.clone());
    let fetched = crate::region::fetch_capped(request, crate::sync::CLIENT_TIMEOUT, etag.as_deref()).await;
    let what = game.wire();
    let (kept, changed) = match fetched {
        Ok(crate::region::Fetched::Fresh { body, etag }) => match parse(&body, game) {
            Ok(lots) => {
                logger.info(&format!("open lots {what}: {}", lots.len()));
                let changed = stale || mine.map(|k| k.lots).unwrap_or_default() != lots;
                (Some(Kept { token: print, etag, lots }), changed)
            }
            Err(e) => {
                logger.error(&format!("open lots {what}: not written ({e})"));
                (mine, stale)
            }
        },
        Ok(crate::region::Fetched::NotModified) => {
            if mine.is_none() {
                logger.error(&format!("open lots {what}: 304 with no lots kept"));
            }
            (mine, stale)
        }
        // `fetch_capped` names any answer but 200 and 304 as "unexpected status <code>".
        Err(e) if e == "unexpected status 401" => {
            logger.error(&format!("open lots {what}: token refused (401)"));
            return Refreshed { changed: stale || had(&mine), unauthorized: true };
        }
        Err(e) => {
            logger.error(&format!("open lots {what} failed: {e}; the last lots are kept"));
            (mine, stale)
        }
    };
    if let Some(k) = kept {
        store().lock().unwrap_or_else(|p| p.into_inner()).insert(install.to_string(), k);
    }
    Refreshed { changed, unauthorized: false }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::forever::tests::{answer, serve_forever};

    /// A lot as the site sends it, with an addon key holding the 0x01 separator.
    pub(crate) const ONE_LOT_JSON: &str = r#"{ "keys": ["mail\u0001eu\u0001Zul'jin-Tarren Mill\u000142", "buyrun\u0001x"],
        "character": "Zul'jin-Tarren Mill", "region": "eu", "itemId": 210796, "open": 20,
        "openCost": 123456, "boughtAt": "2025-12-08T13:20:00.000Z", "source": "goldcap_sniper" }"#;

    pub(crate) fn body(game: &str, lots: &[&str]) -> String {
        format!(r#"{{ "game": "{game}", "generatedAt": "2026-12-08T10:00:00.000Z", "lots": [{}] }}"#, lots.join(","))
    }

    pub(crate) fn one_lot() -> OpenLot {
        OpenLot {
            keys: vec!["mail\u{1}eu\u{1}Zul'jin-Tarren Mill\u{1}42".into(), "buyrun\u{1}x".into()],
            character: "Zul'jin-Tarren Mill".into(),
            region: "eu".into(),
            item_id: 210796,
            open: 20,
            open_cost: 123456,
            bought_at: 1_765_200_000,
            source: "goldcap_sniper".into(),
        }
    }

    fn with_etag(etag: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn not_modified() -> String {
        "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n".to_string()
    }

    fn logger(label: &str) -> crate::logging::Logger {
        let dir = std::env::temp_dir().join(format!("goldcap-open-lots-{label}-{}", std::process::id()));
        crate::logging::Logger::new(&dir).unwrap()
    }

    #[test]
    fn an_answer_reads_byte_for_byte_and_oldest_first() {
        let older = ONE_LOT_JSON.replace("2025-12-08T13:20:00.000Z", "2025-12-01T00:00:00Z").replace("210796", "5");
        let lots = parse(&body("retail", &[ONE_LOT_JSON, &older]), Game::Retail).unwrap();
        assert_eq!(lots.len(), 2);
        assert_eq!(lots[0].item_id, 5, "oldest first");
        assert_eq!(lots[1], one_lot());
    }

    #[test]
    fn an_answer_for_the_other_game_or_not_json_is_refused_whole() {
        assert!(parse(&body("forever", &[ONE_LOT_JSON]), Game::Retail).is_err());
        assert!(parse(&body("retail", &[ONE_LOT_JSON]), Game::Forever).is_err());
        assert!(parse("<html>", Game::Retail).is_err());
        assert!(parse(r#"{ "game": "retail" }"#, Game::Retail).is_err());
        assert_eq!(parse(&body("forever", &[]), Game::Forever).unwrap(), vec![]);
    }

    #[test]
    fn a_lot_that_does_not_read_is_dropped_alone() {
        let bad = [
            ONE_LOT_JSON.replace(r#""open": 20"#, r#""open": 0"#),
            ONE_LOT_JSON.replace(r#""itemId": 210796"#, r#""itemId": null"#),
            ONE_LOT_JSON.replace("2025-12-08T13:20:00.000Z", "yesterday"),
            ONE_LOT_JSON.replace(r#""openCost": 123456"#, r#""openCost": -1"#),
            ONE_LOT_JSON.replace(r#""character": "Zul'jin-Tarren Mill""#, r#""character": """#),
            r#"{ "keys": [] }"#.to_string(),
            "7".to_string(),
        ];
        for b in &bad {
            let lots = parse(&body("retail", &[b, ONE_LOT_JSON]), Game::Retail).unwrap();
            assert_eq!(lots, vec![one_lot()], "{b}");
        }
    }

    #[test]
    fn a_lot_without_keys_is_kept_the_addon_sees_it_as_foreign() {
        let keyless = ONE_LOT_JSON.replace(r#"["mail\u0001eu\u0001Zul'jin-Tarren Mill\u000142", "buyrun\u0001x"]"#, "[]");
        let lots = parse(&body("retail", &[&keyless]), Game::Retail).unwrap();
        assert_eq!(lots, vec![OpenLot { keys: vec![], ..one_lot() }]);
    }

    #[test]
    fn past_the_cap_the_newest_lots_are_kept() {
        let many: Vec<String> = (0..MAX_OPEN_LOTS + 2)
            .map(|i| {
                let at = format!("2025-12-08T{:02}:{:02}:{:02}Z", i / 3600, i / 60 % 60, i % 60);
                ONE_LOT_JSON.replace("210796", &(i + 1).to_string()).replace("2025-12-08T13:20:00.000Z", &at)
            })
            .collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let lots = parse(&body("retail", &refs), Game::Retail).unwrap();
        assert_eq!(lots.len(), MAX_OPEN_LOTS);
        assert_eq!(lots[0].item_id, 3);
        assert_eq!(lots.last().unwrap().item_id, MAX_OPEN_LOTS as i64 + 2);
    }

    /// Requests a stand saw, one per connection.
    fn requests(seen: &std::sync::mpsc::Receiver<String>) -> Vec<String> {
        seen.try_iter().collect()
    }

    #[tokio::test]
    async fn a_200_is_kept_and_a_304_to_its_etag_changes_nothing() {
        let install = "test-install-304";
        let log = logger("304");
        let (base, seen) = serve_forever(vec![with_etag("\"lots-1\"", &body("retail", &[ONE_LOT_JSON])), not_modified()]);
        let client = crate::sync::build_client();
        let first = refresh(&client, &base, Game::Retail, install, "tok", &log).await;
        assert_eq!(first, Refreshed { changed: true, unauthorized: false });
        assert_eq!(kept(install, "tok"), vec![one_lot()]);
        let again = refresh(&client, &base, Game::Retail, install, "tok", &log).await;
        assert_eq!(again, Refreshed::default());
        assert_eq!(kept(install, "tok"), vec![one_lot()]);
        let asked = requests(&seen);
        let lower: Vec<String> = asked.iter().map(|r| r.to_ascii_lowercase()).collect();
        assert!(lower[0].starts_with("get /v1/ledger/open-lots/companion "), "{}", asked[0]);
        assert!(lower[0].contains("authorization: bearer tok"));
        assert!(!lower[0].contains("if-none-match"));
        assert!(lower[1].contains("if-none-match: \"lots-1\""), "{}", asked[1]);
    }

    #[tokio::test]
    async fn the_same_lots_again_are_no_change_and_an_empty_list_is_kept_but_writes_nothing() {
        let install = "test-install-same";
        let log = logger("same");
        let (base, _seen) = serve_forever(vec![
            answer("200 OK", &body("forever", &[])),
            answer("200 OK", &body("forever", &[ONE_LOT_JSON])),
            answer("200 OK", &body("forever", &[ONE_LOT_JSON])),
            answer("200 OK", &body("forever", &[])),
        ]);
        let client = crate::sync::build_client();
        let ask = || refresh(&client, &base, Game::Forever, install, "tok", &log);
        assert!(!ask().await.changed, "nothing before, nothing now");
        assert!(ask().await.changed);
        assert!(!ask().await.changed, "a new stamp with the same lots");
        assert!(ask().await.changed, "the last lot was sold");
        assert_eq!(kept(install, "tok"), vec![]);
    }

    #[tokio::test]
    async fn a_failure_or_a_bad_answer_keeps_the_last_lots_and_their_etag() {
        let install = "test-install-keep";
        let log = logger("keep");
        let (base, seen) = serve_forever(vec![
            with_etag("\"good\"", &body("forever", &[ONE_LOT_JSON])),
            answer("503 Service Unavailable", "{}"),
            with_etag("\"bad\"", "{ not json"),
            with_etag("\"other\"", &body("retail", &[])),
            answer("404 Not Found", "{}"),
            not_modified(),
        ]);
        let client = crate::sync::build_client();
        refresh(&client, &base, Game::Forever, install, "tok", &log).await;
        for _ in 0..5 {
            assert_eq!(refresh(&client, &base, Game::Forever, install, "tok", &log).await, Refreshed::default());
            assert_eq!(kept(install, "tok"), vec![one_lot()]);
        }
        let asked = requests(&seen);
        assert!(asked[0].to_ascii_lowercase().starts_with("get /v1/forever/ledger/open-lots/companion "));
        assert!(asked[1..].iter().all(|r| r.to_ascii_lowercase().contains("if-none-match: \"good\"")), "{asked:?}");
        // Nothing listening at all: still kept.
        refresh(&client, "http://127.0.0.1:9", Game::Forever, install, "tok", &log).await;
        assert_eq!(kept(install, "tok"), vec![one_lot()]);
    }

    #[tokio::test]
    async fn a_304_with_nothing_kept_is_a_failure_not_an_empty_list() {
        let install = "test-install-304-none";
        let (base, _seen) = serve_forever(vec![not_modified()]);
        let r = refresh(&crate::sync::build_client(), &base, Game::Retail, install, "tok", &logger("304none")).await;
        assert_eq!(r, Refreshed::default());
        assert_eq!(kept(install, "tok"), vec![]);
    }

    #[tokio::test]
    async fn a_401_or_unpairing_forgets_the_lots_and_another_pairing_never_sees_them() {
        let install = "test-install-401";
        let log = logger("401");
        let (base, seen) = serve_forever(vec![
            with_etag("\"a\"", &body("retail", &[ONE_LOT_JSON])),
            with_etag("\"a\"", &body("retail", &[ONE_LOT_JSON])),
            answer("401 Unauthorized", r#"{"error":"unauthorized"}"#),
        ]);
        let client = crate::sync::build_client();
        refresh(&client, &base, Game::Retail, install, "tok", &log).await;
        // Paired again to another account: the old lots are not this pairing's, and its ETag is not sent.
        assert_eq!(kept(install, "other"), vec![]);
        let other = refresh(&client, &base, Game::Retail, install, "other", &log).await;
        assert_eq!(other, Refreshed { changed: true, unauthorized: false }, "any write since the new pairing carried none");
        assert_eq!(kept(install, "other"), vec![one_lot()]);
        let refused = refresh(&client, &base, Game::Retail, install, "other", &log).await;
        assert_eq!(refused, Refreshed { changed: true, unauthorized: true });
        assert_eq!(kept(install, "other"), vec![]);
        let asked = requests(&seen);
        assert!(!asked[1].to_ascii_lowercase().contains("if-none-match"), "{}", asked[1]);
        assert!(asked[2].to_ascii_lowercase().contains("if-none-match: \"a\""));

        // Unpaired: nothing asked, the lots go.
        let (base, seen) = serve_forever(vec![answer("200 OK", &body("retail", &[ONE_LOT_JSON]))]);
        refresh(&client, &base, Game::Retail, install, "tok", &log).await;
        assert_eq!(refresh(&client, &base, Game::Retail, install, "", &log).await, Refreshed { changed: true, unauthorized: false });
        assert_eq!(kept(install, "tok"), vec![]);
        assert_eq!(requests(&seen).len(), 1);
    }
}
