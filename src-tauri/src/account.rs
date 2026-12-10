//! The paired goldcap.gg account's plan, for the PRO badge in the window. Both games' legs ask
//! `GET /v1/lists/companion` on every sync anyway, and its answer names the account's plan
//! (`plan`: `pro` for a paying account, a running trial or a Pro pass, else `free`). Each leg
//! notes it here; `get_status` reads it into the snapshot.
//!
//! Kept in memory for the process's life and bound to the token that asked: a pairing made
//! since then reads as not known until its own first answer, so an unpair or a pairing with
//! another account never shows the last account's plan. A failed fetch notes nothing, so it
//! never turns a known Pro into Free.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Plan {
    Free,
    Pro,
}

impl Plan {
    /// The wire's word, read strictly: anything but `pro` or `free` is not known.
    pub fn from_wire(plan: &str) -> Option<Plan> {
        match plan {
            "pro" => Some(Plan::Pro),
            "free" => Some(Plan::Free),
            _ => None,
        }
    }
}

/// Token print → the plan its last answer named. A print, never the token itself.
pub type PlanStore = Mutex<HashMap<String, Plan>>;

pub fn plan_store() -> &'static PlanStore {
    static PLANS: OnceLock<PlanStore> = OnceLock::new();
    PLANS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Notes the plan an answer for `token` named. An unpaired token or a word this build does not
/// know changes nothing.
pub fn note(store: &PlanStore, token: &str, plan: &str) {
    let token = token.trim();
    let Some(plan) = Plan::from_wire(plan) else { return };
    if token.is_empty() {
        return;
    }
    store
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(crate::forever::token_print(token), plan);
}

/// The plan the last answer for `token` named, or `None` while none has come.
pub fn plan_for(store: &PlanStore, token: &str) -> Option<Plan> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    store
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&crate::forever::token_print(token))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> PlanStore {
        Mutex::new(HashMap::new())
    }

    #[test]
    fn the_plan_belongs_to_the_token_that_asked() {
        let s = store();
        assert_eq!(plan_for(&s, "tok-a"), None, "nothing is known before an answer");
        note(&s, "tok-a", "pro");
        assert_eq!(plan_for(&s, "tok-a"), Some(Plan::Pro));
        assert_eq!(plan_for(&s, " tok-a\n"), Some(Plan::Pro), "the saved token's whitespace does not matter");
        assert_eq!(plan_for(&s, "tok-b"), None, "a new pairing never shows the old account's plan");
        assert_eq!(plan_for(&s, ""), None, "unpaired is never Pro");
        note(&s, "tok-a", "free");
        assert_eq!(plan_for(&s, "tok-a"), Some(Plan::Free), "a lapsed Pro reads as Free on the next answer");
    }

    #[test]
    fn a_word_this_build_does_not_know_and_an_unpaired_answer_change_nothing() {
        let s = store();
        note(&s, "tok", "pro");
        note(&s, "tok", "team");
        note(&s, "tok", "");
        assert_eq!(plan_for(&s, "tok"), Some(Plan::Pro));
        note(&s, "  ", "pro");
        assert!(s.lock().unwrap().len() == 1, "an empty token is never stored");
    }

    #[test]
    fn the_snapshot_spells_the_plan_as_the_window_reads_it() {
        assert_eq!(serde_json::to_value(Plan::Pro).unwrap(), "pro");
        assert_eq!(serde_json::to_value(Plan::Free).unwrap(), "free");
    }
}
