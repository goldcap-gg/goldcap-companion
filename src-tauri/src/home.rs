//! The player's own auction house as goldcap.gg knows it, for the Status screen: what happened to
//! their lots since they were last in the game, the week's numbers and the plan
//! (`GET /v1/companion/home`). The answer goes to the window as it came, so a number the site adds
//! later needs no new Companion; the window leaves out what it does not know (`ui/lib/home.js`).
//!
//! Asked only for a window that is open: the window reads the status every few seconds, and that
//! read (`look`) wakes the loop when the kept answer is from before the last sync or has grown old.
//! With the window closed nothing is asked. None of it is written to disk or to the addon.
//!
//! Kept in memory under the token that asked, like the plan (`account.rs`): after an unpair or a
//! pairing with another account the last account's numbers are never shown.

use serde_json::Value;
use std::sync::Mutex;
use tokio::sync::Notify;

const PATH: &str = "/v1/companion/home";
/// How long an answer is good for while the window stays open and no sync has run.
const FRESH_FOR_SECS: i64 = 300;
/// How soon a failed ask is repeated.
const RETRY_AFTER_SECS: i64 = 60;
/// How soon after a refused token (401). A site that does not know the address yet refuses it the
/// same way, so this is never read as a broken pairing.
const REFUSED_AFTER_SECS: i64 = 3600;

#[derive(Debug, Clone, PartialEq)]
struct Kept {
    /// `forever::token_print` of the token that asked, never the token.
    token: String,
    /// The last good answer, kept through a failure; none after a refusal.
    body: Option<Value>,
    /// Unix time to ask again at.
    next_at: i64,
}

#[derive(Debug, Default)]
pub struct Home {
    kept: Option<Kept>,
}

impl Home {
    fn due(&self, print: &str, now: i64) -> bool {
        self.kept.as_ref().is_none_or(|k| k.token != print || now >= k.next_at)
    }

    fn body(&self, print: &str) -> Option<Value> {
        self.kept.as_ref().filter(|k| k.token == print).and_then(|k| k.body.clone())
    }

    /// A sync has just sent the game's news: what is kept is from before it. After a refusal
    /// nothing is kept, and the wait stands.
    fn outdated(&mut self) {
        if let Some(k) = self.kept.as_mut().filter(|k| k.body.is_some()) {
            k.next_at = 0;
        }
    }
}

static HOME: Mutex<Home> = Mutex::new(Home { kept: None });
static WAKE: Notify = Notify::const_new();

fn lock(home: &Mutex<Home>) -> std::sync::MutexGuard<'_, Home> {
    home.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the window shows now, and a word to the loop when that is out of date. Nothing unpaired.
pub fn look(token: &str, now: i64) -> Option<Value> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let print = crate::forever::token_print(token);
    let home = lock(&HOME);
    if home.due(&print, now) {
        WAKE.notify_one();
    }
    home.body(&print)
}

/// After a sync: an open window asks again at its next read.
pub fn synced() {
    lock(&HOME).outdated();
}

/// One ask, if one is due. A failure keeps the last good answer, a refused token drops it. Returns
/// the line for the log, if there is one worth writing.
async fn refresh(home: &Mutex<Home>, client: &reqwest::Client, base: &str, token: &str, now: i64) -> Option<String> {
    let token = token.trim();
    let print = crate::forever::token_print(token);
    if token.is_empty() || !lock(home).due(&print, now) {
        return None;
    }
    let request = client.get(format!("{base}{PATH}")).bearer_auth(token);
    let answer = crate::region::fetch_capped(request, crate::sync::CLIENT_TIMEOUT, None).await.and_then(|fetched| match fetched {
        crate::region::Fetched::Fresh { body, .. } => match serde_json::from_str::<Value>(&body) {
            Ok(v) if v.is_object() => Ok(v),
            _ => Err("not a JSON object".to_string()),
        },
        crate::region::Fetched::NotModified => Err("304 to a plain request".to_string()),
    });
    let mut home = lock(home);
    let (body, next_at, line) = match answer {
        Ok(v) => (Some(v), now + FRESH_FOR_SECS, None),
        Err(e) if e == "unexpected status 401" => (None, now + REFUSED_AFTER_SECS, Some("home: token refused (401)".to_string())),
        Err(e) => (home.body(&print), now + RETRY_AFTER_SECS, Some(format!("home: will ask again ({e})"))),
    };
    home.kept = Some(Kept { token: print, body, next_at });
    line
}

