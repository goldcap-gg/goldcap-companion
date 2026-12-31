// Pure formatting helpers: every word the screens show about the pipeline is worked out here from
// the snapshot and a "now", so the screens can keep re-rendering between polls and every line can
// be tested without a window.

export function relativeTime(at, now) {
  if (at === null || at === undefined) return "";
  const elapsed = Math.max(0, now - at);
  if (elapsed < 60) return "just now";
  if (elapsed < 3600) return `${Math.floor(elapsed / 60)} min ago`;
  if (elapsed < 86400) return `${Math.floor(elapsed / 3600)} h ago`;
  return `${Math.floor(elapsed / 86400)} d ago`;
}

export function countdown(until, now) {
  if (until === null || until === undefined) return "";
  const left = until - now;
  if (left <= 0) return "due";
  // Round up: a countdown that shows "0 min" for a whole minute reads as stuck.
  if (left < 5400) return `${Math.ceil(left / 60)} min`;
  return `${Math.round(left / 3600)} h`;
}

export function groupDigits(n) {
  // A thin space, not a comma: the digits are already wide enough.
  return String(n).replace(/\B(?=(\d{3})+(?!\d))/g, " ");
}

export function formatPairCode(raw) {
  const clean = raw.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8);
  return clean.length > 4 ? `${clean.slice(0, 4)}-${clean.slice(4)}` : clean;
}

// The Status screen's "next sync" line. An elapsed schedule is not "due": the loop is about to
// run (after a wake or a retry), so say that.
export function nextSyncLine(until, now) {
  const left = countdown(until, now);
  if (!left) return "";
  return left === "due" ? "Syncing soon" : `Next sync in ${left}`;
}

// ---------- the headline ----------

const STAGES = ["prices", "addon", "ledger"];

const BROKEN_PHRASE = {
  prices: "Prices are not updating",
  addon: "The addon is not receiving prices",
  ledger: "Ledger is not uploading",
};

// Not a failure: the pipeline simply does not reach this far yet.
const IDLE_PHRASE = {
  prices: "Waiting for the first sync",
  addon: "No prices written yet",
  ledger: "Prices are flowing",
};

// Enabled Forever installs only: a game the player turned off reads as absent here too, even while
// state from before sits in forever.json.
export function foreverGames(s) {
  return s.foreverEnabled ? (s.games ?? []).filter((g) => g.game === "forever") : [];
}

// The headline: the first thing the player has to act on, in pipeline order, else what the app
// waits for, else that everything works. `state` is the orb: ok, broken or idle. A Forever scan
// the Companion did not send outranks waiting and "everything works": another scan alone will
// not fix it. Everyone's prices written to the addon count as working, paired or not.
export function statusHero(s) {
  const games = foreverGames(s);
  if (!s.configured) return { state: "idle", title: "Not set up yet" };
  if (s.pairingRefused) return { state: "broken", title: "Pairing refused" };
  if (s.retailEnabled) {
    const broken = STAGES.find((k) => s[k]?.state === "broken");
    if (broken) return { state: "broken", title: BROKEN_PHRASE[broken] };
  }
  if (s.foreverMissing) return { state: "broken", title: "WoW: Forever was not found" };
  if (games.some((g) => g.skipped)) return { state: "broken", title: "Your last WoW: Forever scan was not sent" };
  if (s.retailEnabled) {
    const idle = STAGES.find((k) => s[k]?.state === "notConnected");
    if (idle) return { state: "idle", title: IDLE_PHRASE[idle] };
  }
  if (games.some((g) => g.scanWaits)) return { state: "idle", title: "Your scan waits for goldcap.gg" };
  if (s.retailEnabled || games.some((g) => g.lastSentAt || g.crowdWrittenAt)) return { state: "ok", title: "Everything works" };
  if (games.some((g) => g.lastScanAt)) return { state: "idle", title: "Waiting for prices for your auction house" };
  return { state: "idle", title: "Waiting for your first scan" };
}

