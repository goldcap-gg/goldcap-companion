// The only module that touches window.__TAURI__. Everything else imports
// named functions from here, which is also what lets dev.html swap the whole
// backend for fixtures with one assignment.

const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);

export const getConfig = () => invoke("get_config");
export const saveConfig = (config) => invoke("save_config", { config });
export const getStatus = () => invoke("get_status");
export const syncNow = () => invoke("sync_now");
/** The one setup-complete rule, computed in Rust: see config.rs's `is_complete`. */
export const setupComplete = () => invoke("setup_complete");
/** Retail's exact `_retail_` folder: auto-detect and the folder picker. */
export const detectWowPath = () => invoke("detect_wow_path");
export const pickWowPath = () => invoke("pick_wow_path");
/**
 * Retail's path and Forever's own root, found independently (they may sit on different drives),
 * plus whether a Classic Era install was seen under either one.
 */
export const detectInstalls = () => invoke("detect_installs");
/** Forever's own root folder (holds its game folder, e.g. `_forever_`), picked by hand. */
export const pickForeverRoot = () => invoke("pick_forever_root");
/** Which games exist under one already-known root. */
export const detectGames = (root) => invoke("detect_games", { root });
export const detectGame = (wowRetailPath) => invoke("detect_game", { wowRetailPath });
/** The Retail region from the game's own files, or null when the player has to pick it. */
export const detectRegion = (wowRetailPath) => invoke("detect_region", { wowRetailPath });
export const resolveRealm = (region, name) => invoke("resolve_realm", { region, name });
/** Every realm in a region, so the settings screen can offer the list. */
export const listRegionRealms = (region) => invoke("list_region_realms", { region });
export const pairWithCode = (code) => invoke("pair_with_code", { code });
export const unpair = () => invoke("unpair");
export const openAccountPage = () => invoke("open_account_page");
/** The Blue and purple gear list on goldcap.gg for a region ("eu", "us", ...), in the browser. */
export const openForeverList = (region) => invoke("open_forever_list", { region });
/** A link goldcap.gg sent with the player's own numbers (`s.home`), by its id, in the browser. */
export const openHomeLink = (id) => invoke("open_home_link", { id });
/** The update waiting to be applied, or null. See lib/updateBanner.js. */
export const updateReady = () => invoke("update_ready");
export const installUpdate = () => invoke("install_update");
/** Check right now; the update that is waiting, or null when up to date. */
export const checkForUpdates = () => invoke("check_for_updates");
/** Install or update the GoldCap addon now; the line for each game install. */
export const addonCheckNow = () => invoke("addon_check_now");
/** Hand the addon in one AddOns folder (a line's `dir`) over to the Companion. */
export const addonTakeOver = (dir) => invoke("addon_take_over", { dir });
