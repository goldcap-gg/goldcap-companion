// Every state the Status and Wizard screens can be in, as the shapes get_status/get_config/
// detect_installs actually return. This file is the manual check-list: if a state is not here, it
// has not been looked at.

const NOW = Math.floor(Date.now() / 1000);

const configured = {
  region: "eu",
  realmSlug: "dentarg",
  wowRetailPath: "C:\\Program Files (x86)\\World of Warcraft\\_retail_",
  foreverRootPath: "",
  retailEnabled: true,
  foreverEnabled: false,
  intervalMinutes: 30,
  launchAtStartup: true,
  autoUpdate: true,
  addonInstall: true,
  companionToken: "tok",
};

const stage = (state, at, detail, error = null) => ({ state, at, detail, error });

export const FIXTURES = {
  "unconfigured (wizard)": {
    config: { ...configured, realmSlug: "", wowRetailPath: "", retailEnabled: false, foreverEnabled: false, companionToken: "" },
    detectedPath: "C:\\Program Files (x86)\\World of Warcraft\\_retail_",
    foreverRoot: "",
    game: { region: "eu", realmNames: ["Tarren Mill", "Ravencrest"] },
    status: {
      configured: false, paired: false, retailEnabled: false, foreverEnabled: false, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: null, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Waiting for setup"),
      addon: stage("notConnected", null, "Waiting for setup"),
      ledger: stage("notConnected", null, "Waiting for setup"),
    },
  },

  "wizard: no install found": {
    config: { ...configured, realmSlug: "", wowRetailPath: "", retailEnabled: false, foreverEnabled: false, companionToken: "" },
    detectedPath: "",
    foreverRoot: "",
    game: { region: "eu", realmNames: [] },
    status: {
      configured: false, paired: false, retailEnabled: false, foreverEnabled: false, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: null, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Waiting for setup"),
      addon: stage("notConnected", null, "Waiting for setup"),
      ledger: stage("notConnected", null, "Waiting for setup"),
    },
  },

  "wizard: install but no realms": {
    config: { ...configured, realmSlug: "", wowRetailPath: "", retailEnabled: false, foreverEnabled: false, companionToken: "" },
    detectedPath: "C:\\Program Files (x86)\\World of Warcraft\\_retail_",
    foreverRoot: "",
    game: { region: "eu", realmNames: [] },
    status: {
      configured: false, paired: false, retailEnabled: false, foreverEnabled: false, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: null, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Waiting for setup"),
      addon: stage("notConnected", null, "Waiting for setup"),
      ledger: stage("notConnected", null, "Waiting for setup"),
    },
  },

  // The default production first run, not an edge case: Config::load_or_init
  // auto-detects wowRetailPath/foreverRootPath and persists them before the
  // wizard ever opens, so a wholly-empty config is actually the rare case.
  // This one also pairs a config the user never finished (companionToken
  // already set, interval and startup already changed from their defaults,
  // Retail already turned on) before an earlier session hit "Later" (or
  // just quit) with the realm still unresolved. The wizard reopening on
  // realmSlug being empty must not wipe any of that.
  "wizard: upgrade with a token": {
    config: {
      region: "eu",
      realmSlug: "",
      wowRetailPath: "C:\\Program Files (x86)\\World of Warcraft\\_retail_",
      foreverRootPath: "",
      retailEnabled: true,
      foreverEnabled: false,
      intervalMinutes: 45,
      launchAtStartup: false,
      autoUpdate: false,
      companionToken: "tok",
    },
    detectedPath: "C:\\Program Files (x86)\\World of Warcraft\\_retail_",
    foreverRoot: "",
    game: { region: "eu", realmNames: ["Tarren Mill", "Ravencrest"] },
    status: {
      configured: false, paired: true, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: null, intervalMinutes: 45, version: "1.15.0",
      prices: stage("notConnected", null, "Waiting for setup"),
      addon: stage("notConnected", null, "Waiting for setup"),
      ledger: stage("notConnected", null, "Waiting for setup"),
    },
  },

  // A player who has only WoW: Forever installed: the wizard's Games step
  // finds only a Forever client, and the whole flow never asks for a realm.
  "wizard: forever-only, first run": {
    config: {
      region: "eu",
      realmSlug: "",
      wowRetailPath: "",
      foreverRootPath: "",
      retailEnabled: false,
      foreverEnabled: false,
      intervalMinutes: 30,
      launchAtStartup: true,
      autoUpdate: true,
      companionToken: "",
    },
    detectedPath: "",
    foreverRoot: "C:\\Program Files (x86)\\World of Warcraft",
    game: { region: "eu", realmNames: [] },
    status: {
      configured: false, paired: false, retailEnabled: false, foreverEnabled: false, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: null, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Waiting for setup"),
    },
  },

  // Retail and Forever were found on two entirely different drives, the case this whole
  // feature exists for. The wizard's Games step must offer both independently, each with its own
  // path, even though neither folder is anywhere near the other.
  "wizard: two drives, first run": {
    config: {
      region: "eu",
      realmSlug: "",
      wowRetailPath: "",
      foreverRootPath: "",
      retailEnabled: false,
      foreverEnabled: false,
      intervalMinutes: 30,
      launchAtStartup: true,
      autoUpdate: true,
      companionToken: "",
    },
    detectedPath: "C:\\Program Files (x86)\\World of Warcraft\\_retail_",
    foreverRoot: "D:\\Games\\World of Warcraft",
    game: { region: "eu", realmNames: ["Tarren Mill"] },
    status: {
      configured: false, paired: false, retailEnabled: false, foreverEnabled: false, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: null, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Waiting for setup"),
      addon: stage("notConnected", null, "Waiting for setup"),
      ledger: stage("notConnected", null, "Waiting for setup"),
    },
  },

  // Both a Retail and a Forever client sit under the same WoW folder, plus a
  // Classic Era install the wizard shows but cannot turn on.
  "wizard: both games, plus an unsupported one": {
    config: { ...configured, realmSlug: "", wowRetailPath: "", retailEnabled: false, foreverEnabled: false, companionToken: "" },
    detectedPath: "C:\\Program Files (x86)\\World of Warcraft\\_retail_",
    foreverRoot: "C:\\Program Files (x86)\\World of Warcraft",
    classicEraFound: true,
    game: { region: "eu", realmNames: ["Tarren Mill"] },
    status: {
      configured: false, paired: false, retailEnabled: false, foreverEnabled: false, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: null, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Waiting for setup"),
      addon: stage("notConnected", null, "Waiting for setup"),
      ledger: stage("notConnected", null, "Waiting for setup"),
    },
  },

  "everything works": {
    config: { ...configured, foreverEnabled: true, foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft" },
    // Settings → "Check for updates" finds this one; in every other fixture
    // the check answers that this is the latest version.
    update: { version: "1.15.1", kind: "pending", action: "Install and restart" },
    status: {
      configured: true, paired: true, retailEnabled: true, foreverEnabled: true, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 1560, intervalMinutes: 30, version: "1.15.0",
      // The whole-market payload the last good tick wrote. get_status sends null for both
      // without one; the fixtures that leave them out render the same.
      marketItems: 9439, marketTs: NOW - 2400,
      prices: stage("ok", NOW - 240, "Fetched from goldcap.gg"),
      addon: stage("ok", NOW - 240, "Written to GoldCap_AppData"),
      ledger: stage("ok", NOW - 240, "142 rows sent"),
      games: [
        {
          folder: "_classic_beta_", game: "forever",
          market: "us-beta-classic-beta-pve-2-horde", realm: "Classic Beta PvE 2", faction: "Horde",
          lastSentAt: NOW - 720, sentItems: 2310, crowdItems: 1974, crowdTs: NOW - 600, crowdWrittenAt: NOW - 60,
        },
      ],
    },
  },

  // A Forever-only player: no Retail card at all, just the Forever card and
  // its own reminder about when a scan actually reaches disk.
  "forever-only: status": {
    config: {
      region: "eu",
      realmSlug: "",
      wowRetailPath: "",
      foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft",
      retailEnabled: false,
      foreverEnabled: true,
      intervalMinutes: 30,
      launchAtStartup: true,
      autoUpdate: true,
      companionToken: "tok",
    },
    status: {
      configured: true, paired: true, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 900, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [
        {
          folder: "_classic_beta_", game: "forever",
          market: "us-beta-classic-beta-pve-2-horde", realm: "Classic Beta PvE 2", faction: "Horde",
          lastSentAt: NOW - 720, sentItems: 2310, crowdItems: 1974, crowdTs: NOW - 600, crowdWrittenAt: NOW - 60,
        },
      ],
    },
  },

  // The Forever card after goldcap.gg counted the last scan: how many prices it updated and how
  // many of those nobody else had in the last 24 hours.
  "forever-only: scan impact": {
    config: {
      region: "eu",
      realmSlug: "",
      wowRetailPath: "",
      foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft",
      retailEnabled: false,
      foreverEnabled: true,
      intervalMinutes: 30,
      launchAtStartup: true,
      autoUpdate: true,
      companionToken: "tok",
    },
    status: {
      configured: true, paired: true, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 900, intervalMinutes: 30, version: "1.16.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [
        {
          folder: "_classic_beta_", game: "forever",
          market: "us-beta-classic-beta-pve-2-alliance", realm: "Classic Beta PvE 2", faction: "Alliance",
          lastSentAt: NOW - 12, sentItems: 2324, crowdItems: 1974, crowdTs: NOW - 600, crowdWrittenAt: NOW - 60,
          impact: { at: NOW - 40, sentAt: NOW - 12, updated: 412, onlyYours: 38, first: false, realm: "Classic Beta PvE 2", faction: "Alliance" },
        },
      ],
    },
  },

  // The first scan on a market nobody had scanned: the card says the player opened it.
  "forever-only: opened a market": {
    config: {
      region: "eu",
      realmSlug: "",
      wowRetailPath: "",
      foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft",
      retailEnabled: false,
      foreverEnabled: true,
      intervalMinutes: 30,
      launchAtStartup: true,
      autoUpdate: true,
      companionToken: "tok",
    },
    status: {
      configured: true, paired: true, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 900, intervalMinutes: 30, version: "1.16.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [
        {
          folder: "_classic_beta_", game: "forever",
          market: "us-beta-classic-beta-pve-2-horde", realm: "Classic Beta PvE 2", faction: "Horde",
          lastSentAt: NOW - 30, sentItems: 2210,
          impact: { at: NOW - 60, sentAt: NOW - 30, updated: 2210, onlyYours: 2210, first: true, realm: "Classic Beta PvE 2", faction: "Horde" },
        },
      ],
    },
  },

  // A Forever-only player who has never had a scan accepted yet: no market,
  // no crowd line, just the "no scan uploaded yet" state and the reminder.
  "forever-only: no scan yet": {
    config: {
      region: "eu",
      realmSlug: "",
      wowRetailPath: "",
      foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft",
      retailEnabled: false,
      foreverEnabled: true,
      intervalMinutes: 30,
      launchAtStartup: true,
      autoUpdate: true,
      companionToken: "",
    },
    status: {
      configured: true, paired: false, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 1800, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [{ folder: "_classic_beta_", game: "forever" }],
    },
  },

  // A Steam Deck: paired, but the game is not in the folder the Companion was given.
  "forever-only: game not in the folder": {
    foreverRoot: "/home/deck/.local/share/Steam/steamapps/compatdata/3141592653/pfx/drive_c/Program Files (x86)/World of Warcraft",
    config: { ...configured, realmSlug: "", wowRetailPath: "", retailEnabled: false, foreverEnabled: true, foreverRootPath: "/home/deck/.local/share/Steam/steamapps/compatdata/2937465108/pfx/drive_c/Program Files (x86)/World of Warcraft" },
    status: {
      configured: true, paired: true, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 780, intervalMinutes: 30, version: "1.36.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [],
      foreverMissing: "/home/deck/.local/share/Steam/steamapps/compatdata/2937465108/pfx/drive_c/Program Files (x86)/World of Warcraft",
    },
  },

  // The same Deck with a second copy of the game in that folder, one nobody has played.
  "forever-only: nothing saved in the folder": {
    foreverRoot: "/home/deck/.local/share/Steam/steamapps/compatdata/3141592653/pfx/drive_c/Program Files (x86)/World of Warcraft",
    config: { ...configured, realmSlug: "", wowRetailPath: "", retailEnabled: false, foreverEnabled: true, foreverRootPath: "/home/deck/.local/share/Steam/steamapps/compatdata/2937465108/pfx/drive_c/Program Files (x86)/World of Warcraft" },
    status: {
      configured: true, paired: true, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 780, intervalMinutes: 30, version: "1.36.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [{ folder: "_forever_", game: "forever" }],
      foreverUnsaved: "/home/deck/.local/share/Steam/steamapps/compatdata/2937465108/pfx/drive_c/Program Files (x86)/World of Warcraft",
    },
  },

  // Paired and scanning, but the addon wrote the scan without a realm: the card says why it was
  // not sent instead of waiting for a first scan.
  "forever-only: scan not sent (no realm)": {
    config: { ...configured, foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft", retailEnabled: false, foreverEnabled: true },
    status: {
      configured: true, paired: true, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 1800, intervalMinutes: 30, version: "1.22.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [{
        folder: "_forever_", game: "forever",
        skipped: "Your last scan has no realm name, so it was not sent. Update the GoldCap addon.",
      }],
    },
  },

  // The game named no realm; the scan went up by its server, and goldcap.gg has not learned which
  // realm that server is yet.
  "forever-only: realm unknown to goldcap.gg": {
    config: { ...configured, foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft", retailEnabled: false, foreverEnabled: true },
    status: {
      configured: true, paired: true, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 1800, intervalMinutes: 30, version: "1.22.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [{
        folder: "_forever_", game: "forever", lastScanAt: NOW - 120, lastSentAt: NOW - 60, sentItems: 1974,
        note: "goldcap.gg does not know your realm yet. It will as soon as another player on it scans, or after you play a character the game named the realm for.",
      }],
    },
  },

  // The player who scanned the auction house, logged out, and pressed Later at Connect: the scan
  // stays on disk, and goldcap.gg has not named its market yet (or has not been asked).
  "forever-only, not paired, scans on disk": {
    config: {
      region: "eu",
      realmSlug: "",
      wowRetailPath: "",
      foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft",
      retailEnabled: false,
      foreverEnabled: true,
      intervalMinutes: 30,
      launchAtStartup: true,
      autoUpdate: true,
      companionToken: "",
    },
    status: {
      configured: true, paired: false, retailEnabled: false, foreverEnabled: true, region: "eu", realmSlug: "",
      syncing: false, nextTickAt: NOW + 1800, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "Retail is off"),
      addon: stage("notConnected", null, "Retail is off"),
      ledger: stage("notConnected", null, "Retail is off"),
      games: [{ folder: "_classic_beta_", game: "forever", lastScanAt: NOW - 900 }],
    },
  },

  // A retail-only player, the common case today, and the one that must
  // render byte-for-byte what it always has: three stage rows, no Forever
  // card, no games list.
  "retail-only: status": {
    config: configured,
    status: {
      configured: true, paired: true, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 1560, intervalMinutes: 30, version: "1.15.0",
      marketItems: 9439, marketTs: NOW - 2400,
      prices: stage("ok", NOW - 240, "Fetched from goldcap.gg"),
      addon: stage("ok", NOW - 240, "Written to GoldCap_AppData"),
      ledger: stage("ok", NOW - 240, "142 rows sent"),
    },
  },

  "syncing right now": {
    config: configured,
    status: {
      configured: true, paired: true, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: true, nextTickAt: NOW + 1800, intervalMinutes: 30, version: "1.15.0",
      marketItems: 9439, marketTs: NOW - 5400,
      prices: stage("ok", NOW - 1800, "Fetched from goldcap.gg"),
      addon: stage("ok", NOW - 1800, "Written to GoldCap_AppData"),
      ledger: stage("ok", NOW - 1800, "142 rows sent · 8 queued"),
    },
  },

  "prices broken": {
    config: configured,
    status: {
      configured: true, paired: true, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 600, intervalMinutes: 30, version: "1.15.0",
      siteUnreachable: true,
      prices: stage("broken", NOW - 7200, "Could not reach goldcap.gg", "goldcap.gg answered 500"),
      addon: stage("ok", NOW - 7200, "Written to GoldCap_AppData"),
      ledger: stage("ok", NOW - 7200, "142 rows sent"),
    },
  },

  "addon not installed": {
    config: configured,
    status: {
      configured: true, paired: true, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 900, intervalMinutes: 30, version: "1.15.0",
      prices: stage("ok", NOW - 120, "Fetched from goldcap.gg"),
      addon: stage("broken", null, "The GoldCap addon is not installed"),
      ledger: stage("notConnected", null, "No ledger yet: launch WoW with GoldCap"),
    },
  },

  "not paired": {
    config: { ...configured, companionToken: "" },
    status: {
      configured: true, paired: false, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 300, intervalMinutes: 30, version: "1.15.0",
      prices: stage("ok", NOW - 60, "Fetched from goldcap.gg"),
      addon: stage("ok", NOW - 60, "Written to GoldCap_AppData"),
      ledger: stage("notConnected", null, "Not paired, nothing is uploaded"),
    },
  },

  "game idle for a week": {
    config: configured,
    status: {
      configured: true, paired: true, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 1200, intervalMinutes: 30, version: "1.15.0",
      prices: stage("ok", NOW - 300, "Fetched from goldcap.gg"),
      addon: stage("ok", NOW - 300, "Written to GoldCap_AppData"),
      ledger: stage("notConnected", null, "No ledger yet: launch WoW with GoldCap"),
    },
  },

  "upload refused": {
    config: configured,
    status: {
      configured: true, paired: true, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 400, intervalMinutes: 30, version: "1.15.0",
      prices: stage("ok", NOW - 180, "Fetched from goldcap.gg"),
      addon: stage("ok", NOW - 180, "Written to GoldCap_AppData"),
      ledger: stage("broken", NOW - 90000, "Upload was refused", "goldcap.gg answered 400. The Companion tries again with the next sync."),
    },
  },

  "addon has no file yet": {
    config: configured,
    status: {
      configured: true, paired: true, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 700, intervalMinutes: 30, version: "1.15.0",
      prices: stage("ok", NOW - 90, "Fetched from goldcap.gg"),
      addon: stage("notConnected", null, "No price file written yet"),
      ledger: stage("ok", NOW - 90, "142 rows sent"),
    },
  },

  "configured, never synced, unpaired": {
    config: { ...configured, companionToken: "" },
    status: {
      configured: true, paired: false, retailEnabled: true, foreverEnabled: false, region: "eu", realmSlug: "dentarg",
      syncing: false, nextTickAt: NOW + 1800, intervalMinutes: 30, version: "1.15.0",
      prices: stage("notConnected", null, "No sync yet"),
      addon: stage("notConnected", null, "No price file written yet"),
      ledger: stage("notConnected", null, "Not paired, nothing is uploaded"),
    },
  },
};

