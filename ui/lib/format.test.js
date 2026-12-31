import { test } from "node:test";
import assert from "node:assert/strict";
import {
  relativeTime,
  countdown,
  nextSyncLine,
  groupDigits,
  formatPairCode,
  statusHero,
  heroSub,
  retailWhere,
  retailRows,
  foreverRegion,
  foreverScanRow,
  foreverCrowdRow,
  foreverReloadLine,
  gearLine,
  foreverMarketLine,
  foreverRuleset,
  foreverImpactLines,
  foreverPairLine,
  foreverNextStep,
  regionHintLine,
  connectLead,
  accountState,
  hasPro,
  addonCard,
  addonInstalledSince,
  foreverRootPatch,
} from "./format.js";

const NOW = 1_785_600_000;

test("relativeTime says 'just now' inside a minute", () => {
  assert.equal(relativeTime(NOW - 5, NOW), "just now");
  assert.equal(relativeTime(NOW - 59, NOW), "just now");
});

test("relativeTime counts minutes, hours and days", () => {
  assert.equal(relativeTime(NOW - 60, NOW), "1 min ago");
  assert.equal(relativeTime(NOW - 240, NOW), "4 min ago");
  assert.equal(relativeTime(NOW - 3 * 3600, NOW), "3 h ago");
  assert.equal(relativeTime(NOW - 2 * 86400, NOW), "2 d ago");
});

test("relativeTime treats a clock skewed into the future as now", () => {
  assert.equal(relativeTime(NOW + 120, NOW), "just now");
});

test("relativeTime returns an empty string for a missing timestamp", () => {
  assert.equal(relativeTime(null, NOW), "");
  assert.equal(relativeTime(undefined, NOW), "");
});

test("countdown rounds up so it never shows a stale zero", () => {
  assert.equal(countdown(NOW + 1560, NOW), "26 min");
  assert.equal(countdown(NOW + 61, NOW), "2 min");
  assert.equal(countdown(NOW + 30, NOW), "1 min");
});

test("countdown reports an elapsed schedule as due", () => {
  assert.equal(countdown(NOW - 10, NOW), "due");
  assert.equal(countdown(null, NOW), "");
});

test("countdown switches to hours past 90 minutes", () => {
  assert.equal(countdown(NOW + 2 * 3600, NOW), "2 h");
});

test("groupDigits uses thin separators", () => {
  // U+2009 THIN SPACE, spelled out: a literal space here would pass in the
  // editor and fail in the runner.
  assert.equal(groupDigits(142), "142");
  assert.equal(groupDigits(1245300), "1\u2009245\u2009300");
  assert.equal(groupDigits(0), "0");
});

test("formatPairCode upper-cases and hyphenates as you type", () => {
  assert.equal(formatPairCode("abcd1234"), "ABCD-1234");
  assert.equal(formatPairCode("abcd-1234"), "ABCD-1234");
  assert.equal(formatPairCode("ab"), "AB");
  assert.equal(formatPairCode("abcde"), "ABCD-E");
});

test("formatPairCode drops junk and caps the length", () => {
  assert.equal(formatPairCode("ab cd!12 34xyz"), "ABCD-1234");
});

test("foreverMarketLine names a market the way goldcap.gg does: region, server type, faction", () => {
  const live = { market: "eu-camwow-eu5-realm-7-pve-horde", realm: "CAMWOW EU5 Realm 7 PvE", faction: "Horde" };
  assert.equal(foreverMarketLine(live), "EU · Normal · Horde");
  assert.equal(foreverMarketLine({ ...live, market: "us-camwow-us2-realm-11-rp-alliance", realm: "CAMWOW US2 Realm 11 RP", faction: "Alliance" }), "US · RP · Alliance");
  assert.equal(foreverMarketLine({ market: "us-beta-classic-beta-pve-2-horde", realm: "Classic Beta PvE 2", faction: "Horde" }), "US · Beta · Horde");
  assert.equal(foreverMarketLine({ realm: "Classic Beta PvE 2", faction: "Horde" }), "Beta · Horde");
  assert.equal(foreverMarketLine({ realm: "CAMWOW EU5 Realm 7 PvE" }), "Normal");
  assert.equal(foreverMarketLine({}), "");
});