// The line under the headline.
export function heroSub(s, now) {
  if (s.syncing) return "Syncing now";
  if (s.pairingRefused) return "Prices still come. Your scans and sales wait on this computer.";
  if (s.siteUnreachable) {
    const left = countdown(s.nextTickAt, now);
    const when = !left || left === "due" ? "soon" : `in ${left}`;
    return `goldcap.gg can't be reached. Trying again ${when}.`;
  }
  return nextSyncLine(s.nextTickAt, now);
}

// ---------- the Retail plate ----------

// "Tarren Mill · EU": the realm's own name, never its URL slug. Until a sync has named it, auto
// mode says what it follows and a pinned realm says only that it is pinned.
export function retailWhere(s) {
  const region = String(s.region ?? "").toUpperCase();
  const realm = s.realmName || (s.realmAuto ? "Your last played realm" : "Your pinned realm");
  return region ? `${realm} · ${region}` : realm;
}

function markOf(stage) {
  return stage.state === "ok" ? "ok" : stage.state === "broken" ? "broken" : "idle";
}

// The Retail plate's three rows: `{ key, label, value, mark, note }`. `mark` is the sign at the
// row's end (ok, broken, idle); `note` the reason under a broken row, in plain words.
export function retailRows(s, now) {
  const rows = [];
  const p = s.prices;
  if (p) {
    const row = { key: "prices", label: "Prices from goldcap.gg", mark: markOf(p), value: p.detail, note: "" };
    if (p.state === "ok") {
      const items = s.marketItems ? `${groupDigits(s.marketItems)} items · ` : "";
      row.value = `${items}${relativeTime(p.at, now)}`;
    } else if (p.state === "broken") {
      row.note = [p.error, p.at ? `last prices ${relativeTime(p.at, now)}` : ""].filter(Boolean).join(" · ");
    }
    rows.push(row);
  }
  const a = s.addon;
  if (a) {
    rows.push({
      key: "addon",
      label: "Written to the addon",
      mark: markOf(a),
      value: a.state === "ok" ? relativeTime(a.at, now) : a.detail,
      note: a.state === "broken" ? a.error ?? "" : "",
    });
  }
  const l = s.ledger;
  if (l) {
    const age = l.state === "ok" ? relativeTime(l.at, now) : "";
    rows.push({
      key: "ledger",
      label: "Ledger to the site",
      mark: markOf(l),
      value: age ? `${l.detail} · ${age}` : l.detail,
      note: l.state === "broken" ? l.error ?? "" : "",
    });
  }
  return rows;
}

// The Retail plate's line when the game's own files point at another region than the saved one.
export function regionHintLine(hint, region) {
  return `Your game files say you play on ${hint.toUpperCase()}, but GoldCap is set to ${String(region).toUpperCase()}.`;
}

// ---------- the WoW: Forever plate ----------

const REGIONS = ["us", "eu", "kr", "tw", "cn"];
const RULESET_NAMES = { normal: "Normal", pvp: "PvP", rp: "RP", rppvp: "RP-PvP" };

// The server type a realm's name states in whole words, or null: the same rule as goldcap.gg's
// rulesetFromRealmName, so the window names a market the way the site does.
export function foreverRuleset(realm) {
  const found = new Set();
  for (const word of String(realm ?? "").toLowerCase().split(/[^a-z0-9]+/)) {
    if (word === "pve" || word === "normal") found.add("normal");
    else if (word === "pvp") found.add("pvp");
    else if (word === "rp") found.add("rp");
    else if (word === "rppvp" || word === "pvprp") found.add("rppvp");
  }
  if (found.size === 2 && found.has("rp") && found.has("pvp")) return "rppvp";
  return found.size === 1 ? [...found][0] : null;
}

// The Forever plate's subtitle: region · server type · faction ("EU · Normal · Horde"), the way
// goldcap.gg names a market. WoW: Forever has no realms to choose: the name the game reports
// ("CAMWOW EU5 Realm 7 PvE") is a technical one, shown only when it states no server type.
// Nothing before the first accepted scan has named a market.
export function foreverMarketLine(g) {
  if (!g.realm && !g.faction) return "";
  const parts = String(g.market ?? "").toLowerCase().split("-");
  const region = REGIONS.includes(parts[0]) ? parts[0].toUpperCase() : "";
  const beta = parts[1] === "beta" || /\bbeta\b/i.test(g.realm ?? "");
  const type = beta ? "Beta" : RULESET_NAMES[foreverRuleset(g.realm)] ?? g.realm;
  return [region, type, g.faction].filter(Boolean).join(" · ");
}