// Unpaired, and goldcap.gg named the market of the scan on disk: everyone's prices come back,
// the player's own scan stays home.
{
  const base = FIXTURES["forever-only, not paired, scans on disk"];
  FIXTURES["forever-only, not paired, everyone's prices"] = {
    config: base.config,
    status: {
      ...base.status,
      games: [{
        folder: "_classic_beta_", game: "forever", lastScanAt: NOW - 900,
        market: "us-beta-classic-beta-pve-2-horde", realm: "Classic Beta PvE 2", faction: "Horde",
        crowdItems: 1974, crowdTs: NOW - 600, crowdWrittenAt: NOW - 300,
      }],
    },
  };
}

// Region: every fixture above is an EU player whose Config.wtf names EU. These are the others.
const wizardRetail = (game, detectedRegion) => ({
  ...FIXTURES["unconfigured (wizard)"],
  game,
  detectedRegion,
});
FIXTURES["wizard: US portal"] = wizardRetail({ region: "us", realmNames: ["Stormrage", "Area 52"] }, "us");
FIXTURES["wizard: no portal, realm only on US"] = wizardRetail({ region: null, realmNames: ["Area 52"] }, "us");
FIXTURES["wizard: KR portal, realm on TW"] = wizardRetail({ region: "kr", realmNames: ["Shadowmoon"] }, "tw");
// Stormrage is a realm name on both US and EU: the wizard asks instead of guessing.
FIXTURES["wizard: no portal, region unknown"] = wizardRetail({ region: null, realmNames: ["Stormrage"] }, null);

