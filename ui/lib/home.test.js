import { test } from "node:test";
import assert from "node:assert/strict";
import { coins, coinWords, awayFor, awayCard, statCells, planCard, SLOTS } from "./home.js";

const NOW = 1_785_600_000;
const HOUR = 3600;
const DAY = 86400;

const names = (copper, game) => coins(copper, game).map((c) => `${c.n}${c.coin[0]}`).join(" ");

test("Forever prints its two largest coins, Retail whole gold", () => {
  assert.equal(names(201_400), "20g 14s");
  assert.equal(names(201_400, "retail"), "20g");
  assert.equal(names(14_35), "14s 35c");
  assert.equal(names(14_35, "retail"), "14s 35c", "under a gold piece Retail still says what it is");
  assert.equal(names(140_000), "14g", "a coin there is none of is left out");
  assert.equal(names(4_182_300_000, "retail"), "418\u2009230g");
});

test("nothing is a zero of the smallest coin, and never NaN", () => {
  assert.equal(names(0), "0c");
  assert.equal(names(undefined), "0c");
  assert.equal(names(-5), "0c");
});

test("an amount reads aloud as words", () => {
  assert.equal(coinWords(201_400), "20 gold 14 silver");
});

test("how long the player was away", () => {
  assert.equal(awayFor(NOW - 40 * 60, NOW), "40 min");
  assert.equal(awayFor(NOW - 8.2 * HOUR, NOW), "8 h");
  assert.equal(awayFor(NOW - 3 * DAY, NOW), "3 days");
  assert.equal(awayFor(NOW + 60, NOW), "1 min", "a clock running ahead is not a negative time");
});

const away = (over = {}, detail = {}) => ({
  since: NOW - 8 * HOUR, sold: 12, returned: 2, undercut: 0, pro: null,
  detail: {
    copper: 201_400,
    characters: [{ name: "Bankalt", sold: 8, copper: 140_000 }, { name: "Stormhoof", sold: 4, copper: 61_400 }],
    items: [{ itemId: 1, name: "Silk Cloth", icon: "inv_fabric_silk_01", quality: 1, quantity: 60, copper: 54_000 }],
    itemKinds: 1,
    ...detail,
  },
  ...over,
});
const home = (a, plan = { tier: "pro" }) => ({ plan, games: { forever: { away: a } } });

test("coming back: how many sold and came back, the gold, the characters", () => {
  const card = awayCard(home(away()), "forever", NOW);
  assert.equal(card.since, "8 h");
  assert.deepEqual(card.facts.map((f) => f.text), ["12 sold", "2 came back"]);
  assert.equal(card.copper, 201_400);
  assert.equal(card.characters.length, 2);
  assert.equal(card.locked, 0);
  assert.equal(awayCard(home(away({ undercut: 3 })), "forever", NOW).facts[2].text, "3 undercut");
});

test("one character is not listed by name: there is nobody to tell apart", () => {
  const one = away({}, { characters: [{ name: "Bankalt", sold: 12, copper: 201_400 }] });
  assert.deepEqual(awayCard(home(one), "forever", NOW).characters, []);
});

test("nothing happened, or the site said nothing: no card", () => {
  assert.equal(awayCard(home(away({ sold: 0, returned: 0 })), "forever", NOW), null);
  assert.equal(awayCard(home(null), "forever", NOW), null);
  assert.equal(awayCard(home(away()), "retail", NOW), null, "the other game's lots are not this plate's");
  assert.equal(awayCard(null, "forever", NOW), null);
});

test("lots that only came back make a card without a gold sum", () => {
  const card = awayCard(home(away({ sold: 0, returned: 3 }, { copper: 0, characters: [], items: [], itemKinds: 0 })), "forever", NOW);
  assert.deepEqual(card.facts.map((f) => f.text), ["3 came back"]);
  assert.equal(card.copper, null);
});