// The plate's words when the game is not in the folder the player set (`s.foreverMissing`). Beside
// Retail it may be a game the player never had, so the way to turn it off is there too.
export function foreverMissingText(s) {
  const text =
    "The game is not in this folder, so nothing gets to the addon or to goldcap.gg. Pick the World of Warcraft folder you play WoW: Forever from.";
  return s.retailEnabled ? `${text} If you do not play it, untick it in Settings.` : text;
}

// Under the game's card while GoldCap has saved nothing in its folder (`s.foreverUnsaved`).
export const FOREVER_UNSAVED_TEXT =
  "GoldCap has not saved anything in this folder yet. If you have already scanned and typed /reload, the game you play is in another folder.";

// The region a market's key starts with ("eu-..."), for links to its pages on goldcap.gg.
export function foreverRegion(g) {
  const first = String(g.market ?? "").split("-")[0].toLowerCase();
  return REGIONS.includes(first) ? first : "eu";
}

// The scan row: what became of the newest scan.
export function foreverScanRow(g, paired, now) {
  if (g.unauthorized) return { label: "Scan not uploaded", value: "pairing refused", mark: "broken", note: "" };
  if (g.skipped) return { label: "Scan not uploaded", value: "", mark: "broken", note: g.skipped };
  if (g.scanWaits) return { label: "Newest scan", value: "waits for goldcap.gg", mark: "idle", note: "" };
  if (!paired) {
    return g.lastScanAt
      ? { label: "Your scans", value: "stay on this computer", mark: "idle", note: "" }
      : { label: "No scan yet", value: "", mark: "idle", note: "" };
  }
  if (g.lastSentAt) {
    const items = g.sentItems ? `${groupDigits(g.sentItems)} items · ` : "";
    return { label: "Scan uploaded", value: `${items}${relativeTime(g.lastSentAt, now)}`, mark: "ok", note: "" };
  }
  return { label: "No scan uploaded yet", value: "", mark: "idle", note: "" };
}

// The everyone's-prices row: when the Companion last wrote every player's prices into this
// install's addon, or what it waits for.
export function foreverCrowdRow(g, now) {
  if (g.crowdWrittenAt) {
    return { label: "Everyone's prices written to the addon", value: relativeTime(g.crowdWrittenAt, now), mark: "ok" };
  }
  if (g.lastScanAt && !g.market) {
    return { label: "Everyone's prices", value: "once goldcap.gg knows your auction house", mark: "idle" };
  }
  return { label: "Everyone's prices", value: g.market ? "not written yet" : "after your first scan", mark: "idle" };
}

// The pairing note on an unpaired Forever plate: everyone's prices come back without pairing
// (forever.rs asks goldcap.gg for the market of the newest scan), the player's own scans go up
// only with a pairing. Null once paired.
export function foreverPairLine(g, paired) {
  if (paired) return null;
  const share = "Pair this app with your GoldCap account to also share your own scans.";
  return g.lastScanAt && !g.market
    ? `goldcap.gg does not know your auction house yet, so no prices from other players have come back. They come once it does. ${share}`
    : `Everyone's prices come without pairing, after your first auction house scan. ${share}`;
}

// The one thing to do in the game before anything has happened yet. Paired, that is until the
// first scan has gone up; unpaired, until there is a scan on disk to learn the market from. Null
// when the last scan was not sent (`g.skipped` says why and what to do instead).
export function foreverNextStep(g, paired) {
  if (g.skipped || (paired ? g.lastSentAt : g.lastScanAt)) return null;
  return "Next: open the auction house in WoW: Forever (GoldCap scans it), then type /reload.";
}