const usConfigured = { ...configured, region: "us", realmSlug: "stormrage", realmAuto: true };
FIXTURES["retail-only: US status"] = {
  config: usConfigured,
  status: { ...FIXTURES["retail-only: status"].status, region: "us", realmSlug: "stormrage", realmAuto: true, realmName: "Stormrage" },
};
// An install from before region detection: saved EU (the old default), plays on a US-only realm.
FIXTURES["retail: set to EU, plays on US"] = {
  config: { ...configured, realmSlug: "", realmAuto: true },
  detectedRegion: "us",
  status: {
    ...FIXTURES["retail-only: status"].status,
    realmSlug: "",
    realmAuto: true,
    realmName: null,
    regionHint: "us",
    prices: stage("broken", null, "No EU realm to fetch", "Log in to a character once, or pick your realm in Settings."),
    addon: stage("notConnected", null, "No price file written yet"),
  },
};

// One snapshot per kind of addon card, on top of the retail-only player.
const addonLine = (over) => ({
  dir: "C:\\Program Files (x86)\\World of Warcraft\\_retail_\\Interface\\AddOns",
  folder: "_retail_", game: "retail", kind: "managed",
  installedVersion: "0.22.0", availableVersion: "0.22.0",
  updatedAt: NOW - 3600, lastChange: "updated", error: null,
  ...over,
});
const withAddons = (addons) => ({
  config: configured,
  status: { ...FIXTURES["retail-only: status"].status, addons },
});
FIXTURES["addon: kept by the companion"] = withAddons([addonLine({})]);
FIXTURES["addon: installed just now"] = withAddons([addonLine({ updatedAt: null, lastChange: "installed" })]);
FIXTURES["addon: kept by another app"] = withAddons([addonLine({ kind: "foreign", installedVersion: "0.20.0", updatedAt: null, lastChange: null })]);
FIXTURES["addon: handed over"] = withAddons([addonLine({ kind: "takenOver", installedVersion: "0.22.0", updatedAt: null, lastChange: null })]);
FIXTURES["addon: waiting for the game to close"] = withAddons([addonLine({ kind: "waiting", availableVersion: "0.23.0" })]);
FIXTURES["addon: could not be updated"] = withAddons([addonLine({ kind: "failed", error: "could not move the new addon in: Access is denied. (os error 5)" })]);
FIXTURES["addon: retail and forever"] = withAddons([
  addonLine({}),
  addonLine({ dir: "C:\\Program Files (x86)\\World of Warcraft\\_classic_beta_\\Interface\\AddOns", folder: "_classic_beta_", game: "forever", kind: "foreign", installedVersion: "0.21.0", updatedAt: null }),
]);