test("a free account is told how many, and unknown items stand where Pro names them", () => {
  const pro = { id: "away-pro", text: "Pro names them.", action: "See Pro" };
  const card = awayCard(home(away({ detail: null, pro }), { tier: "free" }), "forever", NOW);
  assert.equal(card.copper, null);
  assert.deepEqual(card.items, []);
  assert.equal(card.locked, SLOTS);
  assert.equal(card.pro.action, "See Pro");
  const few = awayCard(home(away({ sold: 2, returned: 0, detail: null, pro }), { tier: "free" }), "forever", NOW);
  assert.equal(few.locked, 2, "never more slots than lots sold");
  const china = awayCard(home(away({ detail: null }), null), "forever", NOW);
  assert.equal(china.locked, 0, "where nothing is sold there is nothing to unlock");
});

test("the row of slots says how many kinds of item it left out", () => {
  const many = Array.from({ length: 9 }, (_, i) => ({ itemId: i, name: `Item ${i}`, icon: "x", quality: 1, quantity: 1, copper: 1 }));
  const card = awayCard(home(away({}, { items: many, itemKinds: 14 })), "forever", NOW);
  assert.equal(card.items.length, SLOTS);
  assert.equal(card.more, 14 - SLOTS);
  assert.equal(awayCard(home(away({}, { itemKinds: 3 })), "forever", NOW).more, 2, "one shown of three");
});

const stats = (over = {}, tier = "pro") => ({
  plan: { tier },
  games: { forever: { week: { sales: 143, copper: 1_486_000 }, profitWeek: 611_000, up: { lots: 26, copper: 643_000 }, ...over } },
});

test("the week in numbers", () => {
  const cells = statCells(stats(), "forever");
  assert.deepEqual(cells.map((c) => c.key), ["week", "profit", "up"]);
  assert.equal(cells[0].note, "143 sales");
  assert.equal(cells[1].copper, 611_000);
  assert.equal(cells[2].note, "26 lots");
});

test("without Pro the profit is marked, and no number stands for it", () => {
  const cells = statCells(stats({ profitWeek: null, up: { lots: 1, copper: 900 } }, "free"), "forever");
  assert.equal(cells[1].locked, true);
  assert.equal(cells[1].copper, undefined);
  assert.deepEqual([cells[2].note, cells[2].copper], ["1 lot", 900]);
});

test("a loss keeps its sign", () => {
  const cell = statCells(stats({ profitWeek: -31_000 }), "forever")[1];
  assert.equal(cell.copper, 31_000);
  assert.equal(cell.negative, true);
});

test("no sale and no lot yet: no row of zeroes", () => {
  assert.deepEqual(statCells(stats({ week: { sales: 0, copper: 0 }, profitWeek: 0, up: { lots: 0 } }), "forever"), []);
  assert.deepEqual(statCells(stats(), "retail"), []);
  assert.deepEqual(statCells(null, "forever"), []);
});

const card = (over) => planCard({ plan: { tier: "pro", card: { id: "plan", tone: "offer", title: "", text: "", action: "Keep Pro", ...over } } }, NOW);

test("a plan the site has nothing to say about says nothing", () => {
  assert.equal(planCard({ plan: { tier: "pro", card: null } }, NOW), null);
  assert.equal(planCard({ plan: null }, NOW), null, "China is told nothing about a plan");
  assert.equal(planCard(null, NOW), null);
});

test("the site's words get the day and the time left, and nothing else", () => {
  const ending = card({ tone: "quiet", title: "Pro stays on until {day}", text: "Nothing more is charged.", at: NOW + 3 * DAY });
  assert.equal(ending.tone, "quiet");
  assert.match(ending.title, /^Pro stays on until \w{3} \d{1,2}$/);
  assert.equal(card({ title: "Your free Pro ends in {left}", at: NOW + 20 * HOUR }).title, "Your free Pro ends in 20 h");
  assert.equal(card({ title: "Your free Pro ends in {left}", at: NOW + 60 * HOUR }).title, "Your free Pro ends in 2 days");
  assert.equal(card({ tone: "bad", title: "Your last payment did not go through", at: null }).title, "Your last payment did not go through");
});

test("a countdown that has run out is not shown", () => {
  assert.equal(card({ title: "Your free Pro ends in {left}", at: NOW - 60 }), null);
  assert.ok(card({ title: "Your free Pro ended {day}", at: NOW - 60 }), "a day that has passed can still be named");
});
