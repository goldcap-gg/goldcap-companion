// The pictures every screen shares: WoW icons, game portraits, state orbs and the small marks at
// the end of a row. Icons are the game's own and are never shipped with the app: each one loads
// from wow.zamimg.com by its name, or from the address goldcap.gg gave for an item's, and stays a
// plain tile when it cannot.

import { coins, coinWords } from "./home.js";

const ZAMIMG = "https://wow.zamimg.com/images/wow/icons/large/";

/** Which icon stands for what, by its name on wow.zamimg.com. */
export const ICON = {
  settings: "inv_misc_gear_01",
  scan: "inv_misc_spyglass_03",
  everyone: "inv_misc_coinbag_special",
  impact: "inv_misc_punchcards_yellow",
  gearBlue: "inv_sword_27",
  gearPurple: "inv_shoulder_02",
  prices: "inv_misc_coin_02",
  written: "inv_scroll_03",
  ledger: "inv_misc_book_11",
  update: "inv_crate_04",
  region: "inv_misc_map02",
  account: "inv_misc_key_03",
  sync: "inv_misc_pocketwatch_01",
  games: "wow_token01",
  horde: "achievement_pvp_h_h",
  alliance: "achievement_pvp_a_a",
  mail: "inv_letter_06",
  unknown: "inv_misc_questionmark",
  plan: "inv_misc_ornatebox",
  planBad: "inv_misc_note_06",
};

/** A tag with a class and, optionally, its text. */
export function el(tag, className = "", text = null) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== null && text !== undefined) node.textContent = text;
  return node;
}

/**
 * One WoW icon in its bronze edge, `size` px square, by its name or by its picture's address.
 * `extra` adds classes (`rare`, `epic`, `round`). Offline, or when the name is unknown, the plain
 * tile is all that shows.
 */
export function wowIcon(icon, size = 26, extra = "") {
  const tile = el("span", `wi ${extra}`.trim());
  tile.style.setProperty("--wi", `${size}px`);
  tile.setAttribute("aria-hidden", "true");
  const img = document.createElement("img");
  img.alt = "";
  img.decoding = "async";
  img.referrerPolicy = "no-referrer";
  img.addEventListener("error", () => img.remove(), { once: true });
  img.src = icon.includes("/") ? icon : `${ZAMIMG}${icon}.jpg`;
  tile.append(img);
  return tile;
}

/** The GoldCap addon's own icon (shipped with the app: it is GoldCap's). */
export function addonIcon(size = 26) {
  const tile = el("span", "wi round");
  tile.style.setProperty("--wi", `${size}px`);
  tile.style.boxShadow = "none";
  tile.style.border = "0";
  tile.setAttribute("aria-hidden", "true");
  const img = document.createElement("img");
  img.alt = "";
  img.src = "art/addon-icon.png";
  tile.append(img);
  return tile;
}

/** A game's portrait in its bronze ring: `forever`, `retail` or `classic`. */
export function portrait(game, size = 44, off = false) {
  const p = el("span", `portrait ${game}${off ? " off" : ""}`);
  p.style.setProperty("--pt", `${size}px`);
  p.setAttribute("aria-hidden", "true");
  return p;
}

/**
 * An amount in the game's coins: "20" and a gold coin, "14" and a silver one. Drawn, not shipped:
 * the coins are CSS. Read aloud as words.
 */
export function coinsEl(copper, game = "forever", className = "") {
  const box = el("span", `coins ${className}`.trim());
  box.setAttribute("aria-label", coinWords(copper, game));
  box.setAttribute("role", "img");
  for (const c of coins(copper, game)) {
    const one = el("span", "coin-part", c.n);
    one.append(el("i", `coin ${c.coin}`));
    box.append(one);
  }
  return box;
}

const SVG_NS = "http://www.w3.org/2000/svg";

function svg(width, viewBox, inner, className = "glyph") {
  const s = document.createElementNS(SVG_NS, "svg");
  s.setAttribute("width", String(width));
  s.setAttribute("height", String(width));
  s.setAttribute("viewBox", viewBox);
  s.setAttribute("aria-hidden", "true");
  s.setAttribute("focusable", "false");
  if (className) s.setAttribute("class", className);
  s.innerHTML = inner;
  return s;
}

/** The mark at the end of a row: `ok` (a green tick), `broken` (a red alert), `idle` (a dashed ring). */
export function glyph(state, size = 16, color = null) {
  if (state === "ok") {
    return svg(size, "0 0 16 16", `<path d="M3 8.5l3.2 3.2L13 4.8" fill="none" stroke="${color ?? "#7fe0a0"}" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>`);
  }
  if (state === "broken") {
    const c = color ?? "#ff6b5e";
    return svg(size, "0 0 16 16", `<circle cx="8" cy="8" r="6.6" fill="none" stroke="${c}" stroke-width="1.8"/><path d="M8 4.6v4.2" stroke="${c}" stroke-width="2" stroke-linecap="round"/><circle cx="8" cy="11.3" r="1.1" fill="${c}"/>`);
  }
  if (state === "info") {
    const c = color ?? "#a09cbe";
    return svg(size, "0 0 24 24", `<circle cx="12" cy="12" r="9.5" fill="none" stroke="${c}" stroke-width="2.2"/><path d="M12 11v6M12 7.5h.01" stroke="${c}" stroke-width="2.2" stroke-linecap="round"/>`);
  }
  return svg(size, "0 0 16 16", `<circle cx="8" cy="8" r="6" fill="none" stroke="${color ?? "#918db4"}" stroke-width="1.6" stroke-dasharray="2.6 2.2"/>`);
}

/** An arrow out of the window, for buttons that open a page in the browser. */
export function outIcon(size = 14) {
  return svg(size, "0 0 24 24", `<path d="M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>`);
}

/** A chevron pointing back. */
export function backIcon(size = 18) {
  return svg(size, "0 0 24 24", `<path d="m15 18-6-6 6-6" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>`);
}

/** A state orb (`ok`, `broken`, `idle`, `todo`), `size` px, holding a tick, an alert mark or `label`. */
export function orb(state, size = 56, label = null) {
  const o = el("span", `orb ${state}`);
  o.style.setProperty("--orb", `${size}px`);
  const inner = Math.round(size * 0.46);
  if (label !== null) {
    const n = el("span", "disp", String(label));
    n.style.cssText = `font-size:${Math.round(size * 0.44)}px;line-height:1;color:${state === "todo" ? "#c9c5e0" : "#fff6d6"};text-shadow:0 1px 0 #000`;
    o.append(n);
  } else if (state === "ok") {
    o.append(svg(inner, "0 0 24 24", `<path d="M5 12.5l4.5 4.5L19 7.5" fill="none" stroke="#eafff1" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>`, ""));
  } else if (state === "broken") {
    o.append(svg(inner, "0 0 24 24", `<path d="M12 5.5v8.5" fill="none" stroke="#ffe7e3" stroke-width="3.2" stroke-linecap="round"/><circle cx="12" cy="18.6" r="1.9" fill="#ffe7e3"/>`, ""));
  } else {
    o.append(svg(inner, "0 0 24 24", `<circle cx="12" cy="12" r="7" fill="none" stroke="#fff3d6" stroke-width="2.6" stroke-dasharray="3.4 2.8"/>`, ""));
  }
  return o;
}
