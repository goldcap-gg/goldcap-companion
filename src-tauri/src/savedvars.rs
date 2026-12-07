//! Reads the addon's ledger out of `SavedVariables/GoldCap.lua`.
//!
//! WoW rewrites this file wholesale at logout, so the companion treats it as
//! strictly READ-ONLY: anything written here would be destroyed, and writing
//! while the client is running risks corrupting the player's saved state.
//! Which entries have already been uploaded is therefore tracked in the
//! companion's own state file, not in the addon's.

use mlua::{Lua, LuaOptions, StdLib, Table, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LedgerEntry {
    pub key: String,
    pub kind: String,
    pub source: String,
    #[serde(rename = "itemID", skip_serializing_if = "Option::is_none")]
    pub item_id: Option<i64>,
    #[serde(rename = "itemName", skip_serializing_if = "Option::is_none")]
    pub item_name: Option<String>,
    pub qty: i64,
    pub total: i64,
    pub cut: i64,
    pub deposit: i64,
    pub pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mv: Option<i64>,
    pub at: i64,
    #[serde(rename = "char", skip_serializing_if = "Option::is_none")]
    pub character: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// The BUY-tab run this purchase came from, when the addon recorded one.
    /// Display only on the site — it never changes what the row means.
    #[serde(rename = "runCode", skip_serializing_if = "Option::is_none")]
    pub run_code: Option<String>,
    #[serde(rename = "decisionVersion", skip_serializing_if = "Option::is_none")]
    pub decision_version: Option<i64>,
    #[serde(rename = "decisionStatus", skip_serializing_if = "Option::is_none")]
    pub decision_status: Option<String>,
    #[serde(rename = "decisionReasons", skip_serializing_if = "Option::is_none")]
    pub decision_reasons: Option<Vec<String>>,
    #[serde(rename = "stressUnit", skip_serializing_if = "Option::is_none")]
    pub stress_unit: Option<i64>,
    #[serde(rename = "expectedProfit", skip_serializing_if = "Option::is_none")]
    pub expected_profit: Option<i64>,
    #[serde(
        rename = "recommendedQuantity",
        skip_serializing_if = "Option::is_none"
    )]
    pub recommended_quantity: Option<i64>,
    #[serde(rename = "sourceAt", skip_serializing_if = "Option::is_none")]
    pub source_at: Option<i64>,
    /// "Alliance" or "Horde" when the addon build wrote it. Never part of the retail upload body
    /// (hence `skip_serializing`); the Forever ledger sends it in its own wire type.
    #[serde(skip_serializing)]
    pub faction: Option<String>,
}