test("foreverMarketLine keeps the game's name only when it states no server type", () => {
  assert.equal(foreverMarketLine({ market: "eu-thunderfury-horde", realm: "Thunderfury", faction: "Horde" }), "EU · Thunderfury · Horde");
  assert.equal(foreverMarketLine({ market: "xx-odd", realm: "Thunderfury", faction: "Horde" }), "Thunderfury · Horde");
});

test("foreverRuleset reads whole words only, like the site", () => {
  const cases = [
    ["CAMWOW EU5 Realm 7 PvE", "normal"], ["Whitemane Normal", "normal"], ["Firemaw (PvP)", "pvp"],
    ["Thunderstrike rp 3", "rp"], ["Thunderstrike RP-PvP", "rppvp"], ["Thunderstrike RPPvP", "rppvp"],
    ["Thunderstrike PvP-RP", "rppvp"], ["Thunderstrike RP PvE", null], ["PvE PvP", null],
    ["Normality", null], ["Pvpland", null], ["", null], [undefined, null],
  ];
  for (const [name, want] of cases) assert.equal(foreverRuleset(name), want, String(name));
});

const impact = (over) => ({
  at: 1790464249, sentAt: 1790464300, updated: 412, onlyYours: 38, first: false,
  realm: "Classic Beta PvE 2", faction: "Alliance", ...over,
});

test("foreverImpactLines names the market with its region when the install has one", () => {
  const g = { market: "eu-camwow-eu5-realm-7-pve-horde", impact: impact({ realm: "CAMWOW EU5 Realm 7 PvE", faction: "Horde" }) };
  assert.equal(foreverImpactLines(g).label, "prices updated on EU · Normal · Horde");
});

test("foreverImpactLines is null without an impact, so the card shows nothing new", () => {
  assert.equal(foreverImpactLines({}), null);
  assert.equal(foreverImpactLines({ impact: null }), null);
});

test("foreverImpactLines: prices updated, with how many nobody else had", () => {
  assert.deepEqual(foreverImpactLines({ impact: impact() }), {
    big: "412",
    label: "prices updated on Beta · Alliance",
    sub: "38 of them nobody else had in the last 24 hours.",
  });
});

test("foreverImpactLines: nobody-else count is left out when it is zero", () => {
  assert.deepEqual(foreverImpactLines({ impact: impact({ onlyYours: 0 }) }), {
    big: "412",
    label: "prices updated on Beta · Alliance",
    sub: "",
  });
});

test("foreverImpactLines: the first scan on a market says the player opened it", () => {
  assert.deepEqual(foreverImpactLines({ impact: impact({ first: true, updated: 2210, onlyYours: 2210, faction: "Horde" }) }), {
    big: "",
    label: "",
    sub: "You opened Beta · Horde: its first 2\u2009210 prices are yours.",
  });
});

test("foreverImpactLines: a scan that updated nothing says so, even on an opened market", () => {
  const sub = "Your last scan updated no prices on Beta · Alliance.";
  assert.deepEqual(foreverImpactLines({ impact: impact({ updated: 0, onlyYours: 0 }) }), { big: "", label: "", sub });
  assert.deepEqual(foreverImpactLines({ impact: impact({ updated: 0, onlyYours: 0, first: true }) }), { big: "", label: "", sub });
});

test("foreverImpactLines: a scan whose market nobody named yet says 'your market'", () => {
  assert.equal(foreverImpactLines({ impact: impact({ realm: "", faction: "Horde" }) }).label, "prices updated on your market");
});

test("foreverImpactLines groups digits and names a market without a faction by its server type alone", () => {
  const lines = foreverImpactLines({ impact: impact({ updated: 12345, onlyYours: 1200, faction: null }) });
  assert.equal(lines.big, "12\u2009345");
  assert.equal(lines.label, "prices updated on Beta");
  assert.equal(lines.sub, "1\u2009200 of them nobody else had in the last 24 hours.");
  assert.equal(foreverImpactLines({ impact: impact({ updated: 1, onlyYours: 1, faction: undefined }) }).big, "1");
});

const line = (over) => ({
  dir: "C:\\WoW\\_retail_\\Interface\\AddOns",
  folder: "_retail_",
  game: "retail",
  kind: "managed",
  installedVersion: "0.22.0",
  availableVersion: "0.22.0",
  updatedAt: null,
  lastChange: null,
  error: null,
  ...over,
});