// The quiet line about /reload: only while what the addon carries changed after WoW last saved
// (its last /reload or logout), which is when a running game has not loaded it yet.
export function foreverReloadLine(g) {
  return g.reloadForPrices ? "Newer prices than your last /reload: they load on your next /reload or login." : "";
}

// What that scan changed on its market, from the site's counts for the last scan sent
// (`g.impact`, only ever set when goldcap.gg answered with numbers): `{ big, label, sub }`, or
// null when there are none (an old site, a quarantined scan). "updated" and "in the last 24
// hours" are all the counts can prove: never "confirmed", never "live".
export function foreverImpactLines(g) {
  const i = g.impact;
  if (!i) return null;
  // A scan the game named no realm in, before goldcap.gg's prices for it named one.
  const market = i.realm ? foreverMarketLine({ ...i, market: g.market }) : "your market";
  if (i.updated === 0) return { big: "", label: "", sub: `Your last scan updated no prices on ${market}.` };
  if (i.first) {
    return { big: "", label: "", sub: `You opened ${market}: its first ${groupDigits(i.updated)} prices are yours.` };
  }
  return {
    big: groupDigits(i.updated),
    label: `prices updated on ${market}`,
    sub: i.onlyYours > 0 ? `${groupDigits(i.onlyYours)} of them nobody else had in the last 24 hours.` : "",
  };
}

function pieces(n) {
  return n === 1 ? "1 piece" : `${groupDigits(n)} pieces`;
}

// The Blue and purple gear line, from the install's `gear` (forever.rs's GearStatus):
//   { kind: "pro", text }    Pro: the list went into the addon, or was kept through an outage
//   { kind: "free" }         this market has a list today, and only Pro gets it
//   null                     nothing to say
// The site says "not Pro" only where there is a list to get, so a market without one stays silent.
// gearBlock also draws a plain row ({ kind: "row", value }), which nothing asks for now.
export function gearLine(g, paired, now) {
  const gear = g.gear;
  if (gear) {
    switch (gear.state) {
      case "pro":
        return {
          kind: "pro",
          text: gear.items
            ? `${pieces(gear.items)} today, sent to the addon ${relativeTime(gear.writtenAt, now)}`
            : `Nothing on today's list, sent to the addon ${relativeTime(gear.writtenAt, now)}`,
        };
      case "kept":
        return { kind: "pro", text: `${pieces(gear.items ?? 0)}, kept in the addon from ${relativeTime(gear.fetchedAt, now)}` };
      case "notPro":
        return { kind: "free" };
      default:
        return null;
    }
  }
  return null;
}

export const GEAR_FREE_TEXT = "With Pro, the Companion brings it into the addon.";

// How to get the code, the same words on the Status plate and in Settings.
export const PAIR_HOW = "On goldcap.gg, sign in and open Account, press Show pairing code, and type the code in Settings here within 15 minutes.";

// ---------- the addon ----------

// True when version `a` ("1.2.3") is older than `b`, compared number by number.
function olderThan(a, b) {
  const pa = String(a).split(".").map(Number);
  const pb = String(b).split(".").map(Number);
  for (let i = 0; i < 3; i++) {
    if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) < (pb[i] || 0);
  }
  return false;
}