struct DecisionEvidence {
    decision_version: i64,
    decision_status: String,
    decision_reasons: Vec<String>,
    stress_unit: i64,
    expected_profit: i64,
    recommended_quantity: i64,
    source_at: i64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BookLevel {
    pub unit: i64,
    pub qty: i64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LiveObservation {
    #[serde(rename = "itemID")]
    pub item_id: i64,
    #[serde(skip_serializing)]
    pub region: String,
    #[serde(rename = "scannedAt")]
    pub scanned_at: i64,
    #[serde(rename = "minUnit")]
    pub min_unit: i64,
    #[serde(rename = "listings", skip_serializing_if = "Option::is_none")]
    pub listings: Option<i64>,
    #[serde(rename = "totalQty", skip_serializing_if = "Option::is_none")]
    pub total_qty: Option<i64>,
    #[serde(rename = "levels", skip_serializing_if = "Option::is_none")]
    pub levels: Option<Vec<BookLevel>>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OwnedLot {
    #[serde(rename = "auctionID")]
    pub auction_id: i64,
    #[serde(rename = "itemID")]
    pub item_id: i64,
    #[serde(rename = "isCommodity")]
    pub is_commodity: bool,
    pub quantity: i64,
    #[serde(rename = "unitPrice")]
    pub unit_price: i64,
    #[serde(rename = "expiresAt", skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(rename = "char")]
    pub character: String,
    #[serde(skip_serializing)]
    pub region: String,
    #[serde(rename = "seenAt")]
    pub seen_at: i64,
    #[serde(rename = "cancelledAt", skip_serializing_if = "Option::is_none")]
    pub cancelled_at: Option<i64>,
    /// Not part of the retail upload body; the Forever owned-lots upload sends it in its own wire type.
    #[serde(skip_serializing)]
    pub rivals: Option<LotRivals>,
}

/// What the addon last read of other sellers' listings of the lot's item (addon 0.39.0): when,
/// their cheapest unit price (none when only the player's own listings were there), and their
/// units priced below and exactly at the lot's own unit price.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LotRivals {
    #[serde(rename = "rivalAt")]
    pub at: i64,
    #[serde(rename = "rivalUnit", skip_serializing_if = "Option::is_none")]
    pub unit: Option<i64>,
    #[serde(rename = "rivalAhead")]
    pub ahead: i64,
    #[serde(rename = "rivalTied")]
    pub tied: i64,
}

/// A reading needs its time and both counts; a part one cannot do without leaves out all of it.
fn lot_rivals(row: &Table) -> Option<LotRivals> {
    Some(LotRivals {
        at: opt_exact_int(row, "rivalAt")?,
        unit: opt_exact_int(row, "rivalUnit"),
        ahead: opt_exact_int(row, "rivalAhead")?,
        tied: opt_exact_int(row, "rivalTied")?,
    })
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct GoldPoint {
    #[serde(rename = "char")]
    pub character: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    pub copper: i64,
    pub at: i64,
    /// "Alliance" or "Horde" when the addon build wrote it; not part of the retail upload body.
    #[serde(skip_serializing)]
    pub faction: Option<String>,
}

/// One row of `GoldCapDB.itemNames`: what the game client said about an item
/// the site could not name. Field names are the API's (routes/item-names.ts).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ItemNameReport {
    #[serde(rename = "itemID")]
    pub item_id: i64,
    pub name: String,
    pub locale: String,
    pub at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<i64>,
    #[serde(rename = "classID", skip_serializing_if = "Option::is_none")]
    pub class_id: Option<i64>,
    #[serde(rename = "subclassID", skip_serializing_if = "Option::is_none")]
    pub subclass_id: Option<i64>,
    #[serde(rename = "className", skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    #[serde(rename = "subclassName", skip_serializing_if = "Option::is_none")]
    pub subclass_name: Option<String>,
    #[serde(rename = "sellPrice", skip_serializing_if = "Option::is_none")]
    pub sell_price: Option<i64>,
    #[serde(rename = "itemLevel", skip_serializing_if = "Option::is_none")]
    pub item_level: Option<i64>,
    #[serde(rename = "requiredLevel", skip_serializing_if = "Option::is_none")]
    pub required_level: Option<i64>,
    #[serde(rename = "stackCount", skip_serializing_if = "Option::is_none")]
    pub stack_count: Option<i64>,
    #[serde(rename = "iconFileID", skip_serializing_if = "Option::is_none")]
    pub icon_file_id: Option<i64>,
    #[serde(rename = "bindType", skip_serializing_if = "Option::is_none")]
    pub bind_type: Option<i64>,
    #[serde(rename = "expansionID", skip_serializing_if = "Option::is_none")]
    pub expansion_id: Option<i64>,
}

/// `GoldCapDB.client`: which game client wrote this file. Stamped by the addon on every
/// load (Core/Game.lua). A file written before the stamp existed has none and is read as
/// retail, exactly as before.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientPassport {
    pub interface: i64,
    pub build: String,
    /// `GoldCapDB.client.regionId`: the game's region id. Only the Forever ledger sends it; the
    /// header (and so every retail request) is unchanged.
    pub region_id: Option<i64>,
}

/// Retail's interface numbers are six digits; every other WoW client is below
/// (Classic Era 11508, Anniversary 20505, MoP Classic 50500, Forever 16001).
pub const RETAIL_MIN_INTERFACE: i64 = 100_000;

impl ClientPassport {
    pub fn is_retail(&self) -> bool {
        self.interface >= RETAIL_MIN_INTERFACE
    }
    pub fn header_value(&self) -> String {
        format!("{}/{}", self.interface, self.build)
    }
}

/// Matches the API's `^\d{1,7}$` on the interface half of the header.
fn is_valid_passport_interface(interface: i64) -> bool {
    (1..=9_999_999).contains(&interface)
}

/// Matches the API's `^\d+(\.\d+){0,5}$` on the build half of the header: 1 to 6
/// dot-separated groups, each non-empty and all ASCII digits. No regex crate needed.
pub(crate) fn is_valid_passport_build(build: &str) -> bool {
    let groups: Vec<&str> = build.split('.').collect();
    !groups.is_empty()
        && groups.len() <= 6
        && groups
            .iter()
            .all(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LedgerData {
    pub entries: Vec<LedgerEntry>,
    pub gold: Vec<GoldPoint>,
    pub observations: Vec<LiveObservation>,
    pub item_names: Vec<ItemNameReport>,
    pub owned_lots: Vec<OwnedLot>,
    pub client: Option<ClientPassport>,
}

/// Every `WTF/Account/<ACCOUNT>/SavedVariables/GoldCap.lua` on disk. One per
/// Battle.net account on this machine — a player with two accounts has two
/// separate ledgers and both are theirs.
pub fn saved_variables_paths(wow_retail_path: &Path) -> Vec<PathBuf> {
    let account_root = wow_retail_path.join("WTF").join("Account");
    let Ok(accounts) = std::fs::read_dir(&account_root) else {
        return Vec::new();
    };
    accounts
        .flatten()
        .map(|a| a.path().join("SavedVariables").join("GoldCap.lua"))
        .filter(|p| p.is_file())
        .collect()
}

/// The row's `faction`, kept only when it is one of the two the site knows.
fn faction(row: &Table) -> Option<String> {
    opt_string(row, "faction").filter(|f| f == "Alliance" || f == "Horde")
}

pub(crate) fn opt_string(t: &Table, key: &str) -> Option<String> {
    match t.get::<Value>(key) {
        Ok(Value::String(s)) => s.to_str().ok().map(|s| s.to_string()),
        _ => None,
    }
}

pub(crate) fn opt_int(t: &Table, key: &str) -> Option<i64> {
    match t.get::<Value>(key) {
        Ok(Value::Integer(i)) => Some(i),
        Ok(Value::Number(n)) => Some(n as i64),
        _ => None,
    }
}

pub(crate) fn opt_exact_int(t: &Table, key: &str) -> Option<i64> {
    match t.get::<Value>(key) {
        Ok(Value::Integer(i)) => Some(i),
        Ok(Value::Number(n))
            if n.is_finite() && n.fract() == 0.0 && n > i64::MIN as f64 && n < i64::MAX as f64 =>
        {
            Some(n as i64)
        }
        _ => None,
    }
}

pub(crate) fn flag(t: &Table, key: &str) -> bool {
    matches!(t.get::<Value>(key), Ok(Value::Boolean(true)))
}

fn opt_string_sequence(t: &Table, key: &str) -> Option<Vec<String>> {
    let Ok(Value::Table(values)) = t.get::<Value>(key) else {
        return None;
    };

    values
        .sequence_values::<Value>()
        .map(|value| match value {
            Ok(Value::String(value)) => value.to_str().ok().map(|value| value.to_string()),
            _ => None,
        })
        .collect()
}

// The upload API accepts decision evidence only as a complete seven-field
// group. A legacy row has no evidence, but a partial group would reject the
// whole batch, so any absent or malformed member makes this group absent.
fn decision_evidence(t: &Table) -> Option<DecisionEvidence> {
    const MAX_COPPER: i64 = 1_000_000_000_000_000;
    let decision_version = opt_exact_int(t, "decisionVersion")?;
    let decision_status = opt_string(t, "decisionStatus")?;
    let decision_reasons = opt_string_sequence(t, "decisionReasons")?;
    let stress_unit = opt_exact_int(t, "stressUnit")?;
    let expected_profit = opt_exact_int(t, "expectedProfit")?;
    let recommended_quantity = opt_exact_int(t, "recommendedQuantity")?;
    let source_at = opt_exact_int(t, "sourceAt")?;

    if !(1..=32_767).contains(&decision_version)
        || !matches!(decision_status.as_str(), "SAFE" | "WATCH" | "AVOID")
        || decision_reasons.len() > 32
        || decision_reasons
            .iter()
            .any(|reason| reason.is_empty() || reason.encode_utf16().count() > 64)
        || !(0..=MAX_COPPER).contains(&stress_unit)
        || !(0..=MAX_COPPER).contains(&expected_profit)
        || recommended_quantity <= 0
        || source_at <= 0
    {
        return None;
    }

    Some(DecisionEvidence {
        decision_version,
        decision_status,
        decision_reasons,
        stress_unit,
        expected_profit,
        recommended_quantity,
        source_at,
    })
}

// The upload API takes `runCode` only on a `goldcap_buy` row and only in the
// shape it published (`/^[a-z0-9]{8}$/`); anything else rejects the entire
// batch, which would strand every other row in it. Same reasoning as
// decision_evidence above: an out-of-contract field is dropped, the row is
// kept.
fn buy_run_code(t: &Table, source: &str) -> Option<String> {
    if source != "goldcap_buy" {
        return None;
    }
    let code = opt_string(t, "runCode")?;
    let well_formed = code.len() == 8
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    well_formed.then_some(code)
}

/// Bounded book levels. Any malformed element clears the whole list —
/// a partial book misleads more than an absent one (mirrors the
/// all-or-nothing rule decision_evidence already applies).
fn opt_levels(row: &Table) -> Option<Vec<BookLevel>> {
    let Ok(Value::Table(list)) = row.get::<Value>("levels") else {
        return None;
    };
    let mut out = Vec::new();
    for value in list.sequence_values::<Value>().flatten() {
        let Value::Table(level) = value else {
            return None;
        };
        let (Some(unit), Some(qty)) = (opt_exact_int(&level, "unit"), opt_exact_int(&level, "qty"))
        else {
            return None;
        };
        out.push(BookLevel { unit, qty });
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// `GoldCapDB.client`, or None. Anything unreadable is "no passport", never an error: a damaged
/// stamp must not cost the player their ledger upload. The shape accepted here must match what
/// the API accepts (interface `^\d{1,7}$`, build `^\d+(\.\d+){0,5}$`): a passport the server
/// would reject as malformed is worse than no passport at all. A bad stamp like
/// `build = "12.1.0-ptr"` would 400 and stall every upload from that file.
pub(crate) fn read_client(db: &Table) -> Option<ClientPassport> {
    let Ok(Value::Table(client)) = db.get::<Value>("client") else {
        return None;
    };
    let interface = opt_int(&client, "interface")?;
    let build = opt_string(&client, "build")?.trim().to_string();
    if !is_valid_passport_interface(interface) || !is_valid_passport_build(&build) {
        return None;
    }
    let region_id = opt_int(&client, "regionId").filter(|id| *id > 0);
    Some(ClientPassport { interface, build, region_id })
}

/// Evaluates the file in a VM with NO standard library, so the "code" in it can
/// only build tables — it cannot open a file, spawn a process or reach the
/// network even if a hostile file tried.
pub fn parse_saved_variables(lua_source: &str) -> Result<LedgerData, String> {
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).map_err(|e| e.to_string())?;
    lua.load(lua_source).exec().map_err(|e| e.to_string())?;

    let Ok(Value::Table(db)) = lua.globals().get::<Value>("GoldCapDB") else {
        return Ok(LedgerData::default());
    };

    let mut data = LedgerData { client: read_client(&db), ..LedgerData::default() };

    if let Ok(Value::Table(ledger)) = db.get::<Value>("ledger") {
        for row in ledger.sequence_values::<Table>().flatten() {
            // key/kind/source/qty/total/at are the fields an upload cannot do
            // without: no key means no dedupe, and a row that can't be deduped
            // would land again on every single sync.
            let (Some(key), Some(kind), Some(source), Some(qty), Some(total), Some(at)) = (
                opt_string(&row, "key"),
                opt_string(&row, "kind"),
                opt_string(&row, "source"),
                opt_int(&row, "qty"),
                opt_int(&row, "total"),
                opt_int(&row, "at"),
            ) else {
                continue;
            };
            let evidence = decision_evidence(&row);
            let run_code = buy_run_code(&row, &source);
            data.entries.push(LedgerEntry {
                key,
                kind,
                source,
                item_id: opt_int(&row, "itemID"),
                item_name: opt_string(&row, "itemName"),
                qty,
                total,
                cut: opt_int(&row, "cut").unwrap_or(0),
                deposit: opt_int(&row, "deposit").unwrap_or(0),
                pending: flag(&row, "pending"),
                mv: opt_int(&row, "mv"),
                at,
                character: opt_string(&row, "char"),
                region: opt_string(&row, "region"),
                run_code,
                decision_version: evidence.as_ref().map(|e| e.decision_version),
                decision_status: evidence.as_ref().map(|e| e.decision_status.clone()),
                decision_reasons: evidence.as_ref().map(|e| e.decision_reasons.clone()),
                stress_unit: evidence.as_ref().map(|e| e.stress_unit),
                expected_profit: evidence.as_ref().map(|e| e.expected_profit),
                recommended_quantity: evidence.as_ref().map(|e| e.recommended_quantity),
                source_at: evidence.as_ref().map(|e| e.source_at),
                faction: faction(&row),
            });
        }
    }

    if let Ok(Value::Table(gold)) = db.get::<Value>("gold") {
        for row in gold.sequence_values::<Table>().flatten() {
            let (Some(character), Some(copper), Some(at)) = (
                opt_string(&row, "char"),
                opt_int(&row, "copper"),
                opt_int(&row, "at"),
            ) else {
                continue;
            };
            data.gold.push(GoldPoint {
                character,
                region: opt_string(&row, "region"),
                copper,
                at,
                faction: faction(&row),
            });
        }
    }

    if let Ok(Value::Table(observations)) = db.get::<Value>("liveObservations") {
        for row in observations.sequence_values::<Table>().flatten() {
            let (Some(item_id), Some(region), Some(scanned_at), Some(min_unit)) = (
                opt_exact_int(&row, "itemID"),
                opt_string(&row, "region"),
                opt_exact_int(&row, "scannedAt"),
                opt_exact_int(&row, "minUnit"),
            ) else {
                continue;
            };
            data.observations.push(LiveObservation {
                item_id,
                region,
                scanned_at,
                min_unit,
                listings: opt_exact_int(&row, "listings"),
                total_qty: opt_exact_int(&row, "totalQty"),
                levels: opt_levels(&row),
            });
        }
    }

    if let Ok(Value::Table(owned_lots)) = db.get::<Value>("ownedLots") {
        for row in owned_lots.sequence_values::<Table>().flatten() {
            let (
                Some(auction_id),
                Some(item_id),
                Some(quantity),
                Some(unit_price),
                Some(character),
                Some(region),
                Some(seen_at),
            ) = (
                opt_exact_int(&row, "auctionID"),
                opt_exact_int(&row, "itemID"),
                opt_exact_int(&row, "quantity"),
                opt_exact_int(&row, "unitPrice"),
                opt_string(&row, "char"),
                opt_string(&row, "region"),
                opt_exact_int(&row, "seenAt"),
            )
            else {
                continue;
            };
            data.owned_lots.push(OwnedLot {
                auction_id,
                item_id,
                is_commodity: flag(&row, "isCommodity"),
                quantity,
                unit_price,
                expires_at: opt_exact_int(&row, "expiresAt"),
                character,
                region,
                seen_at,
                cancelled_at: opt_exact_int(&row, "cancelledAt"),
                rivals: lot_rivals(&row),
            });
        }
    }

    if let Ok(Value::Table(names)) = db.get::<Value>("itemNames") {
        for (key, row) in names.pairs::<Value, Table>().flatten() {
            let item_id = match key {
                Value::Integer(i) if i > 0 => i,
                Value::Number(n) if n.is_finite() && n.fract() == 0.0 && n > 0.0 => n as i64,
                _ => continue,
            };
            let (Some(name), Some(locale), Some(at)) = (
                opt_string(&row, "n"),
                opt_string(&row, "l"),
                opt_exact_int(&row, "at"),
            ) else {
                continue;
            };
            data.item_names.push(ItemNameReport {
                item_id,
                name,
                locale,
                at,
                quality: opt_exact_int(&row, "q"),
                class_id: opt_exact_int(&row, "c"),
                subclass_id: opt_exact_int(&row, "sc"),
                class_name: opt_string(&row, "ct"),
                subclass_name: opt_string(&row, "sct"),
                sell_price: opt_exact_int(&row, "sp"),
                item_level: opt_exact_int(&row, "il"),
                required_level: opt_exact_int(&row, "ml"),
                stack_count: opt_exact_int(&row, "st"),
                icon_file_id: opt_exact_int(&row, "ic"),
                bind_type: opt_exact_int(&row, "b"),
                expansion_id: opt_exact_int(&row, "e"),
            });
        }
        // pairs() order is arbitrary; sort so batches and fingerprints are stable.
        data.item_names
            .sort_by_key(|r| (r.item_id, r.locale.clone()));
    }

    Ok(data)
}

/// The latest reading of one place: every item it held and when the addon looked. `full` says the
/// addon saw the whole place, so anything missing from it is no longer there.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HoldingReading {
    pub holder: String,
    pub place: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    pub read_at: i64,
    pub full: bool,
    pub items: Vec<(i64, i64)>,
}

/// One mail the player sent with items attached.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSend {
    pub from: String,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    pub at: i64,
    pub items: Vec<(i64, i64)>,
}

/// `GoldCapDB.holdings`, flattened to the site's rows: readings by (holder, place, region), sends by
/// time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Holdings {
    pub readings: Vec<HoldingReading>,
    pub sends: Vec<MailSend>,
    pub client: Option<ClientPassport>,
}

/// A character's own places; the warband and a guild bank are holders of their own.
const CHARACTER_PLACES: [&str; 4] = ["bags", "bank", "mail", "auctions"];
const MAX_COUNT: i64 = 2_147_483_647;
const MAX_HOLDER_CHARS: usize = 96;
const MAX_SEND_ITEMS: usize = 16;

fn holder_name(name: &str) -> bool {
    (1..=MAX_HOLDER_CHARS).contains(&name.encode_utf16().count())
}

/// `{ [itemID] = count }` in id order, or None when any one item is not a whole id and count the
/// site takes: a reading missing an item would say the player no longer has it.
fn holding_items(t: &Table) -> Option<Vec<(i64, i64)>> {
    let Ok(Value::Table(items)) = t.get::<Value>("items") else { return None };
    let mut out = std::collections::BTreeMap::new();
    for pair in items.pairs::<Value, Value>() {
        let (key, count) = pair.ok()?;
        let count = match count {
            Value::Integer(i) => i,
            Value::Number(n) if n.fract() == 0.0 && n.abs() <= MAX_COUNT as f64 => n as i64,
            _ => return None,
        };
        if !(1..=MAX_COUNT).contains(&count) {
            return None;
        }
        out.insert(crate::forever::item_id(&key)?, count);
    }
    Some(out.into_iter().collect())
}

fn read_at(t: &Table) -> Option<i64> {
    opt_exact_int(t, "at").filter(|at| *at > 0)
}

fn place_reading(t: &Table, holder: &str, place: &str, region: Option<String>) -> Option<HoldingReading> {
    Some(HoldingReading {
        holder: holder.to_string(),
        place: place.to_string(),
        region,
        read_at: read_at(t)?,
        full: flag(t, "full"),
        items: holding_items(t)?,
    })
}

/// A guild bank as one reading: its tabs' items summed, dated by its oldest tab.
fn guild_reading(t: &Table, guild: &str) -> Option<HoldingReading> {
    let Ok(Value::Table(tabs)) = t.get::<Value>("tabs") else { return None };
    let mut items = std::collections::BTreeMap::<i64, i64>::new();
    let mut oldest: Option<i64> = None;
    for tab in tabs.pairs::<Value, Value>() {
        let (_, Value::Table(tab)) = tab.ok()? else { return None };
        let at = read_at(&tab)?;
        oldest = Some(oldest.map_or(at, |o| o.min(at)));
        for (id, count) in holding_items(&tab)? {
            let sum = items.entry(id).or_insert(0);
            *sum = sum.checked_add(count).filter(|s| *s <= MAX_COUNT)?;
        }
    }
    Some(HoldingReading {
        holder: guild.to_string(),
        place: "guild".into(),
        region: opt_string(t, "region"),
        read_at: oldest?,
        full: flag(t, "full"),
        items: items.into_iter().collect(),
    })
}

fn mail_send(t: &Table) -> Option<MailSend> {
    let (from, to) = (opt_string(t, "from")?, opt_string(t, "to")?);
    let items = holding_items(t)?;
    if !(holder_name(&from) && holder_name(&to) && (1..=MAX_SEND_ITEMS).contains(&items.len())) {
        return None;
    }
    Some(MailSend { from, to, region: opt_string(t, "region"), at: read_at(t)?, items })
}

/// Every (key, table) of a `{ [name] = { ... } }` map whose key is a holder name the site takes.
fn named_tables(t: &Table, key: &str) -> Vec<(String, Table)> {
    let Ok(Value::Table(map)) = t.get::<Value>(key) else { return Vec::new() };
    map.pairs::<String, Table>().flatten().filter(|(name, _)| holder_name(name)).collect()
}

/// `GoldCapDB.holdings` as the site's rows, read in the same sealed VM as `parse_saved_variables`.
/// None without the section, or with a store version other than 1.
pub fn parse_holdings(lua_source: &str) -> Result<Option<Holdings>, String> {
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).map_err(|e| e.to_string())?;
    lua.load(lua_source).exec().map_err(|e| e.to_string())?;
    let Ok(Value::Table(db)) = lua.globals().get::<Value>("GoldCapDB") else { return Ok(None) };
    let Ok(Value::Table(store)) = db.get::<Value>("holdings") else { return Ok(None) };
    if opt_exact_int(&store, "v") != Some(1) {
        return Ok(None);
    }