test("addonCard: managed says when the Companion last updated it", () => {
  const c = addonCard(line({ updatedAt: NOW - 240, lastChange: "updated" }), NOW);
  assert.equal(c.version, "0.22.0");
  assert.equal(c.detail, "Kept up to date by the Companion. Updated 4 min ago.");
  assert.equal(c.tone, "ok");
  assert.equal(c.action, undefined);
});

test("addonCard: managed without a time says it was installed", () => {
  const c = addonCard(line(), NOW);
  assert.equal(c.detail, "Installed by the Companion.");
});

test("addonCard: foreign says another app or a manual install looks after it", () => {
  const c = addonCard(
    line({ kind: "foreign", game: "forever", folder: "_classic_beta_", installedVersion: "0.21.0", availableVersion: "0.21.0" }),
    NOW,
  );
  assert.equal(c.version, "0.21.0");
  assert.equal(c.detail, "Another app or a manual install looks after GoldCap here, so the Companion leaves it alone.");
});

test("addonCard: foreign behind the latest release says which one is out", () => {
  const c = addonCard(line({ kind: "foreign", installedVersion: "0.9.0", availableVersion: "0.23.0" }), NOW);
  assert.equal(c.detail, "Another app or a manual install looks after GoldCap here. Addon 0.23.0 is out.");
  const ahead = addonCard(line({ kind: "foreign", installedVersion: "0.24.0", availableVersion: "0.23.0" }), NOW);
  assert.doesNotMatch(ahead.detail, /is out/);
});

test("addonCard: foreign has the take-over action, naming the Companion as every other line does", () => {
  const c = addonCard(line({ kind: "foreign", installedVersion: "0.21.0" }), NOW);
  assert.deepEqual(c.action, { label: "Let the Companion update it", dir: line().dir });
});

test("addonCard: a foreign copy with no readable version has no button and says why", () => {
  const c = addonCard(line({ kind: "foreign", installedVersion: null }), NOW);
  assert.equal(c.action, undefined);
  assert.match(c.detail, /linked or development copy/);
});

test("addonCard: taken over names the installed version", () => {
  const c = addonCard(line({ kind: "takenOver", installedVersion: "0.21.0" }), NOW);
  assert.equal(c.version, "0.21.0");
  assert.equal(c.detail, "The Companion will update it with the next release.");
  assert.equal(c.action, undefined);
});

test("addonCard: waiting names the version that is ready", () => {
  const c = addonCard(line({ kind: "waiting", installedVersion: null, availableVersion: "0.23.0" }), NOW);
  assert.equal(c.version, "");
  assert.equal(c.detail, "Addon 0.23.0 is ready, it installs when you close the game.");
});

test("addonCard: waiting because the game cannot be checked says so, not that the game is open", () => {
  const c = addonCard(
    line({ kind: "waiting", installedVersion: null, availableVersion: "0.23.0", error: "the list of running programs cannot be read: denied" }),
    NOW,
  );
  assert.equal(c.detail, "Addon 0.23.0 is ready. The Companion cannot tell whether the game is open, so it waits.");
  assert.equal(c.error, "the list of running programs cannot be read: denied");
  assert.equal(c.tone, "idle");
});

test("addonCard: failed says the Companion tries again and carries the error", () => {
  const c = addonCard(line({ kind: "failed", error: "could not move the new addon in: denied" }), NOW);
  assert.equal(c.detail, "The addon could not be updated this time. The Companion will try again.");
  assert.equal(c.error, "could not move the new addon in: denied");
  assert.equal(c.tone, "broken");
});

test("addonCard: a failed first install says installed, not updated", () => {
  const c = addonCard(line({ kind: "failed", installedVersion: null, error: "timed out" }), NOW);
  assert.equal(c.detail, "The addon could not be installed this time. The Companion will try again.");
});

test("addonInstalledSince: only an install from this check counts", () => {
  const since = NOW - 5;
  assert.equal(addonInstalledSince([line({ lastChange: "installed", updatedAt: NOW })], since), true);
  // Installed on an earlier pass: a wizard run again must not announce it again.
  assert.equal(addonInstalledSince([line({ lastChange: "installed", updatedAt: NOW - 3600 })], since), false);
  assert.equal(addonInstalledSince([line({ lastChange: "updated", updatedAt: NOW })], since), false);
  assert.equal(addonInstalledSince([], since), false);
});

