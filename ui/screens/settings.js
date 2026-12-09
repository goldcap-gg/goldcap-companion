import { formatPairCode, foreverRootPatch, accountState, hasPro, PAIR_HOW } from "../lib/format.js";
import { ICON, el as tag, wowIcon, addonIcon, portrait, glyph, outIcon, backIcon } from "../lib/art.js";

const PRESET_INTERVALS = [15, 30, 60];

// No Save button. Everything persists on change or blur.
//
// Only one thing here is structural: the Account group, which swaps between different sets of
// controls depending on whether a token is present and whether goldcap.gg still takes it.
// Everything else (paths, region, realm, interval, startup, updates) only changes a value that is
// already on screen, so those groups are built once and updated in place (the paintX() closures
// below). That keeps a keystroke in the custom-interval field, or a click on a segment, from
// throwing focus back to <body> the way a full rebuild would.
// How long the "Unpair? Click to confirm" armed state stays live before it reverts on its own.
const UNPAIR_CONFIRM_MS = 5000;

function button(className, text) {
  const b = tag("button", className, text);
  b.type = "button";
  return b;
}

export function render(el, ctx) {
  el.classList.add("screen-settings");

  let config = null;
  // From the status snapshot, read once on entry: goldcap.gg refused the saved pairing (so the
  // Account group must not say "Paired"), and the app's own version for the Updates group.
  let refused = false;
  // The saved pairing's account has Pro (hasPro). Belongs to the pairing it was read for: a pair or
  // an unpair here drops it until the Status window hears from goldcap.gg again.
  let pro = false;
  let appVersion = "";
  // Set by dispose(). Every async handler below checks this right after its own await(s), so a
  // save, detect or pair that resolves after the player has left the screen cannot toast, repaint
  // or persist over another one.
  let disposed = false;
  // The one timer this screen owns: the Unpair confirm window. Shared across paintAccount's
  // closures so any rebuild of the Account group (or disposal of the screen) can cancel it.
  let unpairArmTimer = null;
  // Shared across buildGames/buildRetailRealm: whichever of the two last changed Retail's
  // folder, the Retail toggle, or the region re-populates the realm list the same way.
  let loadRealms = async () => {};
  // Whether a Classic Era install was seen under either game's folder (refreshDetectedInstalls).
  let classicEraFound = false;

  const top = tag("header", "set-head");
  const back = button("ibtn");
  back.title = "Back";
  back.setAttribute("aria-label", "Back to status");
  back.append(backIcon(20));
  back.addEventListener("click", () => ctx.show("status"));
  top.append(back, tag("h1", "", "Settings"));

  const body = tag("div", "set-body scroll");

  el.append(top, body);

  // Applies `patch` on top of `config` at once, before the save goes out, not after it resolves.
  // Two edits fired close together (click "60 min", then toggle "Launch at startup" before the
  // first save returns) must both land: merged only after the await, the second save would carry
  // the pre-edit config and undo the first edit, though both reported success.
  //
  // A rejected save unwinds only its own patch, and only if nothing newer has been layered on top
  // since (`config === next`, by reference: `next` is a fresh object every call).
  async function persist(patch) {
    const previous = config;
    const next = { ...config, ...patch };
    config = next;
    try {
      await ctx.api.saveConfig(next);
      if (disposed) return true;
      ctx.toast("Saved");
      return true;
    } catch (e) {
      if (disposed) return false;
      if (config === next) config = previous;
      ctx.toast(String(e), true);
      return false;
    }
  }

  // A section under its bronze strip, the strip carrying the section's icon.
  function group(title, icon) {
    const section = tag("section", "set-section");
    const h = tag("h2", "strip");
    h.append(icon, tag("span", "", title));
    section.append(h);
    body.append(section);
    return section;
  }

  // `input` is the one control the label names; `row`, when given, is what gets appended (the
  // label's `for` still points at `input` by id, wherever it sits inside `row`).
  function fieldBlock(id, labelText, input, row = input) {
    const wrap = tag("div", "field-block");
    const label = document.createElement("label");
    label.className = "label";
    label.htmlFor = id;
    label.textContent = labelText;
    input.id = id;
    wrap.append(label, row);
    return wrap;
  }

  // ---- games ----
  //
  // Each game gets its own folder row (checkbox, path, and its own folder button), the same
  // shape the wizard's Games step offers, for a player who wants to add, drop or repoint a game
  // later. Retail and Forever are found, set and picked apart, since they may not share a drive.

  let paintGames = () => {};

  async function refreshDetectedInstalls() {
    try {
      const detected = await ctx.api.detectInstalls();
      classicEraFound = Boolean(detected.classicEraFound);
    } catch {
      classicEraFound = false;
    }
  }

  // One game's row plus its own paint()/persist wiring, built once per screen entry.
  function folderRow(container, opts) {
    // onTickWithoutPath: where a tick with no folder yet gets one; the picker unless a row says.
    const { game, title, sub, enabledKey, pathKeyOf, onChange, onTickWithoutPath = onChange, afterChange } = opts;

    const row = tag("div", "game-set");

    const top = tag("label", "check-row");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.className = "cb";
    const pic = portrait(game, 36);
    const words = tag("span", "grow");
    words.style.cssText = "display:flex;flex-direction:column";
    words.append(tag("span", "leaf-title", title), tag("span", "leaf-sub", sub));
    top.append(box, pic, words);

    const pathRow = tag("div", "leaf-path");
    const pathText = tag("span", "mono path-text");
    const missing = tag("span", "not-found");
    missing.append(glyph("broken"), tag("span", "", "Not found"));
    const change = button("sbtn");
    pathRow.append(pathText, missing, change);

    row.append(top, pathRow);
    container.append(row);

    function paint() {
      const path = pathKeyOf(config);
      box.checked = Boolean(config[enabledKey]);
      pic.classList.toggle("off", !box.checked);
      pathText.textContent = path;
      pathText.hidden = !path;
      missing.hidden = Boolean(path);
      change.textContent = path ? "Change folder" : "Choose folder";
    }

    box.addEventListener("change", async () => {
      // A game with no folder yet is ticked by finding its folder (onTickWithoutPath turns it
      // on), not by a tick that would sync nothing. Unticking always just unticks, so a game
      // left on without a folder can be turned off.
      if (box.checked && !pathKeyOf(config)) {
        box.checked = false;
        await applyPatch(onTickWithoutPath);
        return;
      }
      await persist({ [enabledKey]: box.checked });
      if (disposed) return;
      paint();
      afterChange();
    });

    // getPatch returns the full patch: the new path plus turning the game on (finding a folder is
    // the signal that the player wants that game synced).
    async function applyPatch(getPatch) {
      try {
        const patch = await getPatch();
        if (disposed || !patch) return;
        const ok = await persist(patch);
        if (disposed || !ok) return;
        paint();
        afterChange();
      } catch (e) {
        if (disposed) return;
        ctx.toast(String(e), true);
      }
    }

    change.addEventListener("click", () => applyPatch(onChange));

    return paint;
  }

  function buildGames() {
    const games = group("Games", wowIcon(ICON.games, 22));

    const paintForever = folderRow(games, {
      game: "forever",
      title: "WoW: Forever",
      sub: "Everyone's prices, your scans when paired",
      enabledKey: "foreverEnabled",
      pathKeyOf: (c) => c.foreverRootPath,
      onChange: async () => {
        const picked = await ctx.api.pickForeverRoot();
        return picked ? { foreverRootPath: picked, foreverEnabled: true } : null;
      },
      onTickWithoutPath: () => foreverRootPatch(ctx.api.detectInstalls, ctx.api.pickForeverRoot),
      afterChange: () => {},
    });

    const paintRetail = folderRow(games, {
      game: "retail",
      title: "Retail",
      sub: "Realm prices",
      enabledKey: "retailEnabled",
      pathKeyOf: (c) => c.wowRetailPath,
      onChange: async () => {
        const picked = await ctx.api.pickWowPath();
        return picked ? { wowRetailPath: picked, retailEnabled: true } : null;
      },
      afterChange: () => {
        paintRetailVisibility();
        if (config.retailEnabled) loadRealms(config.wowRetailPath, config.region);
      },
    });

    const classicEra = tag("p", "info-line");
    classicEra.append(glyph("info"), tag("span", "", "Classic Era was found too, but GoldCap does not support it."));
    games.append(classicEra);

    paintGames = () => {
      paintForever();
      paintRetail();
      classicEra.hidden = !classicEraFound;
    };
    paintGames();
  }

  // ---- retail realm ----

  let paintRetailVisibility = () => {};

  function buildRetailRealm() {
    const retail = group("Retail realm", wowIcon(ICON.region, 22));
    // Shown only while Retail is on: Forever needs no realm, and with Retail off there is nothing
    // here to set.
    paintRetailVisibility = () => {
      retail.hidden = !config.retailEnabled;
    };

    const region = tag("select", "field");
    region.add(new Option("EU", "eu"));
    region.add(new Option("US", "us"));
    region.add(new Option("KR", "kr"));
    region.add(new Option("TW", "tw"));
    retail.append(fieldBlock("settings-region", "Region", region));

    function paintRegion() {
      region.value = config.region;
    }

    region.addEventListener("change", async () => {
      await persist({ region: region.value });
      if (disposed) return;
      // Re-synced from config either way: a no-op on success, on rejection it snaps the dropdown
      // back rather than leaving it on an unsaved region.
      paintRegion();
      // The realm list is per region: EU realms left on screen after switching to KR is how
      // someone ends up pinned to a realm that does not exist there.
      loadRealms(config.wowRetailPath, config.region);
    });

    // One control, and nothing to type: a free-text slug box accepted anything and saved it
    // unchecked, so sync stopped without a word.
    const realm = tag("select", "field");
    realm.id = "settings-realm";

    const realmHint = tag("p", "hint");

    const realmBlock = fieldBlock("settings-realm", "Realm", realm);
    realmBlock.append(realmHint);
    retail.append(realmBlock);

    const AUTO = "\u0000auto";

    function paintRealm() {
      realm.value = config.realmAuto ? AUTO : config.realmSlug;
      // A pinned realm that is not in the list yet (still loading, or an old config naming one the
      // region list does not have) keeps its own option rather than snapping to the first.
      if (!config.realmAuto && realm.value !== config.realmSlug && config.realmSlug) {
        realm.add(new Option(config.realmSlug, config.realmSlug), 1);
        realm.value = config.realmSlug;
      }
      realmHint.textContent = config.realmAuto
        ? "Follows the realm you logged into last: switch characters and prices follow."
        : "Pinned. Prices are always for this realm.";
    }

    realm.addEventListener("change", async () => {
      const value = realm.value;
      if (value === AUTO) {
        await persist({ realmAuto: true });
      } else {
        await persist({ realmAuto: false, realmSlug: value });
      }
      if (!disposed) paintRealm();
    });

    // Bumped by every call: a slow response landing after a newer one must not repopulate a list
    // that has moved on to another region or install.
    let realmRequest = 0;
    loadRealms = async (path, regionValue) => {
      const gen = ++realmRequest;
      realm.replaceChildren(new Option("Auto: my last played realm", AUTO));

      // The realms this install has logged into come first: for nearly everyone their realm is one
      // of two or three names, not one of several hundred.
      let played = [];
      try {
        const g = await ctx.api.detectGame(path);
        if (disposed || gen !== realmRequest) return;
        played = g.realmNames ?? [];
      } catch {
        /* an unreadable install just means no shortcuts */
      }

      let all = [];
      try {
        all = await ctx.api.listRegionRealms(regionValue);
        if (disposed || gen !== realmRequest) return;
      } catch {
        if (disposed || gen !== realmRequest) return;
        // Offline: the played names are still worth offering, resolved on pick.
      }

      const bySlug = new Map(all.map((r) => [r.slug, r.name]));
      const playedSlugs = [];
      for (const name of played) {
        const match = all.find(
          (r) => r.name.toLowerCase() === name.toLowerCase() || r.slug === name.toLowerCase(),
        );
        if (match && !playedSlugs.includes(match.slug)) playedSlugs.push(match.slug);
      }

      if (playedSlugs.length > 0) {
        const group = document.createElement("optgroup");
        group.label = "On this computer";
        for (const slug of playedSlugs) group.append(new Option(bySlug.get(slug) ?? slug, slug));
        realm.append(group);
      }
      if (all.length > 0) {
        const group = document.createElement("optgroup");
        group.label = "All realms";
        for (const r of all) group.append(new Option(r.name, r.slug));
        realm.append(group);
      }
      paintRealm();
    };

    paintRetailVisibility();
    paintRegion();
    paintRealm();
    // Populated once per screen entry; buildGames' Retail row is the only other caller.
    loadRealms(config.wowRetailPath, config.region);
  }

  // ---- sync, updates and the addon ----

  function buildSync() {
    const sync = group("Sync", wowIcon(ICON.sync, 22));

    // A segmented control, not a single input: a <label for> names one focusable target, so this
    // group is named the way a radio group is, with the custom field carrying its own aria-label.
    const intervalLabel = tag("span", "label");
    intervalLabel.id = "settings-interval-label";
    intervalLabel.textContent = "How often";

    const segs = tag("div", "segments");
    segs.setAttribute("role", "group");
    segs.setAttribute("aria-labelledby", "settings-interval-label");

    const custom = document.createElement("input");
    custom.className = "field mono custom-interval";
    custom.id = "settings-interval-custom";
    custom.type = "number";
    custom.min = "1";
    custom.step = "1";
    custom.setAttribute("aria-label", "Custom interval, in minutes");

    const presetSegs = [];
    for (const minutes of PRESET_INTERVALS) {
      const seg = button("segment", `${minutes} min`);
      seg.dataset.minutes = String(minutes);
      seg.addEventListener("click", async () => {
        await persist({ intervalMinutes: minutes });
        if (disposed) return;
        paintInterval();
      });
      segs.append(seg);
      presetSegs.push(seg);
    }

    const customSeg = button("segment", "Custom");
    customSeg.addEventListener("click", () => {
      // Reveal only: nothing is saved until the field is edited and left, below.
      custom.hidden = false;
      custom.focus();
    });
    segs.append(customSeg);

    custom.addEventListener("blur", async () => {
      const minutes = Number.parseInt(custom.value, 10);
      if (!Number.isFinite(minutes) || minutes < 1) {
        ctx.toast("Interval must be at least 1 minute", true);
        paintInterval();
        return;
      }
      if (minutes === config.intervalMinutes) {
        paintInterval();
        return;
      }
      await persist({ intervalMinutes: minutes });
      if (disposed) return;
      paintInterval();
    });

    // Which segment is lit, whether the custom field is open and what it shows: called after every
    // attempt (saved, reverted, rejected), so the lit segment always matches the saved interval.
    function paintInterval() {
      const minutes = config.intervalMinutes;
      const isPreset = PRESET_INTERVALS.includes(minutes);
      for (const seg of presetSegs) {
        const on = Number(seg.dataset.minutes) === minutes;
        seg.classList.toggle("on", on);
        seg.setAttribute("aria-pressed", String(on));
      }
      customSeg.classList.toggle("on", !isPreset);
      customSeg.setAttribute("aria-pressed", String(!isPreset));
      custom.hidden = isPreset;
      custom.value = String(minutes);
    }

    const intervalWrap = tag("div", "field-block");
    intervalWrap.style.gap = "6px";
    intervalWrap.append(intervalLabel, segs, custom);
    sync.append(intervalWrap);

    const startup = tag("label", "check-row");
    const startupBox = document.createElement("input");
    startupBox.type = "checkbox";
    startupBox.className = "cb";
    startupBox.id = "settings-launch-startup";
    startupBox.addEventListener("change", async () => {
      await persist({ launchAtStartup: startupBox.checked });
      if (disposed) return;
      paintStartup();
    });
    startup.append(startupBox, document.createTextNode("Launch at startup"));
    sync.append(startup);

    function paintStartup() {
      startupBox.checked = Boolean(config.launchAtStartup);
    }

    const updates = group("Updates", wowIcon(ICON.update, 22));

    const autoUpdate = tag("label", "check-row");
    const autoUpdateBox = document.createElement("input");
    autoUpdateBox.type = "checkbox";
    autoUpdateBox.className = "cb";
    autoUpdateBox.id = "settings-auto-update";
    autoUpdateBox.addEventListener("change", async () => {
      await persist({ autoUpdate: autoUpdateBox.checked });
      if (disposed) return;
      paintAutoUpdate();
    });
    autoUpdate.append(autoUpdateBox, document.createTextNode("Check for updates automatically"));
    updates.append(autoUpdate);

    function paintAutoUpdate() {
      autoUpdateBox.checked = Boolean(config.autoUpdate);
    }

    const addon = group("GoldCap addon", addonIcon(22));

    const addonInstall = tag("label", "check-row");
    const addonInstallBox = document.createElement("input");
    addonInstallBox.type = "checkbox";
    addonInstallBox.className = "cb";
    addonInstallBox.id = "settings-addon-install";
    addonInstallBox.addEventListener("change", async () => {
      await persist({ addonInstall: addonInstallBox.checked });
      if (disposed) return;
      paintAddonInstall();
      // Either way the Status window should not wait for the next scheduled look: on starts the
      // install, off makes no request and only rewrites the addon's lines.
      ctx.api.addonCheckNow().catch(() => {});
    });
    addonInstall.append(addonInstallBox, document.createTextNode("Install and update the GoldCap addon"));
    const addonInstallHint = tag("p", "hint indent", "A copy that CurseForge, Wago or another app manages is left alone.");
    addon.append(addonInstall, addonInstallHint);

    function paintAddonInstall() {
      addonInstallBox.checked = config.addonInstall !== false;
    }

    // Works whichever way the box above is set: it is the way to update for someone who turned the
    // background check off. A found update shows in the bar above the screens.
    const check = button("sbtn", "Check for updates");
    check.addEventListener("click", async () => {
      check.disabled = true;
      try {
        const update = await ctx.api.checkForUpdates();
        if (disposed) return;
        ctx.toast(
          update
            ? `Version ${update.version} is ready to install`
            : "You're on the latest version",
        );
      } catch (e) {
        if (disposed) return;
        ctx.toast(`Could not check for updates: ${e}`, true);
      } finally {
        check.disabled = false;
      }
    });
    const checkRow = tag("div", "row");
    checkRow.append(check, tag("span", "hint", appVersion ? `This is v${appVersion}` : ""));
    updates.append(checkRow);

    paintInterval();
    paintStartup();
    paintAutoUpdate();
    paintAddonInstall();
  }

  // ---- account ----
  //
  // The one structural group: pairing, unpairing and a refused pairing each swap in other
  // controls, so a rebuild is right here. `paintAccount` replaces only accountBody (the strip
  // stays) and, when told to, moves focus to the state line, so a screen reader announces the new
  // state instead of losing focus to <body>.

  let paintAccount = () => {};

  function buildAccount() {
    const account = group("Account", wowIcon(ICON.account, 22));
    const accountBody = tag("div", "stack");
    accountBody.style.gap = "12px";
    account.append(accountBody);

    paintAccount = (focus = false) => {
      // Any rebuild (pair, unpair, the first paint) cancels a pending Unpair confirm window: the
      // button it belonged to is about to go, and a control left armed is a trap.
      clearTimeout(unpairArmTimer);
      unpairArmTimer = null;

      accountBody.replaceChildren();
      const paired = config.companionToken.trim() !== "";
      const { tone, text } = accountState(paired, refused, pro);

      const line = tag("div", `account-line${tone === "broken" ? " refused" : ""}`);
      line.style.alignItems = "flex-start";
      const mark = glyph(tone, 18);
      mark.style.marginTop = "1px";
      const state = tag("p", "account-state", paired ? text : `${text} ${PAIR_HOW.replace(" in Settings here", " below")}`);
      state.tabIndex = -1;
      line.append(mark, state);
      accountBody.append(line);

      // Below everything else when the pairing was refused (see the Unpair button).
      let trailing = null;
      if (paired) {
        // Unpairing is not fully recoverable: the ledger the addon holds is capped and WoW
        // rewrites SavedVariables at logout, so an unpair left unnoticed long enough loses data.
        // There is no modal anywhere in this design, so the button becomes its own confirmation;
        // its visible text is its accessible name, so the armed state is announced as shown.
        const drop = button("sbtn", "Unpair");
        if (!refused) {
          line.style.alignItems = "center";
          mark.style.marginTop = "0";
        }

        function disarm() {
          // Disabling a focused button fires `blur`: without this guard the confirming click
          // (which disables `drop` while the request runs) would revert its own label. The catch
          // below clears `disabled` before calling disarm() for real.
          if (drop.disabled) return;
          clearTimeout(unpairArmTimer);
          unpairArmTimer = null;
          drop.classList.remove("warn");
          drop.textContent = "Unpair";
        }

        drop.addEventListener("blur", disarm);

        drop.addEventListener("click", async () => {
          if (unpairArmTimer === null) {
            drop.classList.add("warn");
            drop.textContent = "Unpair? Click to confirm";
            unpairArmTimer = setTimeout(disarm, UNPAIR_CONFIRM_MS);
            return;
          }

          clearTimeout(unpairArmTimer);
          unpairArmTimer = null;
          drop.disabled = true;
          try {
            await ctx.api.unpair();
            if (disposed) return;
            config = { ...config, companionToken: "" };
            refused = false;
            pro = false;
            ctx.toast("Unpaired");
            paintAccount(true);
          } catch (e) {
            if (disposed) return;
            ctx.toast(String(e), true);
            drop.disabled = false;
            disarm();
          }
        });
        // Refused, Unpair stays: a player who revoked this computer on purpose can drop it here.
        if (refused) {
          drop.style.alignSelf = "flex-start";
          trailing = drop;
        } else {
          line.append(drop);
        }
      }
      if (!paired || refused) {
        // Not paired, or goldcap.gg refused the saved pairing: a new code, and Pair (again).
        const open = button("sbtn");
        open.style.alignSelf = "flex-start";
        open.append(tag("span", "", "Open goldcap.gg/account"), outIcon(14));
        open.addEventListener("click", () =>
          ctx.api.openAccountPage().catch((e) => ctx.toast(String(e), true)),
        );

        const code = tag("input", "field mono code-field");
        code.placeholder = "ABCD-1234";
        code.autocomplete = "off";
        code.spellcheck = false;

        const pair = button("rbtn h44", refused ? "Pair again" : "Pair");
        pair.disabled = true;
        const pairRow = tag("div", "pair-row");
        pairRow.append(code, pair);

        code.addEventListener("input", () => {
          code.value = formatPairCode(code.value);
          pair.disabled = code.value.length < 9;
        });
        pair.addEventListener("click", async () => {
          pair.disabled = true;
          try {
            await ctx.api.pairWithCode(code.value);
            if (disposed) return;
            // The real token never comes back through the UI's own patches, so getConfig() is the
            // only way to see it. A new pairing has not been refused.
            config = await ctx.api.getConfig();
            if (disposed) return;
            refused = false;
            pro = false;
            ctx.toast("Paired with goldcap.gg");
            paintAccount(true);
          } catch (e) {
            if (disposed) return;
            ctx.toast(String(e), true);
            pair.disabled = false;
          }
        });

        accountBody.append(open, fieldBlock("settings-pair-code", "Pairing code", code, pairRow));
        // Opened from a Pair button on the Status window: straight to the code, not the top of a
        // long screen the player would have to scroll.
        if (ctx.opts?.focus === "pair") {
          code.scrollIntoView({ block: "center" });
          code.focus();
          focus = false;
        }
      }

      if (trailing) accountBody.append(trailing);
      if (focus) state.focus();
    };

    paintAccount();
  }

  ctx.api
    .getConfig()
    .then(async (c) => {
      if (disposed) return;
      config = c;
      try {
        const s = await ctx.api.getStatus();
        refused = Boolean(s.pairingRefused);
        pro = hasPro(s);
        appVersion = s.version ?? "";
      } catch {
        /* the screen still works without them */
      }
      await refreshDetectedInstalls();
      if (disposed) return;
      buildGames();
      buildRetailRealm();
      buildSync();
      buildAccount();
    })
    .catch((e) => {
      if (disposed) return;
      ctx.toast(String(e), true);
    });

  return {
    // The Unpair confirm window is the only timer this screen owns; `disposed` stops every other
    // pending handler (persist, detect, pair, unpair, the first load) once the screen is gone.
    dispose() {
      disposed = true;
      clearTimeout(unpairArmTimer);
    },
  };
}
