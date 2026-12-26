// The player's own auction house on the Status screen: what sold while they were away, what the week
// made, the pages of goldcap.gg that go with it, and what there is to know about the plan. The
// words and numbers come from lib/home.js; this file only draws them. `open` opens one of the
// site's links by its id.

import { awayCard, statCells, planCard } from "../lib/home.js";
import { ICON, el, wowIcon, coinsEl, outIcon } from "../lib/art.js";

// One item in a slot of the bag: its icon in the colour of its quality, how many sold in the
// corner, the way the game counts a stack.
function slot(item) {
  const s = el("span", `slot q${item.quality ?? 1}`);
  s.append(wowIcon(item.icon, 40));
  if (item.quantity > 1) s.append(el("span", "slot-n", String(item.quantity)));
  s.title = item.quantity > 1 ? `${item.name} ×${item.quantity}` : item.name;
  return s;
}

// A slot whose item only Pro is told: the game's own sign for an item it does not know.
function lockedSlot() {
  const s = el("span", "slot unknown");
  s.append(wowIcon(ICON.unknown, 40));
  return s;
}

function awayBlock(card, game, open) {
  const box = el("div", "away");
  const head = el("div", "away-head");
  const words = el("div", "grow");
  words.append(el("h2", "", card.title));
  const sub = el("p", "away-sub");
  sub.append(card.since);
  for (const f of card.facts) sub.append(" · ", el("span", `fact ${f.kind}`, f.text));
  words.append(sub);
  head.append(wowIcon(ICON.mail, 40), words);
  if (card.copper !== null) head.append(coinsEl(card.copper, game, "away-sum"));
  box.append(head);

  if (card.items.length > 0 || card.locked > 0) {
    const slots = el("div", "slots");
    for (const item of card.items) slots.append(slot(item));
    if (card.more > 0) slots.append(el("span", "slots-more", `+${card.more}`));
    for (let i = 0; i < card.locked; i++) slots.append(lockedSlot());
    box.append(slots);
  }
  if (card.characters.length > 0) {
    const line = el("p", "who");
    for (const c of card.characters) {
      const one = el("span", "who-one");
      one.append(el("span", "who-name", c.name), coinsEl(c.copper, game));
      line.append(one);
    }
    box.append(line);
  }
  if (card.pro) {
    const line = el("p", "away-pro");
    const b = el("button", "linkbtn", card.pro.action);
    b.type = "button";
    b.append(outIcon(12));
    b.addEventListener("click", () => open(card.pro.id));
    line.append(el("span", "", card.pro.text), " ", b);
    box.append(line);
  }
  return box;
}

function statsRow(cells, game) {
  const row = el("div", "stats");
  for (const c of cells) {
    const cell = el("div", `stat${c.locked ? " locked" : ""}`);
    cell.append(el("p", "stat-label", c.label));
    const value = el("p", "stat-value");
    if (c.locked) value.append(el("span", "badge", "PRO"));
    else value.append(coinsEl(c.copper, game, c.negative ? "loss" : ""));
    cell.append(value, el("p", "stat-note", c.note));
    row.append(cell);
  }
  return row;
}

function linksRow(links, open) {
  const row = el("nav", "links");
  row.setAttribute("aria-label", "Your pages on goldcap.gg");
  for (const link of links) {
    const b = el("button", "link-tile");
    b.type = "button";
    b.title = link.title;
    b.append(wowIcon(link.icon, 28), el("span", "", link.label));
    b.addEventListener("click", () => open(link.id));
    row.append(b);
  }
  return row;
}

// What the site has to say about the plan: free days that end, a card that was refused, an order
// left half way. Quiet for an account with nothing to do.
function planBlock(card, open) {
  const box = el("div", `plan ${card.tone}`);
  const words = el("div", "grow");
  words.append(el("p", "plan-title", card.title));
  if (card.text) words.append(el("p", "plan-text", card.text));
  box.append(wowIcon(card.tone === "bad" ? ICON.planBad : ICON.plan, 32), words);
  if (card.action) {
    const b = el("button", card.tone === "quiet" ? "sbtn" : "rbtn h44", card.action);
    b.type = "button";
    b.append(outIcon(13));
    b.addEventListener("click", () => open(card.id));
    box.append(b);
  }
  return box;
}

/**
 * What goldcap.gg knows of one game, for that game's plate: what sold while the player was away,
 * the week in numbers and the pages that go with them. Empty while there is nothing to tell.
 */
export function gameParts(home, game, now, open) {
  const away = awayCard(home, game, now);
  const cells = statCells(home, game);
  const links = home?.games?.[game]?.links ?? [];
  const parts = [];
  if (away) parts.push(awayBlock(away, game, open));
  if (cells.length > 0) parts.push(statsRow(cells, game));
  if (links.length > 0) parts.push(linksRow(links, open));
  return parts;
}

/** The plan's own strip above the plates, or null when there is nothing to do about it. */
export function planStrip(home, now, open) {
  const card = planCard(home, now);
  return card ? planBlock(card, open) : null;
}