    let mut readings = Vec::new();
    for (name, character) in named_tables(&store, "chars") {
        let region = opt_string(&character, "region");
        for place in CHARACTER_PLACES {
            if let Ok(Value::Table(t)) = character.get::<Value>(place) {
                readings.extend(place_reading(&t, &name, place, region.clone()));
            }
        }
    }
    // `warband = { [region] = P }`: one warband bank per region, its region the key.
    if let Ok(Value::Table(banks)) = store.get::<Value>("warband") {
        for (region, t) in banks.pairs::<String, Table>().flatten() {
            readings.extend(place_reading(&t, "warband", "warband", Some(region)));
        }
    }
    for (name, guild) in named_tables(&store, "guilds") {
        readings.extend(guild_reading(&guild, &name));
    }
    readings.sort_by(|a, b| (&a.holder, &a.place, &a.region).cmp(&(&b.holder, &b.place, &b.region)));

    let mut sends: Vec<MailSend> = match store.get::<Value>("sends") {
        Ok(Value::Table(list)) => list.sequence_values::<Table>().flatten().filter_map(|t| mail_send(&t)).collect(),
        _ => Vec::new(),
    };
    sends.sort_by(|a, b| (a.at, &a.from, &a.to).cmp(&(b.at, &b.from, &b.to)));

    Ok(Some(Holdings { readings, sends, client: read_client(&db) }))
}

/// One lot of `GoldCapDB.acquisitionTransfers.lots` (addon 0.51.0): the cost of units a
/// character mailed away, parked until the character it went to books it. `key` books it once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferLot {
    pub key: String,
    pub from: String,
    pub to: String,
    pub region: String,
    pub item_id: i64,
    pub position_key: String,
    pub item_name: Option<String>,
    pub qty: i64,
    /// Copper for all `qty` units. 0 is a lot: units worth under a copper each.
    pub total: i64,
    pub acquired_at: i64,
    pub source: String,
    /// When the mail went.
    pub at: i64,
}

/// One file's `GoldCapDB.acquisitionTransfers`: the lots its characters parked, the keys of lots
/// its characters booked (`claimed`), and the file's passport, which says which game it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transfers {
    pub lots: Vec<TransferLot>,
    pub claimed: std::collections::BTreeSet<String>,
    pub client: Option<ClientPassport>,
}

/// Every field but `itemName` is required: strings that are not empty, whole numbers, `itemID`
/// and `qty` above 0 and `total` not below 0. One field off drops this lot alone.
fn transfer_lot(t: &Table) -> Option<TransferLot> {
    let text = |key: &str| opt_string(t, key).filter(|s| !s.is_empty());
    Some(TransferLot {
        key: text("key")?,
        from: text("from")?,
        to: text("to")?,
        region: text("region")?,
        item_id: opt_exact_int(t, "itemID").filter(|id| *id > 0)?,
        position_key: text("positionKey")?,
        item_name: text("itemName"),
        qty: opt_exact_int(t, "qty").filter(|q| *q > 0)?,
        total: opt_exact_int(t, "total").filter(|c| *c >= 0)?,
        acquired_at: opt_exact_int(t, "acquiredAt")?,
        source: text("source")?,
        at: opt_exact_int(t, "at")?,
    })
}

