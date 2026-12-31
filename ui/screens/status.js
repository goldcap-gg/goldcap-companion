import {
  statusHero,
  heroSub,
  foreverGames,
  retailWhere,
  retailRows,
  regionHintLine,
  foreverMarketLine,
  foreverRegion,
  foreverScanRow,
  foreverCrowdRow,
  foreverImpactLines,
  foreverPairLine,
  foreverNextStep,
  foreverReloadLine,
  gearLine,
  GEAR_FREE_TEXT,
  PAIR_HOW,
  addonCard,
  hasPro,
  PRO_BADGE_TITLE,
  foreverMissingText,
  FOREVER_UNSAVED_TEXT,
  foreverRootPatch,
} from "../lib/format.js";
import { brandMarkSvg } from "../lib/brandMark.js";
import { ICON, el, wowIcon, addonIcon, portrait, glyph, orb, outIcon } from "../lib/art.js";
import { gameParts, planStrip } from "./homePlate.js";

const POLL_MS = 5000;

const RETAIL_ICONS = { prices: ICON.prices, addon: ICON.written, ledger: ICON.ledger };

function nowSec() {
  return Math.floor(Date.now() / 1000);
}

// One row of a plate: an icon, the label, the value and the mark at its end. Returns the row and
// its value node, so the 1-second timer can re-date the value without rebuilding the row.
function srow(icon, { label, value, mark }, iconClass = "") {
  const row = el("div", "srow");
  const valueEl = el("span", `srow-value${mark === "broken" ? " bad" : ""}`, value);
  row.append(wowIcon(icon, 26, iconClass), el("span", "srow-label", label), valueEl, glyph(mark));
  return { row, valueEl };
}

// The reason under a row: in red monospace when something broke, quiet when it only explains.
function note(text, quiet = false) {
  return el("p", `srow-note${quiet ? " quiet" : " mono"}`, text);
}

function pill(version) {
  const p = el("span", "pill");
  p.append(addonIcon(20), el("span", "mono", `Addon ${version}`), glyph("ok", 14));
  return p;
}

// A plate's head: the game's portrait, its name and where it plays, with the faction's crest.
function plateHead(game, title, sub, faction) {
  const head = el("div", "plate-head");
  const words = el("div", "grow");
  words.append(el("h2", "", title));
  if (sub) {
    const line = el("p", "plate-sub");
    if (faction === "Horde" || faction === "Alliance") line.append(wowIcon(faction === "Horde" ? ICON.horde : ICON.alliance, 16));
    line.append(el("span", "", sub));
    words.append(line);
  }
  head.append(portrait(game), words);
  return head;
}

// The addon's own lines at the foot of a plate, when it needs more than a version pill: who keeps
// it, an error, and for a copy another app keeps, the button that hands it over.
function addonPart(c, onTakeOver) {
  const part = el("div", "addon-part");
  const head = el("div", "row");
  head.style.alignItems = "flex-start";
  const words = el("div", "grow");
  const title = el("p", "disp");
  title.style.cssText = "font-size:14px;line-height:19px";
  title.append("GoldCap addon");
  if (c.version) title.append(" ", el("span", "mono", c.version));
  words.append(title, el("p", "hint", c.detail));
  head.append(addonIcon(26), words);
  if (c.tone === "broken") head.append(glyph("broken"));
  part.append(head);
  if (c.error) part.append(note(c.error));
  if (c.action) {
    const button = el("button", "sbtn", c.action.label);
    button.type = "button";
    button.addEventListener("click", () => onTakeOver(c.action.dir, button));
    part.append(button);
  }
  return part;
}

// The addon on a plate: a pill in the head when the Companion keeps it and all is well, else its
// own lines at the foot.
function placeAddon(plate, head, c, onTakeOver) {
  if (!c) return;
  if (c.tone === "ok" && !c.error && !c.action) {
    if (c.version) head.append(pill(c.version));
    return;
  }
  plate.append(addonPart(c, onTakeOver));
}

// The Blue and purple gear block: lit for Pro, quiet with a link without it, or one plain row
// when no list came this time.
function gearBlock(line, onOpenList) {
  if (line.kind === "row") {
    return srow(ICON.gearPurple, { label: "Blue and purple gear", value: line.value, mark: "idle" }, "epic").row;
  }
  const free = line.kind === "free";
  const box = el("div", `gear${free ? " free" : ""}`);
  const pics = el("div", "gear-pics");
  pics.append(wowIcon(ICON.gearBlue, free ? 28 : 34, "rare"), wowIcon(ICON.gearPurple, free ? 30 : 36, "epic"));
  const words = el("div", "grow");
  const title = el("p", "gear-title");
  title.append(el("span", "", "Blue and purple gear"), el("span", "badge", "PRO"));
  words.append(title);
  if (free) {
    words.append(el("p", "gear-text", GEAR_FREE_TEXT));
    const link = el("button", "lbtn");
    link.type = "button";
    link.style.margin = "-6px 0 -8px";
    link.append(el("span", "", "See the list on goldcap.gg"), outIcon(13));
    link.addEventListener("click", onOpenList);
    words.append(link);
  } else {
    words.append(el("p", "gear-text", line.text));
  }
  box.append(pics, words);
  if (!free) box.append(glyph("ok"));
  return box;
}

