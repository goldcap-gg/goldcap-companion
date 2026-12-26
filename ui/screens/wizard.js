import { formatPairCode, addonInstalledSince, connectLead } from "../lib/format.js";
import { ICON, el as tag, wowIcon, portrait, glyph, orb, outIcon, backIcon } from "../lib/art.js";

// The install path and, when the game folders resolve to exactly one, the realm all come out of
// the game's own files (see detect() below). Step 0 (Games) is where a player says which games
// GoldCap should keep in sync; step 1 (Setup) only shows what the games turned on need (a realm
// picker for Retail, nothing at all for Forever); step 2 (Connect) is the pairing screen.
const STEPS = ["Games", "Setup", "Connect"];

function button(className, text) {
  const b = tag("button", className, text);
  b.type = "button";
  return b;
}

function backButton() {
  const b = button("sbtn");
  b.append(backIcon(18), tag("span", "", "Back"));
  return b;
}

export function render(el, ctx) {
  el.classList.add("screen-wizard");

  // Fallback shape only, matching Config::default() on the Rust side. The very first thing
  // detect() does is overwrite every one of these fields from the saved config (see below), so
  // this is only what a config load that fails outright (an IPC error, not "empty") leaves
  // behind. A fresh wizard writes whatever was already on disk.
  const draft = {
    // Empty until the game's files name it or the player picks it: never EU as a guess.
    region: "",
    realmSlug: "",
    wowRetailPath: "",
    foreverRootPath: "",
    retailEnabled: false,
    foreverEnabled: false,
    intervalMinutes: 30,
    launchAtStartup: false,
    companionToken: "",
  };
  // Whether a Classic Era install was seen under either game's folder: shown disabled, not
  // omitted, so a player who has it knows GoldCap saw it and left it alone on purpose.
  let classicEraFound = false;
  let realmNames = [];
  // The player picked the Region by hand: detection, which reruns on every visit to Setup,
  // must not undo that.
  let regionByHand = false;
  // The saved region, kept only so a config with Retail off still saves a valid one. Never shown.
  let savedRegion = "eu";
  let step = 0;

  // The header over the art: the three steps as orbs, joined by bronze lines once passed.
  const header = tag("header", "wiz-head");
  const progress = tag("ol", "steps");
  progress.setAttribute("aria-label", "Setup steps");
  header.append(progress);

  // The parchment: the step's heading, its lead line and its body.
  const sheet = tag("div", "wiz-sheet parch scroll");
  const head = tag("div");
  const bodyEl = tag("div", "wiz-body");
  sheet.append(head, bodyEl);

  const nav = tag("footer", "wiz-foot");

  el.append(header, sheet, nav);

  function paintProgress() {
    const items = [];
    STEPS.forEach((name, i) => {
      if (i > 0) items.push(tag("li", `step-line${i <= step ? " done" : ""}`));
      const item = tag("li", `step${i === step ? " current" : ""}`);
      if (i === step) item.setAttribute("aria-current", "step");
      const state = i < step ? "ok" : i === step ? "idle" : "todo";
      item.append(orb(state, 32, i < step ? null : i + 1), tag("span", "step-name", name));
      items.push(item);
    });
    progress.replaceChildren(...items);
  }

  // Set by setHead on every step, then focused by go() once the step has rendered: the keyboard
  // cursor and a screen reader both land on the new step's heading instead of falling through to
  // <body> when nav.replaceChildren() below removes the button the player just pressed.
  let headingEl = null;

  function setHead(title, sub) {
    head.replaceChildren();
    const h = tag("h1", "", title);
    h.tabIndex = -1;
    head.append(h);
    if (sub) head.append(tag("p", "wiz-lead", sub));
    headingEl = h;
  }

  // Bumped on every navigation, including detect()'s own: guards against a detect() still in
  // flight (auto-detect, detectInstalls) landing after the player has moved on some other way.
  let requestGen = 0;

  function go(next) {
    requestGen++;
    step = next;
    render_step();
    paintProgress();
    sheet.scrollTop = 0;
    // render_step() runs each stepX() function synchronously up to its first await, and setHead()
    // is always the first thing each one does, so the new heading already exists here.
    headingEl?.focus();
  }

  // ---- detecting: runs once on entry, before any step exists ----
  //
  // Everything the Games step needs to offer a choice (Retail's path and Forever's own root,
  // found independently since the two games can live on different drives) is read straight out
  // of the filesystem. Silent throughout: a failed probe only means the step asks by hand (an
  // empty path, "Not found").
  async function detect() {
    const gen = ++requestGen;

    let config = null;
    try {
      config = await ctx.api.getConfig();
    } catch {
      // Fall through with the fallback draft above, same as an empty saved config.
    }
    if (gen !== requestGen) return;

    // Seed everything the wizard never asks about (interval, launch at startup, any pairing token
    // on disk) from what is saved, before anything below touches the games, region or realm.
    // Without this, a config from an earlier visit (say, Retail chosen but no realm resolved
    // before the player pressed Later) would have all of these reset the moment it saves.
    if (config) {
      draft.intervalMinutes = config.intervalMinutes;
      draft.launchAtStartup = config.launchAtStartup;
      draft.companionToken = config.companionToken;
      savedRegion = config.region;
      // Not the saved region: a config never asked about it says EU all the same. loadRealms
      // takes the one the game's own files name, or leaves the choice to the player.
      draft.realmSlug = config.realmSlug;
      draft.wowRetailPath = config.wowRetailPath;
      draft.foreverRootPath = config.foreverRootPath;
      draft.retailEnabled = config.retailEnabled;
      draft.foreverEnabled = config.foreverEnabled;
    }

    // Retail and Forever are searched independently: a saved path for one wins over whatever
    // auto-detect finds, but an unset one is filled in from the scan.
    let detected = { retailPath: "", foreverRootPath: "", classicEraFound: false };
    try {
      detected = await ctx.api.detectInstalls();
    } catch {
      /* the step still works by hand */
    }
    if (gen !== requestGen) return;
    if (!draft.wowRetailPath) draft.wowRetailPath = detected.retailPath || "";
    if (!draft.foreverRootPath) draft.foreverRootPath = detected.foreverRootPath || "";
    classicEraFound = Boolean(detected.classicEraFound);

    // A config that never decided either game (a brand-new install, or an old config migrated
    // with neither turned on) gets the checkboxes defaulted to whatever was actually found. A
    // config that already decided (a returning "Later" visit) keeps its own choice even if a
    // game folder has since disappeared, so a player is never silently un-enrolled by an install
    // being temporarily unavailable.
    if (!draft.retailEnabled && !draft.foreverEnabled) {
      draft.retailEnabled = Boolean(draft.wowRetailPath);
      draft.foreverEnabled = Boolean(draft.foreverRootPath);
    }

    go(0);
  }

  // A game's card on the parchment: its checkbox, portrait and words, and under them its OWN path
  // and its OWN folder button. Retail and Forever are found, set and picked apart, since they may
  // not even share a drive.
  function gameFolderRow(opts) {
    const { game, title, subtitle, path, checked, onToggle, onChange } = opts;

    const row = tag("div", "leaf");

    const top = tag("label", "check-row");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.className = "cb";
    box.checked = checked;
    box.addEventListener("change", () => {
      // A game with no folder yet is ticked by picking its folder: the picker turns it on.
      // Unticking always just unticks, so a game left on without a folder can be turned off.
      if (box.checked && !path) {
        box.checked = false;
        change.click();
        return;
      }
      onToggle(box.checked);
    });
    const words = tag("span", "grow");
    words.style.cssText = "display:flex;flex-direction:column";
    words.append(tag("span", "leaf-title", title), tag("span", "leaf-sub", subtitle));
    top.append(box, portrait(game, 40, !checked), words);

    const pathRow = tag("div", "leaf-path");
    if (path) {
      pathRow.append(tag("span", "mono path-text", path));
    } else {
      const missing = tag("span", "not-found");
      missing.append(glyph("broken", 16, "#6b1d0f"), tag("span", "", "Not found"));
      pathRow.append(missing);
    }
    const change = button("sbtn", path ? "Change folder" : "Choose folder");
    change.addEventListener("click", async () => {
      try {
        await onChange();
      } catch (e) {
        opts.onError(String(e));
      }
    });
    pathRow.append(change);

    row.append(top, pathRow);
    return row;
  }

  // Classic Era: shown, not omitted, and disabled, so a player who has it knows GoldCap saw it and
  // left it alone on purpose.
  function unsupportedGameRow(title, subtitle) {
    const row = tag("div", "leaf dashed");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.className = "cb";
    box.disabled = true;
    box.setAttribute("aria-label", title);
    const words = tag("span", "grow");
    words.style.cssText = "display:flex;flex-direction:column;opacity:0.8";
    words.append(tag("span", "leaf-title", title), tag("span", "leaf-sub", subtitle));
    row.append(box, portrait("classic", 40, true), words);
    return row;
  }

  // A line on the parchment with the round "i" in front.
  function infoNote(text) {
    const p = tag("p", "wiz-note");
    p.append(glyph("info", 16, "#24170a"), tag("span", "", text));
    return p;
  }

  // ---- step 0: which games ----

  function stepGames() {
    setHead("Which WoW do you play?", "Each game gets its own folder. Pick the ones GoldCap should keep in sync.");
    bodyEl.replaceChildren();

    const list = tag("div", "wiz-body");
    list.style.marginTop = "0";

    const hint = infoNote("Only WoW: Forever? Leave Retail off, there is nothing else to set up.");
    // Why a folder pick did not work (no game under it), on the page rather than in a toast.
    const problem = tag("div");

    const next = button("rbtn", "Next");
    function showProblem(text) {
      problem.replaceChildren(infoNote(text));
    }

    function paintNext() {
      next.disabled =
        (!draft.retailEnabled && !draft.foreverEnabled) ||
        (draft.retailEnabled && !draft.wowRetailPath) ||
        (draft.foreverEnabled && !draft.foreverRootPath);
    }

    function paintGames() {
      list.replaceChildren();

      list.append(
        gameFolderRow({
          game: "forever",
          onError: showProblem,
          title: "WoW: Forever",
          subtitle: "Everyone's prices after your first scan; paired, it shares yours too",
          path: draft.foreverRootPath,
          checked: draft.foreverEnabled,
          onToggle: (checked) => {
            draft.foreverEnabled = checked;
            paintNext();
          },
          onChange: async () => {
            const picked = await ctx.api.pickForeverRoot();
            if (!picked) return;
            problem.replaceChildren();
            draft.foreverRootPath = picked;
            draft.foreverEnabled = true;
            paintGames();
          },
        }),
      );

      list.append(
        gameFolderRow({
          game: "retail",
          onError: showProblem,
          title: "Retail",
          subtitle: "Realm prices, ledger",
          path: draft.wowRetailPath,
          checked: draft.retailEnabled,
          onToggle: (checked) => {
            draft.retailEnabled = checked;
            paintNext();
          },
          onChange: async () => {
            const picked = await ctx.api.pickWowPath();
            if (!picked) return;
            problem.replaceChildren();
            draft.wowRetailPath = picked;
            draft.retailEnabled = true;
            paintGames();
          },
        }),
      );

      if (classicEraFound) {
        list.append(unsupportedGameRow("Classic Era", "Found, not supported by GoldCap"));
      }
      // The choice it describes only exists when both games were found.
      hint.hidden = !(draft.wowRetailPath && draft.foreverRootPath);

      paintNext();
    }

    next.addEventListener("click", () => go(1));

    bodyEl.append(list, problem, hint);
    nav.replaceChildren(next);

    paintGames();
  }

  // ---- step 1: your games, set up ----

  function stepSetup() {
    setHead("Your games, set up", "");
    bodyEl.replaceChildren();

    const back = backButton();
    back.addEventListener("click", () => go(0));

    const next = button("rbtn", "Connect to goldcap.gg");

    function paintNext() {
      next.disabled = draft.retailEnabled && (!draft.region || draft.realmSlug.trim() === "");
    }
    next.disabled = true;

    if (draft.retailEnabled) {
      const card = tag("div", "leaf");
      card.style.gap = "8px";

      const head = tag("div", "row");
      const per = tag("span", "leaf-sub", "prices come per realm");
      per.style.fontStyle = "italic";
      head.append(portrait("retail", 40), tag("span", "leaf-title grow", "Retail"), per);

      const regionLabel = document.createElement("label");
      regionLabel.className = "label";
      regionLabel.textContent = "Region";
      regionLabel.htmlFor = "wizard-region";
      const region = document.createElement("select");
      region.className = "field";
      region.id = "wizard-region";
      region.add(new Option("Pick your region", ""));
      region.add(new Option("EU", "eu"));
      region.add(new Option("US", "us"));
      region.add(new Option("KR", "kr"));
      region.add(new Option("TW", "tw"));
      region.value = draft.region;

      const regionHint = tag("p", "leaf-note", "Your game files do not say which region you play on. Pick it here.");
      regionHint.hidden = true;

      const realmLabel = document.createElement("label");
      realmLabel.className = "label";
      realmLabel.textContent = "Realm";
      realmLabel.htmlFor = "wizard-realm";
      const realm = document.createElement("select");
      realm.className = "field";
      realm.id = "wizard-realm";

      // The realm's slug once goldcap.gg has matched the name, with the way to type one instead.
      const resolved = tag("div", "resolved");
      const resolvedMark = glyph("ok", 16, "#1f6b3c");
      const resolvedSlug = tag("span", "mono");
      resolved.append(resolvedMark, resolvedSlug);

      const manual = document.createElement("input");
      manual.id = "wizard-realm-slug";
      manual.className = "field mono";
      manual.placeholder = "realm slug, e.g. dentarg";
      manual.setAttribute("aria-label", "Realm slug");
      manual.hidden = true;

      const manualToggle = button("lbtn", "Type the slug instead");
      resolved.append(manualToggle);

      function paintResolved() {
        const ok = draft.realmSlug.trim() !== "";
        resolvedSlug.textContent = ok ? draft.realmSlug : "";
        resolvedMark.style.visibility = ok ? "visible" : "hidden";
        paintNext();
      }

      // Bumped by anything that supersedes a lookup in flight, so a slow resolve can never land
      // after the player has picked something else and overwrite it.
      let realmRequest = 0;

      async function resolveSelected() {
        const name = realm.value;
        if (!name || !region.value) {
          paintResolved();
          return;
        }
        const request = ++realmRequest;
        try {
          const r = await ctx.api.resolveRealm(region.value, name);
          if (request !== realmRequest) return;
          draft.realmSlug = r.slug;
        } catch (e) {
          if (request !== realmRequest) return;
          draft.realmSlug = "";
          ctx.toast(String(e), true);
        }
        paintResolved();
      }

      async function loadRealms() {
        const request = ++realmRequest;
        realm.replaceChildren(new Option("Pick a realm", ""));
        const [game, detected] = await Promise.all([
          ctx.api.detectGame(draft.wowRetailPath).catch(() => null),
          regionByHand ? null : ctx.api.detectRegion(draft.wowRetailPath).catch(() => null),
        ]);
        if (request !== realmRequest) return;
        if (!regionByHand) {
          draft.region = detected ?? "";
          region.value = draft.region;
        }
        regionHint.hidden = Boolean(draft.region);
        realmNames = game?.realmNames ?? [];
        for (const name of realmNames) realm.add(new Option(name, name));
        if (realmNames.length > 0 && !draft.realmSlug) {
          realm.value = realmNames[0];
          await resolveSelected();
        } else {
          paintResolved();
        }
        if (realmNames.length === 0) {
          manual.hidden = false;
          manualToggle.hidden = true;
        }
      }

      region.addEventListener("change", () => {
        regionByHand = true;
        draft.region = region.value;
        regionHint.hidden = Boolean(draft.region);
        resolveSelected();
      });
      realm.addEventListener("change", resolveSelected);
      manual.addEventListener("input", () => {
        realmRequest++;
        draft.realmSlug = manual.value.trim();
        paintResolved();
      });
      manualToggle.addEventListener("click", () => {
        manual.hidden = false;
        manualToggle.hidden = true;
        manual.focus();
      });

      const regionBlock = tag("div", "field-block");
      regionBlock.append(regionLabel, region, regionHint);
      const realmBlock = tag("div", "field-block");
      realmBlock.append(realmLabel, realm, resolved, manual);
      card.append(head, regionBlock, realmBlock);
      bodyEl.append(card);
      loadRealms();
    }

    if (draft.foreverEnabled) {
      const card = tag("div", "leaf");
      const head = tag("div", "row");
      const ready = tag("span", "leaf-sub disp");
      ready.style.cssText = "display:flex;align-items:center;gap:4px;font-weight:600";
      ready.append(glyph("ok", 16, "#1f6b3c"), tag("span", "", "ready"));
      head.append(portrait("forever", 40), tag("span", "leaf-title grow", "WoW: Forever"), ready);
      const body = tag("p", "leaf-sub", "Nothing to pick. Each scan says which server and faction it is from, and its prices go to that market.");
      card.append(head, body);
      bodyEl.append(card);
    }

    next.addEventListener("click", async () => {
      next.disabled = true;
      try {
        await ctx.api.saveConfig({ ...draft, region: draft.region || savedRegion });
      } catch (e) {
        ctx.toast(String(e), true);
        paintNext();
        return;
      }
      go(2);
    });

    nav.replaceChildren(back, next);
    paintNext();
  }

  // ---- step 2: connect ----

  function stepConnect() {
    setHead("Connect to goldcap.gg?", connectLead(draft));
    bodyEl.replaceChildren();

    // Whichever way this step was reached, draft is already saved (Setup's Next saves before
    // go(2)); the sync itself waits for finish() below, once the player leaves (Pair or Later).

    const back = backButton();
    back.addEventListener("click", () => go(1));

    // What pairing adds, one tile each.
    const tiles = tag("div", "tiles");
    tiles.style.marginTop = "0";
    const tile = (icon, text) => {
      const t = tag("div", "tile");
      t.append(wowIcon(icon, 36), tag("span", "", text));
      return t;
    };
    if (draft.foreverEnabled) tiles.append(tile(ICON.scan, "Your WoW: Forever scans, shared"));
    tiles.append(tile(ICON.ledger, "Every sale in your Ledger on the site"));

    const open = button("sbtn");
    open.style.alignSelf = "flex-start";
    open.append(tag("span", "", "Open goldcap.gg/account"), outIcon(14));
    open.addEventListener("click", () => ctx.api.openAccountPage().catch((e) => ctx.toast(String(e), true)));

    const label = document.createElement("label");
    label.className = "label";
    label.textContent = "Pairing code";
    label.htmlFor = "wizard-pair-code";

    const code = document.createElement("input");
    code.id = "wizard-pair-code";
    code.className = "field mono code-field";
    code.placeholder = "ABCD-1234";
    code.autocomplete = "off";
    code.spellcheck = false;
    code.addEventListener("input", () => {
      const raw = code.value;
      const caret = code.selectionStart ?? raw.length;
      // Reassigning `.value` below would fling the caret to the end on every keystroke, which
      // makes correcting a typo mid-code impossible. Re-derive the caret from how many letters
      // and digits sit before it, plus the hyphen formatPairCode may insert at position 4.
      const kept = raw.slice(0, caret).replace(/[^A-Za-z0-9]/g, "").length;
      code.value = formatPairCode(raw);
      const pos = Math.min(kept > 4 ? kept + 1 : kept, code.value.length);
      code.setSelectionRange(pos, pos);
      pair.disabled = code.value.length < 9;
    });

    const hint = tag("p", "leaf-sub", "Sign in on goldcap.gg with Discord or Battle.net, press Show pairing code and type it here. The code is valid for 15 minutes.");

    const pair = button("rbtn", "Pair");
    pair.disabled = true;

    const later = button("sbtn", "Later");

    async function finish() {
      try {
        await ctx.api.syncNow();
      } catch {
        // The Status screen reports a failed sync properly; nothing to add here, and it must not
        // block leaving the wizard.
      }
      // The addon goes in now, where this install has none, instead of at the next scheduled look.
      try {
        const since = Math.floor(Date.now() / 1000);
        const lines = await ctx.api.addonCheckNow();
        if (addonInstalledSince(lines, since)) ctx.toast("GoldCap addon: installed");
      } catch {
        // Settings and the Status window carry the addon's state; nothing to add here.
      }
      ctx.show("status");
    }

    pair.addEventListener("click", async () => {
      pair.disabled = true;
      try {
        await ctx.api.pairWithCode(code.value);
        ctx.toast("Paired with goldcap.gg");
        await finish();
      } catch (e) {
        ctx.toast(String(e), true);
        pair.disabled = false;
      }
    });
    later.addEventListener("click", finish);

    const codeBlock = tag("div", "field-block");
    codeBlock.append(label, code, hint);
    bodyEl.append(tiles, open, codeBlock);
    // "Later" in either game: unpaired, prices still come (WoW: Forever's after the first auction
    // house scan); pairing adds the player's own scans and sales.
    nav.replaceChildren(back, later, pair);
  }

  function render_step() {
    if (step === 0) stepGames();
    else if (step === 1) stepSetup();
    else stepConnect();
  }

  detect();
  return {};
}