/// `GoldCapDB.acquisitionTransfers`, read in the same sealed VM as `parse_saved_variables`. A
/// store whose `v` is not 1 is read as no store: neither its lots nor its claims count. `refused`
/// is the addon's own and is not read. Lots come out in (`at`, `key`) order.
pub fn parse_transfers(lua_source: &str) -> Result<Transfers, String> {
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).map_err(|e| e.to_string())?;
    lua.load(lua_source).exec().map_err(|e| e.to_string())?;
    let Ok(Value::Table(db)) = lua.globals().get::<Value>("GoldCapDB") else { return Ok(Transfers::default()) };
    let mut out = Transfers { client: read_client(&db), ..Transfers::default() };
    let Ok(Value::Table(store)) = db.get::<Value>("acquisitionTransfers") else { return Ok(out) };
    if opt_exact_int(&store, "v") != Some(1) {
        return Ok(out);
    }
    // Every table value, not just the sequence: a hole or a stray entry costs only itself.
    if let Ok(Value::Table(lots)) = store.get::<Value>("lots") {
        for (_, lot) in lots.pairs::<Value, Value>().flatten() {
            if let Value::Table(lot) = lot {
                out.lots.extend(transfer_lot(&lot));
            }
        }
    }
    if let Ok(Value::Table(claimed)) = store.get::<Value>("claimed") {
        for (key, _) in claimed.pairs::<Value, Value>().flatten() {
            if let Value::String(key) = key {
                out.claimed.extend(key.to_str().ok().map(|k| k.to_string()));
            }
        }
    }
    out.lots.sort_by(|a, b| (a.at, &a.key).cmp(&(b.at, &b.key)));
    Ok(out)
}

/// A file the retail install's `AppData.lua` takes lots from: one with a retail passport, or none
/// (a file under `_retail_` from before the passport), as the retail uploads read it.
pub fn is_retail_file(client: Option<&ClientPassport>) -> bool {
    client.map_or(true, ClientPassport::is_retail)
}

/// A file a WoW: Forever install's `AppData.lua` takes lots from: only one with a Forever
/// passport. Item ids overlap between the games, so a lot never crosses to the other one.
pub fn is_forever_file(client: Option<&ClientPassport>) -> bool {
    client.is_some_and(|p| crate::forever::is_forever_interface(p.interface))
}

/// The lots no file claimed, each key once (the first file by path wins), from the stores of the
/// files `same_game` accepts. A file of the other game counts for nothing, its claims included.
fn unclaimed(mut stores: Vec<(PathBuf, Transfers)>, same_game: fn(Option<&ClientPassport>) -> bool) -> Vec<TransferLot> {
    stores.retain(|(_, s)| same_game(s.client.as_ref()));
    stores.sort_by(|a, b| a.0.cmp(&b.0));
    let claimed: std::collections::BTreeSet<&str> =
        stores.iter().flat_map(|(_, s)| s.claimed.iter().map(String::as_str)).collect();
    let mut lots: std::collections::BTreeMap<&str, &TransferLot> = std::collections::BTreeMap::new();
    for lot in stores.iter().flat_map(|(_, s)| &s.lots) {
        if !claimed.contains(lot.key.as_str()) {
            lots.entry(lot.key.as_str()).or_insert(lot);
        }
    }
    let mut out: Vec<TransferLot> = lots.into_values().cloned().collect();
    out.sort_by(|a, b| (a.at, &a.key).cmp(&(b.at, &b.key)));
    out
}

type TransfersCache = std::collections::HashMap<PathBuf, ((i64, u64), Transfers)>;

/// (SavedVariables path, its (mtime, length)) to what `parse_transfers` made of it, for the life
/// of the process: a tick where no save changed parses nothing.
fn transfers_cache() -> &'static std::sync::Mutex<TransfersCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<TransfersCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// `parse_transfers` of one file. A file that cannot be read or parsed right now (WoW writing
/// it) is skipped this time and not remembered, so the next write reads it again.
fn read_transfers(file: &Path) -> Option<Transfers> {
    let stamp = crate::forever::file_stamp(file)?;
    let cached = transfers_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(file)
        .filter(|(s, _)| *s == stamp)
        .map(|(_, t)| t.clone());
    if cached.is_some() {
        return cached;
    }
    let parsed = parse_transfers(&std::fs::read_to_string(file).ok()?).ok()?;
    transfers_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(file.to_path_buf(), (stamp, parsed.clone()));
    Some(parsed)
}