// The impact row: how many prices the last scan updated, in gold, and what else it did.
function impactRow(lines) {
  const row = el("div", "srow");
  row.style.alignItems = "flex-start";
  const icon = wowIcon(ICON.impact);
  icon.style.marginTop = "2px";
  const words = el("div", "srow-label");
  if (lines.big) {
    const top = el("p");
    const big = el("span", "disp", lines.big);
    big.style.cssText = "color:var(--gold-hi);font-size:15px";
    top.append(big, " ", lines.label);
    words.append(top);
    if (lines.sub) words.append(el("p", "hint", lines.sub));
  } else {
    words.append(el("p", "", lines.sub));
  }
  row.append(icon, words);
  return row;
}

export function render(root, ctx) {
  root.classList.add("screen-status");

  const head = el("header", "hero-head");
  const brand = el("div", "brand-row");
  brand.innerHTML = brandMarkSvg(26);
  // The paired account's Pro, beside the name: shown once goldcap.gg has said so.
  const proBadge = el("span", "badge brand-badge", "PRO");
  proBadge.title = PRO_BADGE_TITLE;
  proBadge.hidden = true;
  brand.append(el("span", "brand-name", "GoldCap"), proBadge);
  const settings = el("button", "ibtn");
  settings.type = "button";
  settings.title = "Settings";
  settings.setAttribute("aria-label", "Settings");
  settings.append(wowIcon(ICON.settings, 34));
  settings.addEventListener("click", () => ctx.show("settings"));
  brand.append(settings);

  const heroLine = el("div", "hero-line");
  const heroWords = el("div", "grow");
  const heroTitle = el("h1");
  const heroSubEl = el("p", "hero-sub");
  heroWords.append(heroTitle, heroSubEl);
  let heroOrb = orb("idle");
  heroLine.append(heroOrb, heroWords);
  head.append(brand, heroLine);

  const body = el("main", "status-body scroll");

  const syncButton = el("button", "rbtn", "Sync now");
  syncButton.type = "button";
  const pairAgain = el("button", "rbtn", "Pair again");
  pairAgain.type = "button";
  pairAgain.addEventListener("click", goPair);
  const buttons = el("div", "buttons");
  const version = el("p", "version mono");
  const foot = el("footer", "status-foot");
  foot.append(buttons, version);

  root.append(head, body, foot);

  let snapshot = null;
  let disposed = false;
  // Painters for the words that carry an age, re-run every second without rebuilding the plates
  // (which would throw focus out of a button the player is on).
  let timed = [];

  function goPair() {
    ctx.show("settings", { focus: "pair" });
  }

  // `own`: the account's own numbers and links, the same for every Forever install, so the first
  // plate carries them.
  function foreverPlate(g, s, addonByFolder, now, own) {
    const plate = el("section", "plate");
    const c = addonByFolder.get(g.folder) ?? null;
    addonByFolder.delete(g.folder);
    const headEl = plateHead("forever", "WoW: Forever", foreverMarketLine(g), g.faction);
    const rows = el("div", "rows");
    plate.append(headEl, ...own, rows);

    const scanNow = foreverScanRow(g, s.paired, now);
    const scan = srow(ICON.scan, scanNow);
    rows.append(scan.row);
    if (scanNow.note) rows.append(note(scanNow.note, true));
    timed.push((t) => (scan.valueEl.textContent = foreverScanRow(g, s.paired, t).value));

    const crowd = srow(ICON.everyone, foreverCrowdRow(g, now));
    rows.append(crowd.row);
    timed.push((t) => (crowd.valueEl.textContent = foreverCrowdRow(g, t).value));

    const impact = foreverImpactLines(g);
    if (impact) rows.append(impactRow(impact));

    const gear = gearLine(g, s.paired, now);
    if (gear) {
      const block = gearBlock(gear, () => openList(g));
      rows.append(block);
      if (gear.kind === "pro") {
        const text = block.querySelector(".gear-text");
        timed.push((t) => (text.textContent = gearLine(g, s.paired, t)?.text ?? text.textContent));
      }
    }

    // A note the site sent back: a wait is said quietly, anything else is a reason.
    if (g.note) rows.append(note(g.note, g.waiting));

    const next = foreverNextStep(g, s.paired);
    if (next) plate.append(el("p", "quiet-line", next));

    const reload = foreverReloadLine(g);
    if (reload) plate.append(el("p", "quiet-line", reload));

    if (s.foreverUnsaved) plate.append(foreverFolderPart(s.foreverUnsaved, FOREVER_UNSAVED_TEXT));

    // Not paired: everyone's prices still come and the player's own scans stay home. Said, with
    // the way to share them.
    const pairText = foreverPairLine(g, s.paired);
    if (pairText) {
      const part = el("div", "addon-part");
      const pair = el("button", "sbtn", "Pair");
      pair.type = "button";
      pair.addEventListener("click", goPair);
      part.append(el("p", "hint", pairText), el("p", "hint", PAIR_HOW), pair);
      plate.append(part);
    }

    placeAddon(plate, headEl, c, takeOver);
    return plate;
  }

  // The folder the player set, what is wrong with it, and the button that finds the right one.
  function foreverFolderPart(folder, text) {
    const part = el("div", "addon-part");
    const find = el("button", "sbtn", "Find WoW: Forever");
    find.type = "button";
    find.addEventListener("click", () => findForever(find));
    part.append(el("p", "mono path-text", folder), el("p", "hint", text), find);
    return part;
  }

  function foreverMissingPlate(s) {
    const plate = el("section", "plate");
    plate.append(plateHead("forever", "WoW: Forever", "", null), foreverFolderPart(s.foreverMissing, foreverMissingText(s)));
    return plate;
  }

  function retailPlate(s, addon, now) {
    const plate = el("section", "plate");
    const headEl = plateHead("retail", "Retail", retailWhere(s), null);
    plate.append(headEl);

    // The player's own files point at another region than the saved one: said, with the one click
    // that fixes it. Never switched without that click.
    if (s.regionHint) {
      const ask = el("div", "ask");
      const sw = el("button", "rbtn h44", `Switch to ${s.regionHint.toUpperCase()}`);
      sw.type = "button";
      sw.addEventListener("click", () => switchRegion(s.regionHint, sw));
      ask.append(wowIcon(ICON.region, 32), el("p", "", regionHintLine(s.regionHint, s.region)), sw);
      plate.append(ask);
    }

    plate.append(...gameParts(s.home, "retail", now, openLink));

    const rows = el("div", "rows");
    plate.append(rows);
    for (const r of retailRows(s, now)) {
      const { row, valueEl } = srow(RETAIL_ICONS[r.key], r);
      rows.append(row);
      const noteEl = r.note ? note(r.note) : null;
      if (noteEl) rows.append(noteEl);
      timed.push((t) => {
        const fresh = retailRows(s, t).find((x) => x.key === r.key);
        valueEl.textContent = fresh.value;
        if (noteEl) noteEl.textContent = fresh.note;
      });
      // Pairing is the one thing the ledger row can ask for, and only before any pairing.
      if (r.key === "ledger" && s.configured && !s.paired && s.ledger.state === "notConnected") {
        const pair = el("button", "sbtn", "Pair");
        pair.type = "button";
        pair.style.alignSelf = "flex-end";
        pair.addEventListener("click", goPair);
        rows.append(pair);
      }
    }

    placeAddon(plate, headEl, addon, takeOver);
    return plate;
  }

  // An addon line whose game has no plate here (the game is off): a small plate of its own.
  function addonPlate(c, game) {
    const plate = el("section", "plate");
    const headEl = plateHead(game, game === "forever" ? "WoW: Forever" : "Retail", "", null);
    plate.append(headEl);
    placeAddon(plate, headEl, c, takeOver);
    return plate;
  }

  function paintSnapshot() {
    if (!snapshot) return;
    const s = snapshot;
    const now = nowSec();
    timed = [];

    const hero = statusHero(s);
    const nextOrb = orb(hero.state);
    if (s.syncing) nextOrb.classList.add("pulse");
    heroOrb.replaceWith(nextOrb);
    heroOrb = nextOrb;
    heroTitle.textContent = hero.title;
    proBadge.hidden = !hasPro(s);

    // The addon in each game install goes on the plate of the game it sits in: a Forever plate
    // takes the line for its own folder, the Retail plate the Retail one.
    const lines = (s.addons ?? []).map((line) => ({ line, card: addonCard(line, now) })).filter((x) => x.card);
    const byFolder = new Map(lines.filter((x) => x.line.game === "forever").map((x) => [x.line.folder, x.card]));
    const retailAddon = lines.find((x) => x.line.game === "retail")?.card ?? null;

    const plates = [];
    if (!s.configured) {
      const plate = el("section", "plate stack");
      const go = el("button", "sbtn", "Set up GoldCap");
      go.type = "button";
      go.addEventListener("click", () => ctx.show("wizard"));
      plate.append(el("p", "hint", "Pick your games to start: prices come once a game folder is set."), go);
      plates.push(plate);
    }
    const plan = planStrip(s.home, now, openLink);
    if (plan) plates.push(plan);
    foreverGames(s).forEach((g, i) => {
      const own = i === 0 ? gameParts(s.home, "forever", now, openLink) : [];
      plates.push(foreverPlate(g, s, byFolder, now, own));
    });
    if (s.foreverMissing) plates.push(foreverMissingPlate(s));
    if (s.retailEnabled) plates.push(retailPlate(s, retailAddon, now));
    for (const c of byFolder.values()) plates.push(addonPlate(c, "forever"));
    if (!s.retailEnabled && retailAddon) plates.push(addonPlate(retailAddon, "retail"));
    body.replaceChildren(...plates);

    syncButton.disabled = s.syncing || !s.configured;
    // Pairing refused: pairing again is the main thing to do, and syncing steps aside.
    syncButton.className = s.pairingRefused ? "sbtn" : "rbtn";
    syncButton.style.cssText = s.pairingRefused ? "min-height:48px;flex:none" : "";
    buttons.replaceChildren(...(s.pairingRefused ? [syncButton, pairAgain] : [syncButton]));
    version.textContent = `v${s.version}`;
    paintTime();
  }

  function paintTime() {
    if (!snapshot) return;
    const t = nowSec();
    heroSubEl.textContent = heroSub(snapshot, t);
    for (const paint of timed) paint(t);
  }

  function openLink(id) {
    ctx.api.openHomeLink(id).catch((e) => {
      if (!disposed) ctx.toast(String(e), true);
    });
  }

  function openList(g) {
    ctx.api.openForeverList(foreverRegion(g)).catch((e) => {
      if (!disposed) ctx.toast(String(e), true);
    });
  }

  // Saved like any Settings change, then synced right away. The pinned realm belonged to the old
  // region, so it goes too: auto mode follows the last played realm on the new one.
  async function switchRegion(region, button) {
    button.disabled = true;
    try {
      const config = await ctx.api.getConfig();
      await ctx.api.saveConfig({ ...config, region, realmSlug: "" });
      await ctx.api.syncNow();
      if (disposed) return;
      setTimeout(refresh, 1200);
    } catch (e) {
      if (disposed) return;
      ctx.toast(String(e), true);
      button.disabled = false;
    }
  }

  // What a tick in Settings does: the folder auto-detect finds, else the one the player picks.
  // Leaving the screen while the picker is open drops the pick, as Settings does with its own.
  async function findForever(button) {
    button.disabled = true;
    try {
      const patch = await foreverRootPatch(ctx.api.detectInstalls, ctx.api.pickForeverRoot);
      if (disposed) return;
      if (patch) {
        await ctx.api.saveConfig({ ...(await ctx.api.getConfig()), ...patch });
        // The addon goes in there now, not at its next scheduled look; its line says how it went.
        ctx.api.addonCheckNow().catch(() => {});
        await ctx.api.syncNow();
      }
      if (disposed) return;
      button.disabled = false;
      if (patch) setTimeout(refresh, 1200);
    } catch (e) {
      if (disposed) return;
      ctx.toast(String(e), true);
      button.disabled = false;
    }
  }

  async function takeOver(dir, button) {
    button.disabled = true;
    const label = button.textContent;
    button.textContent = "Handing it over";
    try {
      await ctx.api.addonTakeOver(dir);
      if (disposed) return;
      await refresh();
    } catch (e) {
      if (disposed) return;
      ctx.toast(String(e), true);
      button.textContent = label;
      button.disabled = false;
    }
  }

  async function refresh() {
    try {
      const s = await ctx.api.getStatus();
      if (disposed) return;
      // Most polls report what the last one did. Rebuilding the plates then would throw focus out
      // of a button (and restart the orb's pulse) for nothing, so only repaint on a change.
      const unchanged = snapshot && JSON.stringify(s) === JSON.stringify(snapshot);
      snapshot = s;
      if (unchanged) paintTime();
      else paintSnapshot();
    } catch (e) {
      if (disposed) return;
      ctx.toast(String(e), true);
    }
  }

  syncButton.addEventListener("click", async () => {
    syncButton.disabled = true;
    try {
      await ctx.api.syncNow();
      if (disposed) return;
      // Show the sync at once rather than waiting up to a poll for the backend to say it started.
      if (snapshot) {
        snapshot = { ...snapshot, syncing: true };
        paintSnapshot();
      }
      setTimeout(refresh, 1200);
    } catch (e) {
      if (disposed) return;
      ctx.toast(String(e), true);
      syncButton.disabled = false;
    }
  });

  refresh();
  const poll = setInterval(refresh, POLL_MS);
  // Apart from the poll, so ages and the countdown keep moving while a request is in flight.
  const tick = setInterval(paintTime, 1000);

  return {
    dispose() {
      disposed = true;
      clearInterval(poll);
      clearInterval(tick);
    },
  };
}
