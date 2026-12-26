// The words of the player's own auction house on the Status screen: what happened to their lots
// while they were away, what the week made, and what there is to know about the plan. Everything
// comes from goldcap.gg's answer for the paired account (`s.home`, home.rs); nothing here is
// worked out from the game's files, and a number the site did not send is left out, never shown
// as a zero. The site also writes the plan's card and the links, so those change without a new
// Companion; this file puts in only what needs the clock.

import { groupDigits } from "./format.js";

/**
 * Copper as the coins that name it: `[{ coin: "gold", n: "20" }, { coin: "silver", n: "14" }]`.
 * WoW: Forever prints its two largest coins, Retail whole gold once there is any, the way the
 * site does. Zero is "0" of the smallest coin that game prints.
 */
export function coins(copper, game = "forever") {
  const total = Math.max(0, Math.round(Number(copper) || 0));
  const all = [
    ["gold", Math.floor(total / 10_000)],
    ["silver", Math.floor(total / 100) % 100],
    ["copper", total % 100],
  ];
  const first = all.findIndex(([, n]) => n > 0);
  if (first === -1) return [{ coin: "copper", n: "0" }];
  const count = game === "retail" && first === 0 ? 1 : 2;
  return all
    .slice(first, first + count)
    .filter(([, n], i) => i === 0 || n > 0)
    .map(([coin, n]) => ({ coin, n: groupDigits(n) }));
}

/** The same amount in words, for a title or a screen reader: "20 gold 14 silver". */
export function coinWords(copper, game = "forever") {
  return coins(copper, game).map((c) => `${c.n} ${c.coin}`).join(" ");
}

/** How long the player was away: "45 min", "8 h", "3 days". */
export function awayFor(since, now) {
  const elapsed = Math.max(0, now - since);
  if (elapsed < 5400) return `${Math.max(1, Math.round(elapsed / 60))} min`;
  if (elapsed < 36 * 3600) return `${Math.round(elapsed / 3600)} h`;
  return `${Math.round(elapsed / 86400)} days`;
}

function plural(n, one, many) {
  return n === 1 ? `1 ${one}` : `${groupDigits(n)} ${many}`;
}

/**
 * What happened to the lots of one game since the player was last in it, or null when nothing did:
 * `{ title, since, facts, copper, characters, items, more, locked, pro }`. A free account is sent
 * how many and no `detail`, so `locked` unknown items stand where Pro names them, and `pro` is the
 * site's line about it.
 */
export function awayCard(home, game, now) {
  const a = home?.games?.[game]?.away;
  if (!a || (a.sold ?? 0) + (a.returned ?? 0) === 0) return null;
  const facts = [];
  if (a.sold > 0) facts.push({ kind: "sold", text: `${groupDigits(a.sold)} sold` });
  if (a.returned > 0) facts.push({ kind: "back", text: `${groupDigits(a.returned)} came back` });
  if (a.undercut > 0) facts.push({ kind: "under", text: `${groupDigits(a.undercut)} undercut` });
  const d = a.detail;
  const items = d?.items ?? [];
  return {
    title: "While you were away",
    since: awayFor(a.since, now),
    facts,
    copper: a.sold > 0 && d ? d.copper : null,
    characters: d?.characters.length > 1 ? d.characters : [],
    items: items.slice(0, SLOTS),
    more: Math.max(0, (d?.itemKinds ?? 0) - Math.min(items.length, SLOTS)),
    locked: a.pro ? Math.min(SLOTS, a.sold) : 0,
    pro: a.pro ?? null,
  };
}

/** The item slots that fit in one row of the plate. */
export const SLOTS = 7;

/**
 * One game's numbers, left to right: `{ key, label, copper, note, locked }`. An account
 * without Pro sees where the profit would stand, marked, because the site keeps it to Pro there
 * too. Nothing at all before the first sale: a row of zeroes tells nobody anything.
 */
export function statCells(home, game) {
  const s = home?.games?.[game];
  if (!s || (!s.week?.sales && !s.up?.lots)) return [];
  const cells = [];
  if (s.week) cells.push({ key: "week", label: "Last 7 days", copper: s.week.copper, note: plural(s.week.sales, "sale", "sales") });
  if (s.profitWeek !== null && s.profitWeek !== undefined) {
    cells.push({
      key: "profit",
      label: "Profit, 7 days",
      copper: Math.abs(s.profitWeek),
      ...(s.profitWeek < 0 ? { negative: true } : {}),
      note: "after costs and the cut",
    });
  } else if (home.plan?.tier === "free" && s.week?.sales > 0) {
    cells.push({ key: "profit", label: "Profit, 7 days", locked: true, note: "after costs and the cut" });
  }
  if (s.up) cells.push({ key: "up", label: "On the auction house", copper: s.up.copper, note: plural(s.up.lots, "lot", "lots") });
  return cells;
}

/** A day as a player reads it: "Jan 14". */
export function dayText(at) {
  return new Date(at * 1000).toLocaleDateString("en-US", { month: "short", day: "numeric" });
}

/** The time left until `at` in words: "3 h", "2 days"; an empty string once it has passed. */
export function timeLeft(at, now) {
  const left = at - now;
  if (left <= 0) return "";
  if (left < 3600) return "less than an hour";
  if (left < 48 * 3600) return `${Math.floor(left / 3600)} h`;
  return `${Math.floor(left / 86400)} days`;
}

/**
 * The one thing the site has to say about the plan, or null: `{ id, tone, title, text, action }`.
 * `tone` is `bad` (a payment did not go through), `offer` or `quiet`. In the site's words `{left}`
 * is the time until the card's `at` and `{day}` that day; a card that counts down to a moment
 * already past is not shown.
 */
export function planCard(home, now) {
  const card = home?.plan?.card;
  if (!card) return null;
  const words = `${card.title} ${card.text ?? ""}`;
  if (words.includes("{left}") && !timeLeft(card.at, now)) return null;
  const say = (text) => (text ?? "").replaceAll("{left}", timeLeft(card.at, now)).replaceAll("{day}", dayText(card.at));
  return { id: card.id, tone: card.tone, title: say(card.title), text: say(card.text), action: card.action };
}