/// The loop: waits for an open window to want news, and asks once.
pub async fn run_loop(
    client: reqwest::Client,
    config_rx: tokio::sync::watch::Receiver<crate::config::Config>,
    logger: std::sync::Arc<crate::logging::Logger>,
) {
    let mut last = None;
    loop {
        WAKE.notified().await;
        let token = config_rx.borrow().companion_token.clone();
        let line = refresh(&HOME, &client, crate::forever::API_BASE, &token, crate::luafile::now_unix()).await;
        // A site that is down is one line, not one a minute.
        if let Some(line) = line.filter(|l| last.as_ref() != Some(l)) {
            logger.error(&line);
            last = Some(line);
        }
    }
}

/// The address behind one of the answer's links. The window sends a link's `id` and gets the `url`
/// that stands beside it in the answer kept for this pairing, and only a page of goldcap.gg: what
/// the window sends can never open anything else.
pub fn link(token: &str, id: &str) -> Option<String> {
    let body = lock(&HOME).body(&crate::forever::token_print(token.trim()))?;
    find_link(&body, id).filter(|url| crate::notify_feed::opens(url)).map(str::to_string)
}

fn find_link<'a>(v: &'a Value, id: &str) -> Option<&'a str> {
    match v {
        Value::Object(o) if o.get("id").and_then(Value::as_str) == Some(id) => o.get("url").and_then(Value::as_str),
        Value::Object(o) => o.values().find_map(|v| find_link(v, id)),
        Value::Array(a) => a.iter().find_map(|v| find_link(v, id)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forever::tests::{answer, serve_forever};
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    fn client() -> reqwest::Client {
        crate::sync::build_client()
    }

    fn print(token: &str) -> String {
        crate::forever::token_print(token)
    }

    #[tokio::test]
    async fn an_answer_is_shown_as_it_came_and_asked_again_when_old_or_after_a_sync() {
        let first = r#"{"plan":{"tier":"pro","state":"active"},"games":{},"later":[1]}"#;
        let (base, seen) = serve_forever(vec![answer("200 OK", first), answer("200 OK", "{}")]);
        let home = Mutex::new(Home::default());
        assert!(lock(&home).due(&print("tok"), NOW), "nothing is known before the first answer");

        assert_eq!(refresh(&home, &client(), &base, " tok\n", NOW).await, None);
        let request = seen.recv().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /v1/companion/home "), "{request}");
        assert!(request.contains("authorization: bearer tok\r\n"), "{request}");
        let body = lock(&home).body(&print("tok")).unwrap();
        assert_eq!(body["later"], json!([1]), "a field this build does not know still reaches the window");

        assert!(!lock(&home).due(&print("tok"), NOW + FRESH_FOR_SECS - 1));
        assert!(lock(&home).due(&print("tok"), NOW + FRESH_FOR_SECS));
        lock(&home).outdated();
        assert!(lock(&home).due(&print("tok"), NOW + 1), "a sync brought news");
        refresh(&home, &client(), &base, "tok", NOW + 1).await;
        assert_eq!(lock(&home).body(&print("tok")), Some(json!({})));
    }

    #[tokio::test]
    async fn an_answer_that_is_still_good_is_not_asked_for_again() {
        let (base, seen) = serve_forever(vec![answer("200 OK", "{}"), answer("200 OK", "{}")]);
        let home = Mutex::new(Home::default());
        refresh(&home, &client(), &base, "tok", NOW).await;
        refresh(&home, &client(), &base, "tok", NOW + 10).await;
        assert!(seen.recv().is_ok());
        assert!(seen.try_recv().is_err(), "one request, not two");
    }

    #[tokio::test]
    async fn a_failure_keeps_the_last_good_answer_and_is_tried_again_in_a_minute() {
        let (base, _seen) = serve_forever(vec![
            answer("200 OK", r#"{"games":{"forever":{}}}"#),
            answer("502 Bad Gateway", "down"),
            answer("200 OK", "[]"),
        ]);
        let home = Mutex::new(Home::default());
        refresh(&home, &client(), &base, "tok", NOW).await;
        let later = NOW + FRESH_FOR_SECS;
        assert!(refresh(&home, &client(), &base, "tok", later).await.unwrap().contains("502"));
        assert_eq!(lock(&home).body(&print("tok")), Some(json!({ "games": { "forever": {} } })));
        assert!(!lock(&home).due(&print("tok"), later + RETRY_AFTER_SECS - 1));
        // An answer that is not an object is a failure too.
        assert!(refresh(&home, &client(), &base, "tok", later + RETRY_AFTER_SECS).await.is_some());
        assert_eq!(lock(&home).body(&print("tok")), Some(json!({ "games": { "forever": {} } })));
    }

    #[tokio::test]
    async fn another_pairing_never_sees_the_last_accounts_numbers() {
        let (base, _seen) = serve_forever(vec![answer("200 OK", r#"{"mine":1}"#), answer("503 Service Unavailable", "")]);
        let home = Mutex::new(Home::default());
        refresh(&home, &client(), &base, "tok-a", NOW).await;
        assert_eq!(lock(&home).body(&print("tok-b")), None);
        assert!(lock(&home).due(&print("tok-b"), NOW), "a new pairing is asked for at once");
        refresh(&home, &client(), &base, "tok-b", NOW).await;
        assert_eq!(lock(&home).body(&print("tok-b")), None, "a failed first answer shows nothing");
        assert_eq!(lock(&home).body(&print("tok-a")), None, "nor is the old account's kept");
    }

    #[tokio::test]
    async fn a_refused_token_shows_nothing_and_a_sync_does_not_hurry_the_next_ask() {
        let (base, _seen) = serve_forever(vec![answer("200 OK", "{}"), answer("401 Unauthorized", "{}")]);
        let home = Mutex::new(Home::default());
        refresh(&home, &client(), &base, "tok", NOW).await;
        let later = NOW + FRESH_FOR_SECS;
        refresh(&home, &client(), &base, "tok", later).await;
        assert_eq!(lock(&home).body(&print("tok")), None);
        lock(&home).outdated();
        assert!(!lock(&home).due(&print("tok"), later + REFUSED_AFTER_SECS - 1));
        assert!(lock(&home).due(&print("tok"), later + REFUSED_AFTER_SECS));
        assert!(lock(&home).due(&print("new"), later), "a new pairing is asked for at once");
    }

    #[test]
    fn a_link_opens_the_address_beside_its_id_and_only_on_the_site() {
        let answer = json!({
            "plan": { "tier": "free", "card": { "id": "plan", "url": "https://goldcap.gg/pricing?x=1" } },
            "games": { "forever": { "links": [
                { "id": "forever-ledger", "url": "https://goldcap.gg/forever/eu/ledger" },
                { "id": "elsewhere", "url": "https://goldcap.gg.example.com/" },
                { "id": "no-address" },
            ] } },
        });
        assert_eq!(find_link(&answer, "plan"), Some("https://goldcap.gg/pricing?x=1"));
        assert_eq!(find_link(&answer, "forever-ledger"), Some("https://goldcap.gg/forever/eu/ledger"));
        assert_eq!(find_link(&answer, "no-address"), None);
        assert_eq!(find_link(&answer, "https://goldcap.gg/account"), None, "an address is not an id");

        *lock(&HOME) = Home { kept: Some(Kept { token: print("tok-links"), body: Some(answer), next_at: 0 }) };
        assert_eq!(link(" tok-links ", "plan").as_deref(), Some("https://goldcap.gg/pricing?x=1"));
        assert_eq!(link("tok-links", "elsewhere"), None, "only a page of goldcap.gg opens");
        assert_eq!(link("another", "plan"), None, "nor another pairing's link");
        assert_eq!(look("tok-links", NOW).unwrap()["plan"]["tier"], "free");
        assert_eq!(look("", NOW), None, "nothing unpaired");
    }
}