// ---- the Bronze and night artboards, one fixture each, on the artboards' own numbers ----

const forever = { ...configured, foreverEnabled: true, foreverRootPath: "C:\\Program Files (x86)\\World of Warcraft" };
const addon41 = (over) => addonLine({ installedVersion: "0.41.0", availableVersion: "0.41.0", updatedAt: NOW - 86400, ...over });
const foreverAddon = (over) =>
  addon41({ dir: "C:\\Program Files (x86)\\World of Warcraft\\_forever_\\Interface\\AddOns", folder: "_forever_", game: "forever", ...over });
const thunderfury = (over) => ({
  folder: "_forever_", game: "forever",
  market: "eu-camwow-eu5-realm-7-pve-horde", realm: "CAMWOW EU5 Realm 7 PvE", faction: "Horde",
  lastScanAt: NOW - 760, lastSentAt: NOW - 720, sentItems: 2310,
  crowdItems: 1974, crowdTs: NOW - 600, crowdWrittenAt: NOW - 60,
  impact: { at: NOW - 760, sentAt: NOW - 720, updated: 412, onlyYours: 38, first: false, realm: "CAMWOW EU5 Realm 7 PvE", faction: "Horde" },
  gear: { state: "pro", items: 37, writtenAt: NOW - 120, fetchedAt: NOW - 120 },
  ...over,
});
const tarrenMill = {
  configured: true, paired: true, retailEnabled: true, foreverEnabled: true, region: "eu", realmSlug: "", realmAuto: true,
  realmName: "Tarren Mill", pairingRefused: false, siteUnreachable: false,
  syncing: false, nextTickAt: NOW + 1560, intervalMinutes: 30, version: "1.36.0",
  marketItems: 9439, marketTs: NOW - 2400,
  prices: stage("ok", NOW - 240, "Fetched from goldcap.gg"),
  addon: stage("ok", NOW - 240, "Written to GoldCap_AppData"),
  ledger: stage("ok", NOW - 240, "142 rows sent"),
  regionHint: null,
};