// The GoldCap addon in one game install, from the Rust side's `AddonLine`: `{ version, detail,
// tone, error?, action? }`, or null when the Companion does not manage the addon there (the
// setting is off). A plate shows a managed copy as a version pill and anything else as its own
// lines. `action` exists only for an addon another app keeps: the button that hands it over.
export function addonCard(line, now) {
  if (line.kind === "off") return null;
  switch (line.kind) {
    case "managed":
      return {
        version: line.installedVersion ?? "",
        detail: line.updatedAt
          ? `Kept up to date by the Companion. Updated ${relativeTime(line.updatedAt, now)}.`
          : "Installed by the Companion.",
        tone: "ok",
      };
    case "foreign":
      // No readable version means a linked or development copy: handing it over could never do
      // anything, so say why instead of offering the button.
      if (!line.installedVersion) {
        return {
          version: "",
          detail: "GoldCap here is a linked or development copy, so the Companion leaves it alone.",
          tone: "idle",
        };
      }
      // A copy installed by hand is updated by nothing, so this never claims another app keeps it current.
      return {
        version: line.installedVersion,
        detail:
          line.availableVersion && olderThan(line.installedVersion, line.availableVersion)
            ? `Another app or a manual install looks after GoldCap here. Addon ${line.availableVersion} is out.`
            : "Another app or a manual install looks after GoldCap here, so the Companion leaves it alone.",
        tone: "idle",
        action: { label: "Let the Companion update it", dir: line.dir },
      };
    case "takenOver":
      return { version: line.installedVersion ?? "", detail: "The Companion will update it with the next release.", tone: "idle" };
    case "waiting":
      // An error here says why the Companion could not check the game, so the line does not blame the game.
      if (line.error) {
        return {
          version: line.installedVersion ?? "",
          detail: `Addon ${line.availableVersion} is ready. The Companion cannot tell whether the game is open, so it waits.`,
          tone: "idle",
          error: line.error,
        };
      }
      return {
        version: line.installedVersion ?? "",
        detail: `Addon ${line.availableVersion} is ready, it installs when you close the game.`,
        tone: "idle",
      };
    case "failed":
      // The Companion looks again in two minutes, then less often while it keeps failing.
      return {
        version: line.installedVersion ?? "",
        detail: `The addon could not be ${line.installedVersion ? "updated" : "installed"} this time. The Companion will try again.`,
        tone: "broken",
        error: line.error ?? "",
      };
    default:
      return null;
  }
}

// True when one of an addon check's lines installed the addon at or after `since` (unix seconds,
// taken before the check). A line keeps its last change from earlier checks, so the wizard run a
// second time must not announce an install it did not make.
export function addonInstalledSince(lines, since) {
  return lines.some((l) => l.lastChange === "installed" && (l.updatedAt ?? 0) >= since);
}

// ---------- first run and Settings ----------

// What ticking WoW: Forever in Settings saves when it has no folder yet: the root auto-detect
// finds (`detect`, what the wizard offers), else the folder the player picks (`pick`). Null when
// nothing was found and the picker was cancelled. A detection that fails falls back to the
// picker; a pick that fails throws, so its message reaches the player. Finding the folder that is
// already set is finding nothing: the player asked because it does not work.
export async function foreverRootPatch(detect, pick) {
  let root = "";
  try {
    const found = await detect();
    root = (!found?.foreverUnchanged && found?.foreverRootPath) || "";
  } catch {
    /* the picker still works */
  }
  if (!root) root = (await pick()) || "";
  return root ? { foreverRootPath: root, foreverEnabled: true } : null;
}

// The Connect step's lead: pairing adds things, prices come without it, in either game.
export function connectLead(draft) {
  return draft.foreverEnabled ? "Everyone's prices come without it. Pairing adds:" : "Prices come without it. Pairing adds:";
}

// What the Account section says, and in which tone, from the saved token and the snapshot.
// The PRO badge: the paired account has Pro on goldcap.gg (paying, a trial or a pass), as the site
// last told this pairing. Never while unpaired or refused, and never before the site has said.
export function hasPro(s) {
  return Boolean(s?.paired && !s.pairingRefused && s.accountPlan === "pro");
}

export const PRO_BADGE_TITLE = "Pro is active on your goldcap.gg account";

export function accountState(paired, refused, pro = false) {
  if (paired && refused) {
    return {
      tone: "broken",
      text: "Pairing refused. goldcap.gg no longer takes this computer's pairing: get a new code on goldcap.gg and pair again.",
    };
  }
  if (paired && pro) return { tone: "ok", text: "Paired with your Pro account. Your ledger uploads on every sync." };
  if (paired) return { tone: "ok", text: "Paired. Your ledger uploads on every sync." };
  return {
    tone: "idle",
    text: "Not paired. Nothing is uploaded: no WoW: Forever scans, no ledger. Prices still come, WoW: Forever's after your first auction house scan.",
  };
}