test("foreverRootPatch: a detected root is used and the picker never opens", async () => {
  let picked = 0;
  const pick = async () => (picked++, "/picked");
  const patch = await foreverRootPatch(async () => ({ foreverRootPath: "/wow" }), pick);
  assert.deepEqual(patch, { foreverRootPath: "/wow", foreverEnabled: true });
  assert.equal(picked, 0);
});

test("foreverRootPatch: the picker opens only when detection finds nothing or fails", async () => {
  const pick = async () => "/picked";
  const want = { foreverRootPath: "/picked", foreverEnabled: true };
  assert.deepEqual(await foreverRootPatch(async () => ({ foreverRootPath: "" }), pick), want);
  assert.deepEqual(await foreverRootPatch(async () => { throw new Error("no"); }, pick), want);
  assert.equal(await foreverRootPatch(async () => ({}), async () => null), null, "picker cancelled");
  await assert.rejects(
    foreverRootPatch(async () => ({}), async () => { throw new Error("No World of Warcraft install found"); }),
    /No World of Warcraft install found/,
  );
});

test("foreverRootPatch: finding the folder that is already set opens the picker", async () => {
  const detect = async () => ({ foreverRootPath: "/wow" });
  const picked = { foreverRootPath: "/picked", foreverEnabled: true };
  assert.deepEqual(await foreverRootPatch(detect, async () => "/picked", "/wow"), picked);
  assert.deepEqual(await foreverRootPatch(detect, async () => "/picked", "/old"), { foreverRootPath: "/wow", foreverEnabled: true });
});

test("addonCard: no card when the companion does not manage the addon", () => {
  assert.equal(addonCard(line({ kind: "off" }), NOW), null);
});