FIXTURES["design: Status, Pro account"] = {
  config: { ...forever, realmSlug: "", realmAuto: true },
  status: { ...tarrenMill, accountPlan: "pro", games: [thunderfury({})], addons: [foreverAddon({}), addon41({})] },
};

FIXTURES["design: Status, free account"] = {
  config: { ...forever, realmSlug: "", realmAuto: true },
  status: {
    ...tarrenMill,
    accountPlan: "free",
    games: [thunderfury({ gear: { state: "notPro", items: null, writtenAt: null, fetchedAt: null } })],
    addons: [foreverAddon({}), addon41({})],
  },
};

FIXTURES["design: goldcap.gg unreachable"] = {
  config: { ...forever, realmSlug: "", realmAuto: true },
  status: {
    ...tarrenMill,
    siteUnreachable: true,
    nextTickAt: NOW + 60,
    marketItems: 9439,
    prices: stage("broken", NOW - 7200, "Could not reach goldcap.gg", "timed out after 60 s"),
    addon: stage("ok", NOW - 7200, "Written to GoldCap_AppData"),
    ledger: stage("notConnected", NOW - 7200, "8 rows wait for goldcap.gg"),
    games: [thunderfury({
      lastScanAt: NOW - 300, scanWaits: true, crowdWrittenAt: NOW - 7200, impact: null,
      gear: { state: "kept", items: 37, writtenAt: NOW - 7200, fetchedAt: NOW - 7200 },
    })],
    addons: [foreverAddon({}), addon41({})],
  },
};