/// What one install's `AppData.lua` carries between its WoW accounts: the lots parked in `files`
/// (that install's `GoldCap.lua`, one per account) that no file of the same game has claimed.
/// Local only. Never fails: a file it cannot read gives nothing, and the prices are written as
/// ever.
pub fn unclaimed_transfers(files: &[PathBuf], same_game: fn(Option<&ClientPassport>) -> bool) -> Vec<TransferLot> {
    let stores = files.iter().filter_map(|f| Some((f.clone(), read_transfers(f)?))).collect();
    unclaimed(stores, same_game)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOLDINGS_FILE: &str = include_str!("../tests/fixtures/GoldCap-holdings.lua");

    #[test]
    fn holdings_flatten_places_warband_and_guild() {
        let h = parse_holdings(HOLDINGS_FILE).unwrap().expect("a holdings section");
        let keys: Vec<(&str, &str)> = h.readings.iter().map(|r| (r.holder.as_str(), r.place.as_str())).collect();
        assert_eq!(
            keys,
            vec![
                ("Aiyana-Dentarg", "auctions"),
                ("Aiyana-Dentarg", "bags"),
                ("Aiyana-Dentarg", "bank"),
                ("Aiyana-Dentarg", "mail"),
                ("Bjorn-Dentarg", "auctions"),
                ("Bjorn-Dentarg", "bags"),
                ("Bjorn-Dentarg", "bank"),
                ("Bjorn-Dentarg", "mail"),
                ("Goldmakers-Dentarg", "guild"),
                ("warband", "warband"),
            ]
        );
        let bags = &h.readings[1];
        assert_eq!(bags.region.as_deref(), Some("eu"));
        assert_eq!((bags.read_at, bags.full), (1794600000, true));
        assert_eq!(bags.items, vec![(2589, 40), (190320, 12)]);
        assert!(h.readings[0].items.is_empty(), "an empty place is a reading too");

        let guild = &h.readings[8];
        assert_eq!(guild.items, vec![(2589, 150), (7676, 1)], "summed over its tabs");
        assert_eq!((guild.read_at, guild.full), (1794580000, false), "its oldest tab's time");
        // The addon keys the warband bank by region; the row carries that region.
        assert_eq!(
            serde_json::to_value(&h.readings[9]).unwrap(),
            serde_json::json!({ "holder": "warband", "place": "warband", "region": "eu", "readAt": 1794599000, "full": true, "items": [[2589, 60], [190320, 1000]] })
        );

        assert_eq!(h.sends.len(), 1);
        assert_eq!(
            serde_json::to_value(&h.sends[0]).unwrap(),
            serde_json::json!({ "from": "Aiyana-Dentarg", "to": "Bjorn-Dentarg", "region": "eu", "at": 1794597000, "items": [[190320, 20]] })
        );
        assert_eq!(
            serde_json::to_value(bags).unwrap(),
            serde_json::json!({ "holder": "Aiyana-Dentarg", "place": "bags", "region": "eu", "readAt": 1794600000, "full": true, "items": [[2589, 40], [190320, 12]] })
        );
        assert!(h.client.unwrap().is_retail());
    }

    #[test]
    fn a_reading_with_one_bad_item_is_dropped_whole() {
        for bad in ["[190320] = 0", "[190320] = 1.5", "[190320] = \"x\"", "[0] = 4", "[\"x\"] = 4", "[190320] = 2147483648"] {
            let src = HOLDINGS_FILE.replacen("[190320] = 12", bad, 1);
            let h = parse_holdings(&src).unwrap().unwrap();
            assert_eq!(h.readings.len(), 9, "{bad}");
            assert!(!h.readings.iter().any(|r| r.holder == "Aiyana-Dentarg" && r.place == "bags"), "{bad}");
        }
        // One bad tab drops the whole guild; one bad item the warband of its region; one bad
        // attachment the whole send.
        let src = HOLDINGS_FILE.replacen("[7676] = 1,", "[7676] = -1,", 1);
        assert_ne!(src, HOLDINGS_FILE);
        assert!(!parse_holdings(&src).unwrap().unwrap().readings.iter().any(|r| r.place == "guild"));
        let src = HOLDINGS_FILE.replacen("[2589] = 60,", "[2589] = 0,", 1);
        assert_ne!(src, HOLDINGS_FILE);
        assert!(!parse_holdings(&src).unwrap().unwrap().readings.iter().any(|r| r.place == "warband"));
        let src = HOLDINGS_FILE.replacen("[190320] = 20,", "[190320] = 0,", 1);
        assert_ne!(src, HOLDINGS_FILE);
        assert!(parse_holdings(&src).unwrap().unwrap().sends.is_empty());
    }

    #[test]
    fn no_holdings_section_is_none() {
        assert_eq!(parse_holdings(REAL_FILE).unwrap(), None);
        assert_eq!(parse_holdings("SomethingElse = {}").unwrap(), None);
        assert!(parse_holdings("GoldCapDB = {{{").is_err());
    }

    #[test]
    fn a_newer_store_is_none() {
        assert_eq!(parse_holdings(&HOLDINGS_FILE.replacen("[\"v\"] = 1,", "[\"v\"] = 2,", 1)).unwrap(), None);
        assert_eq!(parse_holdings(&HOLDINGS_FILE.replacen("[\"v\"] = 1,", "", 1)).unwrap(), None);
    }

    /// A real SavedVariables file written by the live game, with the character
    /// name and balances swapped out. Structure — key order, nesting, the
    /// control characters inside `key`, the fields the addon does and doesn't
    /// write — is exactly what WoW produced.
    const REAL_FILE: &str = include_str!("../tests/fixtures/GoldCap.lua");

    #[test]
    fn the_fixture_still_has_the_windows_line_endings_the_game_writes() {
        // WoW writes SavedVariables with CRLF. An earlier version of this
        // fixture was copied through a text-mode read that silently converted
        // them, so the parser was being tested against bytes the game never
        // produces. Guarded here because a .gitattributes rule, an editor or
        // a well-meaning formatter could quietly undo it again.
        assert!(
            REAL_FILE.contains("\r\n"),
            "fixture lost its CRLF line endings"
        );
    }

    #[test]
    fn reads_a_real_savedvariables_file() {
        let data = parse_saved_variables(REAL_FILE).unwrap();
        assert_eq!(data.entries.len(), 2);
        assert_eq!(data.gold.len(), 5);
        assert_eq!(data.observations.len(), 2);
    }

    #[test]
    fn a_real_observation_carries_its_levels_and_a_minimal_one_does_not() {
        let data = parse_saved_variables(REAL_FILE).unwrap();
        let full = data
            .observations
            .iter()
            .find(|o| o.item_id == 190320)
            .unwrap();
        assert_eq!(full.region, "eu");
        assert_eq!(full.scanned_at, 1786145400);
        assert_eq!(full.min_unit, 8000);
        assert_eq!(full.listings, Some(4));
        assert_eq!(full.total_qty, Some(9));
        let levels = full.levels.as_ref().unwrap();
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0], BookLevel { unit: 8000, qty: 3 });
        assert_eq!(levels[1], BookLevel { unit: 8500, qty: 6 });

        let minimal = data
            .observations
            .iter()
            .find(|o| o.item_id == 7676)
            .unwrap();
        assert_eq!(minimal.min_unit, 12000);
        assert_eq!(minimal.listings, None);
        assert_eq!(minimal.total_qty, None);
        assert_eq!(minimal.levels, None);
    }

    #[test]
    fn a_real_sale_has_a_name_and_no_item_id() {
        let data = parse_saved_variables(REAL_FILE).unwrap();
        let sale = data.entries.iter().find(|e| e.kind == "sale").unwrap();

        assert_eq!(sale.source, "mail");
        assert_eq!(sale.item_name.as_deref(), Some("Carving Canine"));
        // The sale mail carries money, not the item, so there is no id to read
        // — the server resolves the name instead.
        assert_eq!(sale.item_id, None);
        assert_eq!(sale.qty, 14);
        assert_eq!(sale.total, 200_200);
        assert_eq!(sale.cut, 10_010); // exactly the auction house's 5%
        assert_eq!(sale.deposit, 5_250);
        assert!(!sale.pending);
        assert_eq!(sale.character.as_deref(), Some("Testchar-Dentarg"));
        assert_eq!(sale.region.as_deref(), Some("eu"));
    }

    #[test]
    fn a_real_buy_does_carry_its_item_id() {
        let data = parse_saved_variables(REAL_FILE).unwrap();
        let buy = data.entries.iter().find(|e| e.kind == "buy").unwrap();

        assert_eq!(buy.item_id, Some(7676)); // Thistle Tea
        assert_eq!(buy.item_name.as_deref(), Some("Thistle Tea"));
        assert_eq!(buy.qty, 1);
        assert_eq!(buy.total, 27_500);
        assert_eq!(buy.cut, 0);
    }

    #[test]
    fn the_dedupe_key_survives_its_control_characters() {
        // EntryKey joins fields with \1. It has to reach the server byte for
        // byte or idempotency breaks and every sale lands twice.
        let data = parse_saved_variables(REAL_FILE).unwrap();
        let sale = data.entries.iter().find(|e| e.kind == "sale").unwrap();
        assert!(sale.key.contains('\u{1}'), "separator lost: {:?}", sale.key);
        assert_eq!(sale.key.split('\u{1}').count(), 8);
        assert!(sale
            .key
            .starts_with("Auction House\u{1}Carving Canine\u{1}"));
    }

    #[test]
    fn a_real_entry_survives_a_json_round_trip_under_the_addons_field_names() {
        // The wire format is the addon's own vocabulary, because the API's
        // zod schema was written against it.
        let data = parse_saved_variables(REAL_FILE).unwrap();
        let buy = data.entries.iter().find(|e| e.kind == "buy").unwrap();
        let json = serde_json::to_value(buy).unwrap();

        assert_eq!(json["itemID"], 7676);
        assert_eq!(json["itemName"], "Thistle Tea");
        assert_eq!(json["char"], "Testchar-Dentarg");
        assert_eq!(json["key"], buy.key.as_str());
        // Absent optional fields must not serialise as nulls — the API treats
        // an explicit null differently from a missing key.
        assert!(json.get("mv").is_none());
    }

    #[test]
    fn a_sniper_decision_preserves_the_exact_total_and_optional_evidence_on_the_wire() {
        let src = r#"
GoldCapDB = { ["ledger"] = {
    {
        ["key"] = "sniper-evidence", ["kind"] = "buy", ["source"] = "goldcap_sniper",
        ["itemID"] = 210930, ["qty"] = 2, ["total"] = 4321, ["at"] = 1785600000,
        ["decisionVersion"] = 2, ["decisionStatus"] = "WATCH",
        ["decisionReasons"] = { "roi_thin", "supply_tight" },
        ["stressUnit"] = 12500, ["expectedProfit"] = 85000,
        ["recommendedQuantity"] = 3, ["sourceAt"] = 1785600100,
    },
} }
"#;

        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.entries.len(), 1);
        let entry = &data.entries[0];
        assert_eq!(
            entry.total, 4321,
            "the quoted purchase total must remain exact"
        );
        let json = serde_json::to_value(entry).unwrap();

        assert_eq!(json["decisionVersion"], 2);
        assert_eq!(json["decisionStatus"], "WATCH");
        assert_eq!(
            json["decisionReasons"],
            serde_json::json!(["roi_thin", "supply_tight"])
        );
        assert_eq!(json["stressUnit"], 12500);
        assert_eq!(json["expectedProfit"], 85000);
        assert_eq!(json["recommendedQuantity"], 3);
        assert_eq!(json["sourceAt"], 1785600100);
    }

    #[test]
    fn a_malformed_decision_reason_element_clears_the_whole_evidence_group() {
        let src = r#"
GoldCapDB = { ["ledger"] = {
    {
        ["key"] = "bad-reason", ["kind"] = "buy", ["source"] = "goldcap_sniper",
        ["qty"] = 1, ["total"] = 99, ["at"] = 1785600000,
        ["decisionVersion"] = 1, ["decisionStatus"] = "SAFE",
        ["decisionReasons"] = { "roi_above_floor", 42 },
        ["stressUnit"] = 50, ["expectedProfit"] = 75,
        ["recommendedQuantity"] = 1, ["sourceAt"] = 1785600000,
    },
} }
"#;

        let data = parse_saved_variables(src).unwrap();
        assert_eq!(
            data.entries.len(),
            1,
            "bad optional evidence must not discard the ledger row"
        );
        let json = serde_json::to_value(&data.entries[0]).unwrap();
        assert_eq!(json["key"], "bad-reason");
        for key in [
            "decisionVersion",
            "decisionStatus",
            "decisionReasons",
            "stressUnit",
            "expectedProfit",
            "recommendedQuantity",
            "sourceAt",
        ] {
            assert!(json.get(key).is_none(), "malformed evidence leaked {key}");
        }
    }

    #[test]
    fn a_missing_decision_scalar_clears_the_whole_evidence_group() {
        let src = r#"
GoldCapDB = { ["ledger"] = {
    {
        ["key"] = "missing-scalar", ["kind"] = "buy", ["source"] = "goldcap_sniper",
        ["qty"] = 1, ["total"] = 99, ["at"] = 1785600000,
        ["decisionVersion"] = 1, ["decisionStatus"] = "SAFE",
        ["decisionReasons"] = { "roi_above_floor" },
        ["stressUnit"] = 50, ["recommendedQuantity"] = 1, ["sourceAt"] = 1785600000,
    },
} }
"#;

        let data = parse_saved_variables(src).unwrap();
        assert_eq!(
            data.entries.len(),
            1,
            "missing optional evidence must not discard the ledger row"
        );
        let json = serde_json::to_value(&data.entries[0]).unwrap();
        assert_eq!(json["key"], "missing-scalar");
        for key in [
            "decisionVersion",
            "decisionStatus",
            "decisionReasons",
            "stressUnit",
            "expectedProfit",
            "recommendedQuantity",
            "sourceAt",
        ] {
            assert!(json.get(key).is_none(), "incomplete evidence leaked {key}");
        }
    }

    #[test]
    fn a_malformed_decision_scalar_clears_the_whole_evidence_group() {
        let src = r#"
GoldCapDB = { ["ledger"] = {
    {
        ["key"] = "malformed-scalar", ["kind"] = "buy", ["source"] = "goldcap_sniper",
        ["qty"] = 1, ["total"] = 99, ["at"] = 1785600000,
        ["decisionVersion"] = 1, ["decisionStatus"] = "SAFE",
        ["decisionReasons"] = { "roi_above_floor" },
        ["stressUnit"] = 50, ["expectedProfit"] = "not-a-number",
        ["recommendedQuantity"] = 1, ["sourceAt"] = 1785600000,
    },
} }
"#;

        let data = parse_saved_variables(src).unwrap();
        assert_eq!(
            data.entries.len(),
            1,
            "malformed optional evidence must not discard the ledger row"
        );
        let json = serde_json::to_value(&data.entries[0]).unwrap();
        assert_eq!(json["key"], "malformed-scalar");
        for key in [
            "decisionVersion",
            "decisionStatus",
            "decisionReasons",
            "stressUnit",
            "expectedProfit",
            "recommendedQuantity",
            "sourceAt",
        ] {
            assert!(json.get(key).is_none(), "malformed evidence leaked {key}");
        }
    }

    #[test]
    fn semantically_invalid_decision_fields_clear_the_whole_evidence_group() {
        for (key, status, expected_profit) in [
            ("invalid-status", r#""UNSURE""#, "75"),
            ("fractional-profit", r#""SAFE""#, "75.5"),
        ] {
            let src = format!(
                r#"
GoldCapDB = {{ ["ledger"] = {{
    {{
        ["key"] = "{key}", ["kind"] = "buy", ["source"] = "goldcap_sniper",
        ["qty"] = 1, ["total"] = 99, ["at"] = 1785600000,
        ["decisionVersion"] = 1, ["decisionStatus"] = {status},
        ["decisionReasons"] = {{ "roi_above_floor" }},
        ["stressUnit"] = 50, ["expectedProfit"] = {expected_profit},
        ["recommendedQuantity"] = 1, ["sourceAt"] = 1785600000,
    }},
}} }}
"#
            );

            let data = parse_saved_variables(&src).unwrap();
            assert_eq!(
                data.entries.len(),
                1,
                "invalid evidence must not discard the ledger row"
            );
            let json = serde_json::to_value(&data.entries[0]).unwrap();
            for evidence_key in [
                "decisionVersion",
                "decisionStatus",
                "decisionReasons",
                "stressUnit",
                "expectedProfit",
                "recommendedQuantity",
                "sourceAt",
            ] {
                assert!(
                    json.get(evidence_key).is_none(),
                    "invalid evidence leaked {evidence_key}"
                );
            }
        }
    }

    #[test]
    fn a_legacy_entry_serializes_without_decision_evidence_keys() {
        let src = r#"
GoldCapDB = { ["ledger"] = {
    { ["key"] = "legacy", ["kind"] = "sale", ["source"] = "mail", ["qty"] = 1, ["total"] = 17, ["at"] = 1785600000 },
} }
"#;

        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.entries.len(), 1);
        assert_eq!(
            serde_json::to_value(&data.entries[0]).unwrap(),
            serde_json::json!({
                "key": "legacy",
                "kind": "sale",
                "source": "mail",
                "qty": 1,
                "total": 17,
                "cut": 0,
                "deposit": 0,
                "pending": false,
                "at": 1785600000,
            }),
        );
    }

    #[test]
    fn a_buy_run_purchase_carries_its_run_code_to_the_wire() {
        // The addon appends this row after a BUY-tab purchase; the site uses
        // the code to say which run a ledger row belongs to.
        let src = r#"
GoldCapDB = { ["ledger"] = {
    {
        ["key"] = "buyrun-1", ["kind"] = "buy", ["source"] = "goldcap_buy",
        ["itemID"] = 2589, ["itemName"] = "Linen Cloth", ["qty"] = 20,
        ["total"] = 9000, ["cut"] = 0, ["deposit"] = 0, ["pending"] = false,
        ["at"] = 1785600000, ["char"] = "Testchar-Dentarg", ["region"] = "eu",
        ["runCode"] = "abcd2345",
    },
} }
"#;

        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.entries.len(), 1);
        let json = serde_json::to_value(&data.entries[0]).unwrap();
        assert_eq!(json["source"], "goldcap_buy");
        assert_eq!(json["runCode"], "abcd2345");
        assert_eq!(json["itemID"], 2589);
        assert_eq!(json["qty"], 20);
        assert_eq!(json["total"], 9000);
    }

    #[test]
    fn a_run_code_on_any_other_source_is_dropped_but_the_row_survives() {
        // The upload API accepts runCode only alongside source
        // "goldcap_buy" and rejects the whole batch otherwise — one stray row
        // must not strand every other row behind it. Same all-or-nothing rule
        // decision_evidence already follows.
        let src = r#"
GoldCapDB = { ["ledger"] = {
    {
        ["key"] = "stray", ["kind"] = "sale", ["source"] = "mail",
        ["qty"] = 1, ["total"] = 17, ["at"] = 1785600000,
        ["runCode"] = "abcd2345",
    },
} }
"#;

        let data = parse_saved_variables(src).unwrap();
        assert_eq!(
            data.entries.len(),
            1,
            "a stray code must not discard the row"
        );
        let json = serde_json::to_value(&data.entries[0]).unwrap();
        assert_eq!(json["key"], "stray");
        assert!(
            json.get("runCode").is_none(),
            "runCode leaked onto a mail sale"
        );
    }

    #[test]
    fn a_malformed_run_code_is_dropped_rather_than_rejecting_the_batch() {
        // The API's shape is /^[a-z0-9]{8}$/.
        for bad in [
            "[\"runCode\"] = \"ABCD2345\"",  // uppercase
            "[\"runCode\"] = \"abc\"",       // too short
            "[\"runCode\"] = \"abcd23456\"", // too long
            "[\"runCode\"] = \"abcd-234\"",  // outside the alphabet
            "[\"runCode\"] = 12345678",      // not a string
        ] {
            let src = format!(
                r#"
GoldCapDB = {{ ["ledger"] = {{
    {{
        ["key"] = "buyrun-bad", ["kind"] = "buy", ["source"] = "goldcap_buy",
        ["qty"] = 1, ["total"] = 99, ["at"] = 1785600000, {bad},
    }},
}} }}
"#
            );

            let data = parse_saved_variables(&src).unwrap();
            assert_eq!(
                data.entries.len(),
                1,
                "a bad code must not discard the row: {bad}"
            );
            let json = serde_json::to_value(&data.entries[0]).unwrap();
            assert!(json.get("runCode").is_none(), "bad code leaked: {bad}");
        }
    }

    #[test]
    fn an_entry_without_a_run_code_serialises_exactly_as_before() {
        // Guards the other direction: the API distinguishes a missing key
        // from an explicit null, so the new field must not appear at all.
        let src = r#"
GoldCapDB = { ["ledger"] = {
    { ["key"] = "legacy", ["kind"] = "sale", ["source"] = "mail", ["qty"] = 1, ["total"] = 17, ["at"] = 1785600000 },
} }
"#;

        let data = parse_saved_variables(src).unwrap();
        assert_eq!(
            serde_json::to_value(&data.entries[0]).unwrap(),
            serde_json::json!({
                "key": "legacy",
                "kind": "sale",
                "source": "mail",
                "qty": 1,
                "total": 17,
                "cut": 0,
                "deposit": 0,
                "pending": false,
                "at": 1785600000,
            }),
        );
    }

    #[test]
    fn reads_the_gold_series_in_file_order() {
        let data = parse_saved_variables(REAL_FILE).unwrap();
        assert_eq!(data.gold[0].copper, 1_000_000_000);
        assert_eq!(data.gold[0].character, "Testchar-Dentarg");
        assert_eq!(data.gold[0].region.as_deref(), Some("eu"));
        assert!(data.gold.windows(2).all(|w| w[0].at <= w[1].at));
    }

    #[test]
    fn a_file_without_a_ledger_yields_nothing_rather_than_failing() {
        // A player who has the addon but has never sold anything is the normal
        // first-run case, not an error to report in the tray.
        let data = parse_saved_variables("GoldCapDB = { [\"settings\"] = {} }").unwrap();
        assert!(data.entries.is_empty());
        assert!(data.gold.is_empty());
    }

    #[test]
    fn a_missing_global_yields_nothing() {
        let data = parse_saved_variables("SomethingElse = {}").unwrap();
        assert!(data.entries.is_empty());
    }

    #[test]
    fn malformed_lua_is_an_error_not_a_panic() {
        assert!(parse_saved_variables("GoldCapDB = {{{").is_err());
    }

    #[test]
    fn entries_missing_required_fields_are_skipped() {
        let src = r#"
GoldCapDB = { ["ledger"] = {
	{ ["kind"] = "sale" },
	{ ["key"] = "k", ["kind"] = "sale", ["source"] = "mail", ["qty"] = 1, ["total"] = 1, ["at"] = 1785600000 },
} }
"#;
        let data = parse_saved_variables(src).unwrap();
        assert_eq!(
            data.entries.len(),
            1,
            "a keyless row cannot be deduped, so it cannot be uploaded"
        );
    }

    #[test]
    fn the_file_cannot_reach_the_host() {
        // The VM is built with no stdlib: a SavedVariables file that somehow
        // contained code could not open a file or a socket even if it tried.
        assert!(parse_saved_variables("GoldCapDB = { x = os.time() }").is_err());
    }

    #[test]
    fn live_observations_parse_with_levels_and_optionals() {
        let src = r#"GoldCapDB = { liveObservations = {
            { itemID = 42, region = "eu", scannedAt = 5000, minUnit = 1000,
              listings = 3, totalQty = 14,
              levels = { { unit = 1000, qty = 4 }, { unit = 1200, qty = 10 } } },
            { itemID = 7, region = "eu", scannedAt = 5100, minUnit = 500 },
        } }"#;
        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.observations.len(), 2);
        let first = &data.observations[0];
        assert_eq!(first.item_id, 42);
        assert_eq!(first.min_unit, 1000);
        assert_eq!(first.levels.as_ref().unwrap().len(), 2);
        assert_eq!(
            first.levels.as_ref().unwrap()[1],
            BookLevel {
                unit: 1200,
                qty: 10
            }
        );
        let second = &data.observations[1];
        assert_eq!(second.listings, None);
        assert_eq!(second.levels, None);
    }

    #[test]
    fn observations_missing_required_fields_are_skipped() {
        let src = r#"GoldCapDB = { liveObservations = {
            { itemID = 42, region = "eu", scannedAt = 5000 },       -- no minUnit
            { region = "eu", scannedAt = 5000, minUnit = 100 },     -- no itemID
            { itemID = 9, region = "eu", scannedAt = 6000, minUnit = 700 },
        } }"#;
        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.observations.len(), 1);
        assert_eq!(data.observations[0].item_id, 9);
    }

    #[test]
    fn a_malformed_levels_table_clears_levels_but_keeps_the_row() {
        let src = r#"GoldCapDB = { liveObservations = {
            { itemID = 42, region = "eu", scannedAt = 5000, minUnit = 1000,
              levels = { { unit = 1000 }, "junk" } },
        } }"#;
        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.observations.len(), 1);
        assert_eq!(data.observations[0].levels, None);
    }

    #[test]
    fn owned_lots_parse_two_characters_and_a_cancelled_row() {
        let src = r#"GoldCapDB = { ownedLots = {
            { auctionID = 1932076389, itemID = 190316, isCommodity = true, quantity = 20,
              unitPrice = 921200, expiresAt = 1757200000, char = "Aiyana-Dentarg",
              region = "eu", seenAt = 1757100000 },
            { auctionID = 1932076390, itemID = 42, isCommodity = false, quantity = 1,
              unitPrice = 500000, char = "Bjorn-Area52", region = "us", seenAt = 1757100100,
              cancelledAt = 1757100200 },
        } }"#;
        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.owned_lots.len(), 2);

        let first = &data.owned_lots[0];
        assert_eq!(first.auction_id, 1932076389);
        assert_eq!(first.item_id, 190316);
        assert!(first.is_commodity);
        assert_eq!(first.quantity, 20);
        assert_eq!(first.unit_price, 921200);
        assert_eq!(first.expires_at, Some(1757200000));
        assert_eq!(first.character, "Aiyana-Dentarg");
        assert_eq!(first.region, "eu");
        assert_eq!(first.seen_at, 1757100000);
        assert_eq!(first.cancelled_at, None);

        let second = &data.owned_lots[1];
        assert!(!second.is_commodity);
        assert_eq!(second.character, "Bjorn-Area52");
        assert_eq!(second.region, "us");
        assert_eq!(second.cancelled_at, Some(1757100200));
        assert_eq!(second.expires_at, None);
    }

    #[test]
    fn owned_lots_missing_required_fields_are_skipped() {
        let src = r#"GoldCapDB = { ownedLots = {
            { itemID = 42, isCommodity = true, quantity = 1, unitPrice = 100,
              char = "A-R", region = "eu", seenAt = 1000 },              -- no auctionID
            { auctionID = 1, isCommodity = true, quantity = 1, unitPrice = 100,
              char = "A-R", region = "eu", seenAt = 1000 },              -- no itemID
            { auctionID = 2, itemID = 42, isCommodity = true, quantity = 1, unitPrice = 100,
              region = "eu", seenAt = 1000 },                            -- no char
            { auctionID = 3, itemID = 42, isCommodity = true, quantity = 1, unitPrice = 100,
              char = "A-R", seenAt = 1000 },                             -- no region
            { auctionID = 4, itemID = 42, isCommodity = true, quantity = 1, unitPrice = 100,
              char = "A-R", region = "eu" },                             -- no seenAt
            { auctionID = 5, itemID = 42, isCommodity = true, quantity = 1, unitPrice = 100,
              char = "A-R", region = "eu", seenAt = 1000 },
        } }"#;
        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.owned_lots.len(), 1);
        assert_eq!(data.owned_lots[0].auction_id, 5);
    }

    const RIVALS_FILE: &str = include_str!("../tests/fixtures/GoldCap-forever-rivals.lua");

    #[test]
    fn a_lot_reads_its_rival_facts_and_a_lot_without_them_reads_none() {
        let data = parse_saved_variables(RIVALS_FILE).unwrap();
        let rivals: Vec<Option<LotRivals>> = data.owned_lots.iter().map(|l| l.rivals.clone()).collect();
        assert_eq!(
            rivals,
            vec![
                Some(LotRivals { at: 1794912901, unit: Some(440), ahead: 7, tied: 3 }),
                Some(LotRivals { at: 1794912950, unit: None, ahead: 0, tied: 0 }),
                None,
            ]
        );
    }

    #[test]
    fn rival_facts_need_a_time_and_both_counts() {
        let src = r#"GoldCapDB = { ownedLots = {
            { auctionID = 1, itemID = 42, quantity = 1, unitPrice = 100, char = "A-R", region = "eu", seenAt = 1000,
              rivalUnit = 90, rivalAhead = 1, rivalTied = 0 },
            { auctionID = 2, itemID = 42, quantity = 1, unitPrice = 100, char = "A-R", region = "eu", seenAt = 1000,
              rivalAt = 1001, rivalTied = 0 },
            { auctionID = 3, itemID = 42, quantity = 1, unitPrice = 100, char = "A-R", region = "eu", seenAt = 1000,
              rivalAt = 1001, rivalAhead = 1.5, rivalTied = 0 },
        } }"#;
        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.owned_lots.len(), 3, "the lot stays either way");
        assert!(data.owned_lots.iter().all(|l| l.rivals.is_none()));
    }

    #[test]
    fn a_sale_row_with_an_item_id_keeps_it_on_the_retail_body() {
        let data = parse_saved_variables(RIVALS_FILE).unwrap();
        let sale = data.entries.iter().find(|e| e.kind == "sale").unwrap();
        assert_eq!(sale.item_id, Some(4461));
        let json = serde_json::to_value(sale).unwrap();
        assert_eq!(json["itemID"], 4461);
        assert_eq!(json["itemName"], "Raptor Hide");
    }

    #[test]
    fn reads_item_names_keyed_by_item_id() {
        let src = r#"GoldCapDB = { itemNames = {
          [201421] = { ["n"] = "Tuskarr Jerky", ["l"] = "enUS", ["q"] = 1, ["il"] = 1, ["ml"] = 0,
                       ["ct"] = "Consumable", ["sct"] = "Food & Drink", ["st"] = 20, ["ic"] = 1387645,
                       ["sp"] = 1250, ["c"] = 0, ["sc"] = 5, ["b"] = 0, ["e"] = 9, ["at"] = 1756470000 },
          [5] = { ["n"] = "No locale", ["at"] = 1 },
          ["x"] = { ["n"] = "Bad key", ["l"] = "enUS", ["at"] = 1 },
        } }"#;
        let data = parse_saved_variables(src).unwrap();
        assert_eq!(data.item_names.len(), 1);
        let r = &data.item_names[0];
        assert_eq!(r.item_id, 201421);
        assert_eq!(r.name, "Tuskarr Jerky");
        assert_eq!(r.locale, "enUS");
        assert_eq!(r.quality, Some(1));
        assert_eq!(r.icon_file_id, Some(1387645));
        assert_eq!(r.at, 1756470000);
        let json = serde_json::to_value(r).unwrap();
        assert_eq!(json["itemID"], 201421);
        assert_eq!(json["iconFileID"], 1387645);
        assert!(json.get("region").is_none());
    }

    #[test]
    fn an_observation_serializes_under_the_addons_field_names_without_region() {
        let o = LiveObservation {
            item_id: 42,
            region: "eu".into(),
            scanned_at: 5000,
            min_unit: 1000,
            listings: Some(3),
            total_qty: None,
            levels: Some(vec![BookLevel { unit: 1000, qty: 4 }]),
        };
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["itemID"], 42);
        assert_eq!(v["scannedAt"], 5000);
        assert_eq!(v["minUnit"], 1000);
        assert_eq!(v["listings"], 3);
        assert!(v.get("totalQty").is_none());
        assert!(v.get("region").is_none());
        assert_eq!(v["levels"][0]["unit"], 1000);
    }

    #[test]
    fn a_file_without_a_client_table_has_no_passport() {
        let data = parse_saved_variables("GoldCapDB = { [\"settings\"] = {} }").unwrap();
        assert_eq!(data.client, None);
    }

    #[test]
    fn the_client_table_becomes_a_passport() {
        let src = r#"GoldCapDB = { client = { interface = 16001, build = "1.60.1.69977", regionId = 90 } }"#;
        let data = parse_saved_variables(src).unwrap();
        let passport = data.client.expect("passport");
        assert_eq!(passport.interface, 16001);
        assert_eq!(passport.build, "1.60.1.69977");
        assert!(!passport.is_retail());
        assert_eq!(passport.header_value(), "16001/1.60.1.69977");
    }

    #[test]
    fn a_retail_passport_is_retail() {
        let src = r#"GoldCapDB = { client = { interface = 120100, build = "12.1.0.69933" } }"#;
        let passport = parse_saved_variables(src).unwrap().client.unwrap();
        assert!(passport.is_retail());
    }

    #[test]
    fn a_junk_client_table_reads_as_no_passport_and_keeps_the_rest() {
        for src in [
            r#"GoldCapDB = { client = { interface = "x", build = "1.0" }, ledger = {} }"#,
            r#"GoldCapDB = { client = { interface = 16001 }, ledger = {} }"#,
            r#"GoldCapDB = { client = { interface = -1, build = "1.0" }, ledger = {} }"#,
            r#"GoldCapDB = { client = { interface = 16001, build = "" }, ledger = {} }"#,
            r#"GoldCapDB = { client = "16001", ledger = {} }"#,
            // A stamp the API would reject as malformed must not become a passport
            // either: it would 400 forever and stall every upload from this file.
            r#"GoldCapDB = { client = { interface = 16001, build = "12.1.0-ptr" }, ledger = {} }"#,
            r#"GoldCapDB = { client = { interface = 16001, build = "1..2" }, ledger = {} }"#,
            r#"GoldCapDB = { client = { interface = 10000000, build = "1.0" }, ledger = {} }"#,
        ] {
            let data = parse_saved_variables(src).unwrap();
            assert_eq!(data.client, None, "{src}");
        }
    }

    // ---- acquisitionTransfers: the cost of items mailed between WoW accounts ----

    const RETAIL_CLIENT: &str = r#"client = { interface = 120107, build = "12.1.7.70000", regionId = 3 }, "#;
    const FOREVER_CLIENT: &str = r#"client = { interface = 16001, build = "1.60.1.71037", regionId = 3 }, "#;

    /// A good lot's fields, in the addon's order.
    const LOT_FIELDS: [(&str, &str); 12] = [
        ("key", r#""k1""#),
        ("from", r#""Meolis-Tarren Mill""#),
        ("to", r#""Veolis""#),
        ("region", r#""eu""#),
        ("itemID", "108352"),
        ("positionKey", r#""item:108352:12:0:0""#),
        ("itemName", r#""Goldclover Leaf""#),
        ("qty", "38"),
        ("total", "7596482"),
        ("acquiredAt", "1796000000"),
        ("source", r#""sniper""#),
        ("at", "1796661574"),
    ];

    /// The good lot under `key`, with `field` set to `value`, or left out when `value` is None.
    fn lot_with(key: &str, field: &str, value: Option<&str>) -> String {
        let quoted = format!("\"{key}\"");
        let fields: Vec<String> = LOT_FIELDS
            .iter()
            .map(|(f, v)| (*f, if *f == "key" { quoted.as_str() } else { *v }))
            .filter_map(|(f, v)| match (f == field, value) {
                (true, Some(bad)) => Some(format!("{f} = {bad}")),
                (true, None) => None,
                (false, _) => Some(format!("{f} = {v}")),
            })
            .collect();
        format!("{{ {} }}", fields.join(", "))
    }

    fn good_lot(key: &str) -> String {
        lot_with(key, "", None)
    }

    fn store(client: &str, body: &str) -> String {
        format!("GoldCapDB = {{ {client}acquisitionTransfers = {{ {body} }} }}")
    }

    fn keys(lots: &[TransferLot]) -> Vec<&str> {
        lots.iter().map(|l| l.key.as_str()).collect()
    }

    #[test]
    fn a_parked_lot_reads_whole_with_the_claims_and_the_passport() {
        let src = store(RETAIL_CLIENT, &format!(r#"v = 1, lots = {{ {} }}, claimed = {{ ["k9"] = 1796661600, [5] = 1 }}, refused = {{ ["k8"] = 1 }}"#, good_lot("k1")));
        let t = parse_transfers(&src).unwrap();
        assert_eq!(
            t.lots,
            vec![TransferLot {
                key: "k1".into(),
                from: "Meolis-Tarren Mill".into(),
                to: "Veolis".into(),
                region: "eu".into(),
                item_id: 108352,
                position_key: "item:108352:12:0:0".into(),
                item_name: Some("Goldclover Leaf".into()),
                qty: 38,
                total: 7596482,
                acquired_at: 1796000000,
                source: "sniper".into(),
                at: 1796661574,
            }]
        );
        assert_eq!(t.claimed.iter().map(String::as_str).collect::<Vec<_>>(), vec!["k9"], "a key that is not a string claims nothing");
        assert!(t.client.unwrap().is_retail());
    }

    #[test]
    fn each_bad_field_drops_its_lot_alone() {
        let cases: Vec<(&str, Option<&str>)> = vec![
            ("key", None),
            ("key", Some("5")),
            ("key", Some(r#""""#)),
            ("from", None),
            ("from", Some("{}")),
            ("to", None),
            ("to", Some(r#""""#)),
            ("region", None),
            ("region", Some("1")),
            ("itemID", None),
            ("itemID", Some("0")),
            ("itemID", Some("-1")),
            ("itemID", Some("1.5")),
            ("itemID", Some(r#""108352""#)),
            ("positionKey", None),
            ("positionKey", Some(r#""""#)),
            ("qty", None),
            ("qty", Some("0")),
            ("qty", Some("-3")),
            ("qty", Some("2.5")),
            ("total", None),
            ("total", Some("1.5")),
            ("total", Some("-1")),
            ("total", Some(r#""7596482""#)),
            ("acquiredAt", None),
            ("acquiredAt", Some("1.5")),
            ("acquiredAt", Some(r#""x""#)),
            ("source", None),
            ("source", Some(r#""""#)),
            ("at", None),
            ("at", Some("1796661574.5")),
            ("at", Some("true")),
        ];
        for (field, bad) in cases {
            let body = format!("v = 1, lots = {{ {}, {} }}", lot_with("bad", field, bad), good_lot("k2"));
            let t = parse_transfers(&store(RETAIL_CLIENT, &body)).unwrap();
            assert_eq!(keys(&t.lots), vec!["k2"], "{field} = {bad:?}");
        }
    }

    #[test]
    fn item_name_is_the_one_field_a_lot_can_do_without() {
        for (name, want) in [(None, None), (Some("12"), None), (Some(r#""""#), None), (Some(r#""Leaf""#), Some("Leaf"))] {
            let body = format!("v = 1, lots = {{ {} }}", lot_with("k1", "itemName", name));
            let t = parse_transfers(&store(RETAIL_CLIENT, &body)).unwrap();
            assert_eq!(t.lots.len(), 1, "{name:?}");
            assert_eq!(t.lots[0].item_name.as_deref(), want, "{name:?}");
        }
        // A zero total is a lot: units worth under a copper each, which the receiver marks booked.
        let body = format!("v = 1, lots = {{ {} }}", lot_with("k1", "total", Some("0")));
        assert_eq!(parse_transfers(&store(RETAIL_CLIENT, &body)).unwrap().lots[0].total, 0);
    }

    #[test]
    fn a_stray_entry_or_a_hole_in_the_list_costs_only_itself() {
        let body = format!(r#"v = 1, lots = {{ {}, "junk", 5, {}, [7] = {} }}"#, good_lot("k1"), good_lot("k3"), good_lot("k7"));
        let t = parse_transfers(&store(RETAIL_CLIENT, &body)).unwrap();
        assert_eq!(keys(&t.lots), vec!["k1", "k3", "k7"]);
    }

    #[test]
    fn a_store_of_another_version_is_skipped_whole() {
        for v in ["v = 2, ", "", r#"v = "1", "#, "v = 1.5, "] {
            let body = format!(r#"{v}lots = {{ {} }}, claimed = {{ ["k0"] = 1 }}"#, good_lot("k1"));
            let t = parse_transfers(&store(RETAIL_CLIENT, &body)).unwrap();
            assert!(t.lots.is_empty() && t.claimed.is_empty(), "{v:?}");
            assert!(t.client.is_some(), "the passport is read all the same");
        }
        let none = parse_transfers(r#"GoldCapDB = { ledger = {} }"#).unwrap();
        assert_eq!(none, Transfers::default());
        assert_eq!(parse_transfers(r#"GoldCapDB = { acquisitionTransfers = "x" }"#).unwrap(), Transfers::default());
    }

    fn file(path: &str, src: &str) -> (PathBuf, Transfers) {
        (PathBuf::from(path), parse_transfers(src).unwrap())
    }

    #[test]
    fn a_lot_another_file_claimed_is_not_carried_and_a_lot_in_two_files_goes_once() {
        let a = file("A", &store(RETAIL_CLIENT, &format!("v = 1, lots = {{ {}, {} }}", good_lot("k1"), good_lot("k2"))));
        let b = file("B", &store(RETAIL_CLIENT, &format!(r#"v = 1, lots = {{ {} }}, claimed = {{ ["k1"] = 1796661600 }}"#, good_lot("k2"))));
        // Another version's claims are not read: its k2 claim does not hold the lot back.
        let c = file("C", &store(RETAIL_CLIENT, r#"v = 2, claimed = { ["k2"] = 1796661600 }"#));
        let carried = unclaimed(vec![b, c, a], is_retail_file);
        assert_eq!(keys(&carried), vec!["k2"]);
    }

    #[test]
    fn each_game_carries_only_its_own_files() {
        let retail = file("A", &store(RETAIL_CLIENT, &format!("v = 1, lots = {{ {} }}", good_lot("r1"))));
        let unstamped = file("B", &store("", &format!("v = 1, lots = {{ {} }}", good_lot("u1"))));
        // A Forever file's claim of r1 is not a retail claim.
        let forever = file("C", &store(FOREVER_CLIENT, &format!(r#"v = 1, lots = {{ {} }}, claimed = {{ ["r1"] = 1 }}"#, good_lot("f1"))));
        let all = vec![retail, unstamped, forever];
        assert_eq!(keys(&unclaimed(all.clone(), is_retail_file)), vec!["r1", "u1"]);
        assert_eq!(keys(&unclaimed(all, is_forever_file)), vec!["f1"]);
    }

    #[test]
    fn the_files_on_disk_are_read_again_only_when_they_change() {
        let dir = std::env::temp_dir().join(format!("goldcap-transfers-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b, broken) = (dir.join("a.lua"), dir.join("b.lua"), dir.join("broken.lua"));
        std::fs::write(&a, store(FOREVER_CLIENT, &format!("v = 1, lots = {{ {} }}", good_lot("f1")))).unwrap();
        std::fs::write(&b, store(FOREVER_CLIENT, "v = 1, lots = {}")).unwrap();
        // WoW halfway through a write: this file gives nothing, the others are carried.
        std::fs::write(&broken, "GoldCapDB = { acquisitionTransfers = {").unwrap();
        let files = vec![a.clone(), b.clone(), broken, dir.join("gone.lua")];
        assert_eq!(keys(&unclaimed_transfers(&files, is_forever_file)), vec!["f1"]);

        // The receiving account books f1 and saves: the next write leaves it out.
        std::fs::write(&b, store(FOREVER_CLIENT, r#"v = 1, lots = {}, claimed = { ["f1"] = 1796661600 }"#)).unwrap();
        assert!(unclaimed_transfers(&files, is_forever_file).is_empty());
        assert!(unclaimed_transfers(&[a], is_retail_file).is_empty(), "a Forever file is never retail's");
        std::fs::remove_dir_all(&dir).ok();
    }
}