test("foreverPairLine: nothing once paired; unpaired, prices still come and pairing shares the scans", () => {
  assert.equal(foreverPairLine({ lastScanAt: NOW }, true), null);
  assert.equal(foreverPairLine({}, true), null);
  const line = foreverPairLine({}, false);
  assert.match(line, /^Everyone's prices come without pairing, after your first auction house scan\./);
  assert.match(line, /also share your own scans\.$/);
  assert.equal(foreverPairLine({ lastScanAt: NOW - 600, market: "m" }, false), line);
  // A scan on disk whose market goldcap.gg cannot name yet: why no prices came, no promise.
  assert.match(foreverPairLine({ lastScanAt: NOW - 600 }, false), /^goldcap\.gg does not know your auction house yet/);
});

test("connectLead: prices come without pairing, in either game", () => {
  assert.equal(connectLead({ foreverEnabled: true }), "Everyone's prices come without it. Pairing adds:");
  assert.equal(connectLead({ foreverEnabled: false }), "Prices come without it. Pairing adds:");
});

test("foreverNextStep: the one thing to do in game, until a scan is on disk (unpaired) or sent (paired)", () => {
  assert.match(foreverNextStep({}, false), /^Next: open the auction house in WoW: Forever .*\/reload\.$/);
  assert.equal(foreverNextStep({ lastScanAt: NOW }, false), null, "unpaired: a scan on disk is all the market lookup needs");
  assert.match(foreverNextStep({ lastScanAt: NOW }, true), /^Next:/, "paired: not sent yet");
  assert.equal(foreverNextStep({ lastSentAt: NOW }, true), null);
  assert.equal(foreverNextStep({ skipped: "Your last scan has no realm name" }, true), null, "a skipped scan says what to do instead");
  assert.equal(foreverNextStep({ skipped: "Your last scan has no realm name" }, false), null);
});

const okStage = (at) => ({ state: "ok", at, detail: "Fetched from goldcap.gg", error: null });
const snap = (over) => ({
  configured: true, paired: true, retailEnabled: false, foreverEnabled: true, region: "eu",
  pairingRefused: false, siteUnreachable: false, syncing: false, nextTickAt: NOW + 1560,
  prices: okStage(NOW - 240), addon: okStage(NOW - 240), ledger: { ...okStage(NOW - 240), detail: "142 rows sent" },
  games: [], ...over,
});
const fg = (over) => ({ folder: "_forever_", game: "forever", ...over });

test("statusHero: a scan that was not sent outranks waiting and everything works", () => {
  const skipped = fg({ skipped: "Your last scan has no realm name, so it was not sent. Update the GoldCap addon." });
  assert.deepEqual(statusHero(snap({ games: [fg({})] })), { state: "idle", title: "Waiting for your first scan" });
  assert.deepEqual(statusHero(snap({ games: [skipped] })), { state: "broken", title: "Your last WoW: Forever scan was not sent" });
  assert.equal(statusHero(snap({ games: [{ ...skipped, lastSentAt: NOW }] })).title, "Your last WoW: Forever scan was not sent");
  assert.equal(statusHero(snap({ retailEnabled: true, games: [skipped] })).title, "Your last WoW: Forever scan was not sent");
  assert.deepEqual(statusHero(snap({ games: [fg({ lastSentAt: NOW })] })), { state: "ok", title: "Everything works" });
  assert.equal(statusHero(snap({ retailEnabled: true, games: [] })).title, "Everything works");
});

test("statusHero: unpaired, everyone's prices in the addon is working, not a request to pair", () => {
  const unpaired = { paired: false };
  assert.equal(statusHero(snap({ ...unpaired, games: [fg({})] })).title, "Waiting for your first scan");
  assert.equal(statusHero(snap({ ...unpaired, games: [fg({ lastScanAt: NOW, crowdWrittenAt: NOW })] })).title, "Everything works");
  assert.equal(statusHero(snap({ ...unpaired, games: [fg({ lastScanAt: NOW })] })).title, "Waiting for prices for your auction house");
});

test("statusHero: a folder without WoW: Forever in it is broken, not waiting for a scan", () => {
  const s = snap({ foreverMissing: "/home/deck/Games/World of Warcraft" });
  assert.deepEqual(statusHero(s), { state: "broken", title: "WoW: Forever was not found" });
  assert.equal(statusHero({ ...s, pairingRefused: true }).title, "Pairing refused");
});

test("statusHero: a refused pairing comes first and is named as one", () => {
  const s = snap({ retailEnabled: true, pairingRefused: true, prices: { state: "broken", at: null, detail: "x", error: null } });
  assert.deepEqual(statusHero(s), { state: "broken", title: "Pairing refused" });
});

test("statusHero: Retail's earliest broken stage, then its earliest waiting one", () => {
  const broken = { state: "broken", at: null, detail: "x", error: null };
  const waiting = { state: "notConnected", at: null, detail: "x", error: null };
  assert.equal(statusHero(snap({ retailEnabled: true, addon: broken, ledger: broken })).title, "The addon is not receiving prices");
  assert.deepEqual(statusHero(snap({ retailEnabled: true, ledger: waiting })), { state: "idle", title: "Prices are flowing" });
  // Retail off: its stages say nothing, whatever they hold.
  assert.equal(statusHero(snap({ prices: broken, games: [fg({ lastSentAt: NOW })] })).title, "Everything works");
});

test("statusHero: a Forever scan waiting for goldcap.gg is waiting, not working", () => {
  assert.deepEqual(statusHero(snap({ games: [fg({ lastSentAt: NOW - 600, scanWaits: true })] })), { state: "idle", title: "Your scan waits for goldcap.gg" });
});

test("statusHero: a game turned off is not judged", () => {
  assert.equal(statusHero(snap({ foreverEnabled: false, retailEnabled: true, games: [fg({ skipped: "x" })] })).title, "Everything works");
});

test("statusHero: before setup, says so", () => {
  assert.deepEqual(statusHero(snap({ configured: false })), { state: "idle", title: "Not set up yet" });
});

test("heroSub: syncing, a refusal, an unreachable site, else the next sync", () => {
  assert.equal(heroSub(snap({}), NOW), "Next sync in 26 min");
  assert.equal(heroSub(snap({ syncing: true, siteUnreachable: true }), NOW), "Syncing now");
  assert.equal(heroSub(snap({ pairingRefused: true }), NOW), "Prices still come. Your scans and sales wait on this computer.");
  assert.equal(heroSub(snap({ siteUnreachable: true, nextTickAt: NOW + 60 }), NOW), "goldcap.gg can't be reached. Trying again in 1 min.");
  assert.equal(heroSub(snap({ siteUnreachable: true, nextTickAt: NOW - 1 }), NOW), "goldcap.gg can't be reached. Trying again soon.");
});

test("retailWhere: the realm's own name, never its slug", () => {
  assert.equal(retailWhere({ region: "eu", realmSlug: "tarren-mill", realmName: "Tarren Mill" }), "Tarren Mill · EU");
  assert.equal(retailWhere({ region: "eu", realmSlug: "", realmAuto: true, realmName: null }), "Your last played realm · EU");
  assert.equal(retailWhere({ region: "us", realmSlug: "area-52", realmAuto: false }), "Your pinned realm · US");
});

test("retailRows: items and age when fine, the reason under a broken row", () => {
  const ok = retailRows(snap({ retailEnabled: true, marketItems: 9439 }), NOW);
  assert.deepEqual(ok.map((r) => [r.label, r.value, r.mark]), [
    ["Prices from goldcap.gg", "9 439 items · 4 min ago", "ok"],
    ["Written to the addon", "4 min ago", "ok"],
    ["Ledger to the site", "142 rows sent · 4 min ago", "ok"],
  ]);
  const offline = retailRows(snap({
    retailEnabled: true,
    prices: { state: "broken", at: NOW - 7200, detail: "Could not reach goldcap.gg", error: "timed out after 60 s" },
    ledger: { state: "notConnected", at: NOW - 7200, detail: "8 rows wait for goldcap.gg", error: null },
  }), NOW);
  assert.deepEqual(offline[0], { key: "prices", label: "Prices from goldcap.gg", mark: "broken", value: "Could not reach goldcap.gg", note: "timed out after 60 s · last prices 2 h ago" });
  assert.equal(offline[2].value, "8 rows wait for goldcap.gg", "a waiting row carries no age");
  assert.equal(offline[2].mark, "idle");
});

test("foreverRegion: the market's own region, else EU", () => {
  assert.equal(foreverRegion({ market: "us-beta-classic-beta-pve-2-horde" }), "us");
  assert.equal(foreverRegion({ market: "eu-thunderfury-horde" }), "eu");
  assert.equal(foreverRegion({}), "eu");
  assert.equal(foreverRegion({ market: "zz-x" }), "eu");
});

test("foreverScanRow: refused, not sent, waiting, kept home, uploaded", () => {
  assert.deepEqual(foreverScanRow(fg({ unauthorized: true, lastSentAt: NOW }), true, NOW), { label: "Scan not uploaded", value: "pairing refused", mark: "broken", note: "" });
  assert.equal(foreverScanRow(fg({ skipped: "why" }), true, NOW).note, "why");
  assert.equal(foreverScanRow(fg({ scanWaits: true, lastSentAt: NOW }), true, NOW).value, "waits for goldcap.gg");
  assert.equal(foreverScanRow(fg({ lastScanAt: NOW }), false, NOW).value, "stay on this computer");
  assert.equal(foreverScanRow(fg({ lastSentAt: NOW - 720, sentItems: 2310 }), true, NOW).value, "2 310 items · 12 min ago");
  assert.equal(foreverScanRow(fg({}), true, NOW).label, "No scan uploaded yet");
});

test("foreverCrowdRow: everyone's prices, never crowd prices", () => {
  assert.deepEqual(foreverCrowdRow(fg({ crowdWrittenAt: NOW - 60 }), NOW), { label: "Everyone's prices written to the addon", value: "1 min ago", mark: "ok" });
  assert.equal(foreverCrowdRow(fg({}), NOW).value, "after your first scan");
  assert.equal(foreverCrowdRow(fg({ lastScanAt: NOW }), NOW).value, "once goldcap.gg knows your auction house");
});

test("foreverReloadLine: said only while the addon carries something the game has not loaded", () => {
  assert.equal(foreverReloadLine(fg({})), "");
  assert.match(foreverReloadLine(fg({ reloadForPrices: true })), /next \/reload or login\.$/);
});

test("gearLine: Pro says how many pieces went into the addon and when", () => {
  const gear = (over) => fg({ gear: { state: "pro", items: 37, writtenAt: NOW - 120, fetchedAt: NOW - 120, ...over } });
  assert.deepEqual(gearLine(gear({}), true, NOW), { kind: "pro", text: "37 pieces today, sent to the addon 2 min ago" });
  assert.equal(gearLine(gear({ items: 1 }), true, NOW).text, "1 piece today, sent to the addon 2 min ago");
  assert.equal(gearLine(gear({ items: 0 }), true, NOW).text, "Nothing on today's list, sent to the addon 2 min ago");
  assert.deepEqual(gearLine(gear({ state: "kept", fetchedAt: NOW - 7200 }), true, NOW), { kind: "pro", text: "37 pieces, kept in the addon from 2 h ago" });
});

test("gearLine: a list that came, one that only Pro gets, and otherwise nothing", () => {
  const gear = (state) => fg({ gear: { state, items: null, writtenAt: null, fetchedAt: null } });
  assert.deepEqual(gearLine(gear("notPro"), true, NOW), { kind: "free" });
  for (const state of ["unpaired", "noList", "failed"]) assert.equal(gearLine(gear(state), true, NOW), null, state);
  // Not asked for, paired or not, with prices or without: no line.
  assert.equal(gearLine(fg({}), true, NOW), null);
  assert.equal(gearLine(fg({}), false, NOW), null);
  assert.equal(gearLine(fg({ crowdWrittenAt: NOW }), false, NOW), null);
  assert.equal(gearLine(fg({ crowdWrittenAt: NOW }), true, NOW), null);
});

test("accountState: a refused pairing never reads as paired", () => {
  assert.equal(accountState(true, false).text, "Paired. Your ledger uploads on every sync.");
  assert.equal(accountState(true, true).tone, "broken");
  assert.match(accountState(true, true).text, /^Pairing refused\./);
  assert.doesNotMatch(accountState(true, true).text, /^Paired/);
  assert.match(accountState(false, false).text, /^Not paired\./);
});

test("hasPro: only a paired, unrefused account the site named Pro", () => {
  const paired = { paired: true, pairingRefused: false };
  assert.equal(hasPro({ ...paired, accountPlan: "pro" }), true);
  assert.equal(hasPro({ ...paired, accountPlan: "free" }), false);
  assert.equal(hasPro({ ...paired, accountPlan: null }), false, "no answer yet is not Pro");
  assert.equal(hasPro(paired), false, "a Companion from before the field sends none");
  assert.equal(hasPro({ ...paired, accountPlan: "pro", pairingRefused: true }), false, "a refused pairing shows no plan");
  assert.equal(hasPro({ paired: false, pairingRefused: false, accountPlan: "pro" }), false);
  assert.equal(hasPro(null), false);
});

test("accountState: a Pro account says so, only while the pairing works", () => {
  assert.equal(accountState(true, false, true).text, "Paired with your Pro account. Your ledger uploads on every sync.");
  assert.equal(accountState(true, false, false).text, "Paired. Your ledger uploads on every sync.");
  assert.equal(accountState(true, true, true).tone, "broken");
  assert.match(accountState(false, false, true).text, /^Not paired\./);
});

test("no line the window shows ends in an ellipsis or carries a dash it should not", () => {
  const lines = [
    heroSub(snap({ siteUnreachable: true, nextTickAt: NOW + 60 }), NOW),
    foreverReloadLine(fg({ reloadForPrices: true })),
    foreverNextStep(fg({}), true),
    foreverPairLine(fg({}), false),
    accountState(false, false).text,
    accountState(true, true).text,
    accountState(true, false, true).text,
    connectLead({ foreverEnabled: true }),
    ...retailRows(snap({ retailEnabled: true, marketItems: 9439 }), NOW).map((r) => r.value),
  ];
  for (const text of lines) assert.doesNotMatch(text, /[\u2026\u2013\u2014]/, text);
});

test("an overdue schedule reads as syncing soon, not as due", () => {
  assert.equal(nextSyncLine(NOW - 10, NOW), "Syncing soon");
  assert.equal(nextSyncLine(NOW, NOW), "Syncing soon");
  assert.equal(nextSyncLine(NOW + 61, NOW), "Next sync in 2 min");
  assert.equal(nextSyncLine(null, NOW), "");
});

test("regionHintLine names both regions in capitals", () => {
  assert.equal(regionHintLine("us", "eu"), "Your game files say you play on US, but GoldCap is set to EU.");
});