FIXTURES["design: pairing refused"] = {
  config: { ...forever, realmSlug: "", realmAuto: true },
  status: {
    ...tarrenMill,
    // Pro as last heard, and still no badge: a refused pairing shows no plan.
    accountPlan: "pro",
    pairingRefused: true,
    ledger: stage("broken", NOW - 3 * 86400, "Pairing refused", "Your sales wait on this computer until you pair again."),
    games: [thunderfury({
      unauthorized: true, impact: null,
      gear: { state: "unpaired", items: null, writtenAt: null, fetchedAt: null },
    })],
    addons: [foreverAddon({}), addon41({})],
  },
};

FIXTURES["design: wrong region, addon kept by another app"] = {
  config: { ...configured, realmSlug: "", realmAuto: true },
  detectedRegion: "us",
  status: {
    ...tarrenMill,
    foreverEnabled: false,
    realmName: null,
    regionHint: "us",
    nextTickAt: NOW + 600,
    prices: stage("broken", null, "No EU realm to fetch", "Log in to a character once, or pick your realm in Settings."),
    addon: stage("notConnected", null, "No price file written yet"),
    ledger: stage("ok", NOW - 3600, "142 rows sent"),
    games: [],
    addons: [addon41({ kind: "foreign", installedVersion: "0.38.2", availableVersion: "0.41.0", updatedAt: null, lastChange: null })],
  },
};

FIXTURES["design: update waiting"] = {
  config: { ...configured, realmSlug: "", realmAuto: true },
  update: { version: "1.28.1", kind: "pending", action: "Install and restart" },
  updateReady: { version: "1.28.1", kind: "pending", action: "Install and restart" },
  status: {
    ...tarrenMill,
    foreverEnabled: false,
    games: [],
    addons: [addon41({ kind: "waiting", installedVersion: "0.40.0", availableVersion: "0.41.0" })],
  },
};

FIXTURES["design: first run, games"] = {
  ...FIXTURES["wizard: both games, plus an unsupported one"],
};

FIXTURES["design: no game folder found"] = {
  ...FIXTURES["wizard: no install found"],
  pickForeverRootError: "No WoW: Forever found under D:\\Games. Pick the World of Warcraft folder that has _forever_ in it",
};

// Everything that can make the window long and the words wide, at once: the check that nothing
// overflows, gets cut or hides behind the footer.
FIXTURES["worst case: everything at once"] = {
  config: { ...forever, realmSlug: "", realmAuto: true, companionToken: "tok" },
  updateReady: { version: "1.28.1", kind: "manual", action: "Open downloads" },
  status: {
    ...tarrenMill,
    realmName: "Azjol-Nerub and the Twisting Nether of Very Long Realm Names",
    regionHint: "us",
    siteUnreachable: true,
    syncing: false,
    prices: stage("broken", NOW - 3 * 86400, "Could not reach goldcap.gg",
      "error sending request for url (https://goldcap.gg/v1/addon/region/eu/realm/azjol-nerub-and-the-twisting-nether/prices): operation timed out after 60 seconds"),
    addon: stage("broken", NOW - 3 * 86400, "Could not write price data",
      "could not write the addon's price file: C:\\Program Files (x86)\\World of Warcraft\\_retail_\\Interface\\AddOns\\GoldCap_AppData\\GoldCap_AppData.lua: Access is denied. (os error 5)"),
    ledger: stage("notConnected", NOW - 3 * 86400, "12\u2009345 rows wait for goldcap.gg"),
    games: [
      thunderfury({
        realm: "Classic Beta PvE 2 With A Very Long Server Name Indeed", faction: "Alliance",
        skipped: "Your last scan has no realm name, so it was not sent. Update the GoldCap addon to 0.41.0 or newer, then scan the auction house again.",
        reloadForPrices: true,
        note: "goldcap.gg does not know your realm yet. It will as soon as another player on it scans, or after you play a character the game named the realm for.",
        impact: { at: NOW - 760, sentAt: NOW - 720, updated: 123456, onlyYours: 12345, first: false, realm: "Classic Beta PvE 2 With A Very Long Server Name Indeed", faction: "Alliance" },
        gear: { state: "kept", items: 1234, writtenAt: NOW - 90000, fetchedAt: NOW - 90000 },
      }),
      { folder: "_forever_ptr_", game: "forever", lastScanAt: NOW - 30, gear: { state: "failed", items: null, writtenAt: null, fetchedAt: null } },
    ],
    addons: [
      foreverAddon({ kind: "failed", error: "could not move the new addon in: C:\\Program Files (x86)\\World of Warcraft\\_forever_\\Interface\\AddOns\\GoldCap: Access is denied. (os error 5)" }),
      addon41({ kind: "foreign", installedVersion: "0.38.2", availableVersion: "0.41.0", updatedAt: null, lastChange: null }),
    ],
  },
};

// The quiet /reload line, the gear list goldcap.gg has none of yet, and a list that failed.
FIXTURES["forever: new prices since the last /reload"] = {
  config: { ...forever, retailEnabled: false },
  status: {
    ...tarrenMill,
    retailEnabled: false,
    games: [thunderfury({ reloadForPrices: true, impact: null, gear: { state: "noList", items: null, writtenAt: null, fetchedAt: null } })],
    addons: [foreverAddon({})],
  },
};
FIXTURES["forever: the gear list failed this time"] = {
  config: { ...forever, retailEnabled: false },
  status: {
    ...tarrenMill,
    retailEnabled: false,
    games: [thunderfury({ impact: null, gear: { state: "failed", items: null, writtenAt: null, fetchedAt: null } })],
    addons: [foreverAddon({})],
  },
};

// Every older snapshot predates the addon install and carries none.
for (const f of Object.values(FIXTURES)) f.status.addons ??= [];

// ---- what goldcap.gg says about the account: the way back into the game, the week, the plan ----

const LINKS = {
  ledger: ["Ledger", "ability_racial_packhobgoblin", "Your sales and purchases"],
  auctions: ["My auctions", "inv_hammer_05", "Your lots on all characters"],
  strategies: ["Strategies", "inv_misc_coinbag_special", "Ways to make gold, with measured results"],
  groups: ["Groups", "inv_crate_04", "Your groups and what they earn"],
  farm: ["Farm", "inv_sword_19", "What an hour pays, zone by zone"],
  alerts: ["Alerts", "inv_misc_bell_01", "A message when a price is where you want it"],
};
function links(game, names) {
  return names.map((n) => ({ id: `${game}-${n}`, label: LINKS[n][0], icon: LINKS[n][1], title: LINKS[n][2], url: `https://goldcap.gg/${n}` }));
}
const picture = (file) => `https://render.worldofwarcraft.com/us/icons/56/${file}.jpg`;
const soldItems = [
  { itemId: 4306, name: "Silk Cloth", icon: picture("inv_fabric_silk_01"), quality: 1, quantity: 60, copper: 54000 },
  { itemId: 1210, name: "Shadowgem", icon: picture("inv_misc_gem_bloodstone_02"), quality: 2, quantity: 3, copper: 27000 },
  { itemId: 2949, name: "Mariner Boots", icon: picture("inv_boots_05"), quality: 2, quantity: 1, copper: 48700 },
  { itemId: 2771, name: "Tin Ore", icon: picture("inv_ore_iron_01"), quality: 1, quantity: 24, copper: 31200 },
  { itemId: 10940, name: "Strange Dust", icon: picture("inv_enchant_duststrange"), quality: 1, quantity: 15, copper: 22500 },
  { itemId: 2447, name: "Peacebloom", icon: picture("inv_misc_flower_02"), quality: 1, quantity: 40, copper: 18000 },
];
const proGame = {
  away: {
    since: NOW - 8.2 * 3600, sold: 12, returned: 2, undercut: 3, pro: null,
    detail: {
      copper: 201400,
      characters: [{ name: "Bankalt", sold: 8, copper: 140000 }, { name: "Stormhoof", sold: 4, copper: 61400 }],
      items: soldItems, itemKinds: 8,
    },
  },
  week: { sales: 143, copper: 1486000 }, profitWeek: 611000, up: { lots: 26, copper: 643000 },
  links: links("forever", ["ledger", "auctions", "strategies", "farm", "alerts"]),
};
const freeGame = {
  ...proGame,
  away: {
    ...proGame.away, detail: null,
    pro: { id: "away-pro", text: "Pro names what sold, for how much and on which character.", action: "See Pro", url: "https://goldcap.gg/pricing" },
  },
  profitWeek: null,
};
const planCard = (over) => ({ id: "plan", tone: "offer", title: "", text: "", action: "Keep Pro", url: "https://goldcap.gg/pricing", at: null, ...over });
const proHome = { plan: { tier: "pro", card: null }, games: { forever: proGame } };
const freeHome = {
  plan: { tier: "free", card: planCard({ title: "Your free Pro ended on {day}", text: "Everything you sent is kept. $2.99 for the first month, then $4.99 a month.", action: "Get Pro", at: NOW - 2 * 86400 }) },
  games: { forever: freeGame },
};
const only = (home, over = {}) => ({
  config: { ...forever, retailEnabled: false },
  status: {
    ...tarrenMill, retailEnabled: false, accountPlan: home.plan.tier, home,
    games: [thunderfury(home.plan.tier === "pro" ? {} : { gear: { state: "notPro", items: null, writtenAt: null, fetchedAt: null } })],
    addons: [foreverAddon({})], ...over,
  },
});
FIXTURES["home: Pro, back after a night"] = only(proHome);
FIXTURES["home: free, back after a night"] = only(freeHome);
FIXTURES["home: free days end soon"] = only({ ...proHome, plan: { tier: "pro", card: planCard({ title: "Your free Pro ends in {left}", text: "$2.99 for the first month, then $4.99 a month.", at: NOW + 20 * 3600 }) } });
FIXTURES["home: free days, two left"] = only({ ...proHome, plan: { tier: "pro", card: planCard({ tone: "quiet", title: "Your free Pro: {left} left", text: "It simply ends, and nothing is charged.", action: "", at: NOW + 50 * 3600 }) } });
FIXTURES["home: payment failed"] = only({ ...proHome, plan: { tier: "pro", card: planCard({ tone: "bad", title: "Your last payment did not go through", text: "Pro is still on and the charge will be tried again. Updating the card takes a minute.", action: "Update the card" }) } });
FIXTURES["home: order left half way"] = only({ ...freeHome, plan: { tier: "free", card: planCard({ title: "Your order from {day} is not finished", text: "Nothing was charged. $2.99 for the first month, then $4.99 a month.", action: "Finish it", at: NOW - 86400 }) } });
FIXTURES["home: free, nothing new"] = only({ plan: { tier: "free", card: planCard({ tone: "quiet", title: "Pro shows what every sale made you", text: "$4.99 a month, or $49 a year.", action: "See Pro" }) }, games: { forever: { ...freeGame, away: null } } });
FIXTURES["home: nothing sold while away"] = only({ ...proHome, games: { forever: { ...proGame, away: null, week: { sales: 9, copper: 48200 }, profitWeek: 12100, up: { lots: 4, copper: 31500 } } } });
FIXTURES["home: both games"] = {
  config: { ...forever, realmSlug: "", realmAuto: true },
  status: {
    ...tarrenMill, accountPlan: "pro",
    home: { ...proHome, games: { forever: proGame, retail: { away: null, week: { sales: 31, copper: 4182300000 }, profitWeek: 911200000, up: { lots: 12, copper: 1220000000 }, links: links("retail", ["ledger", "auctions", "groups", "strategies", "alerts"]) } } },
    games: [thunderfury({})], addons: [foreverAddon({}), addon41({})],
  },
};
