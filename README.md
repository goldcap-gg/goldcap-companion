# GoldCap Companion

A small tray app for Windows, macOS and Linux that keeps the [GoldCap](https://github.com/goldcap-gg/goldcap-addon)
addon's auction-house prices fresh, and — if you pair it with your account —
carries your own sales into your profit ledger on [goldcap.gg](https://goldcap.gg).

This repository is the app itself: the source the published installers are built
from, and the workflow that builds them. It is here so you can read what you are
about to run instead of taking our word for it.

**You do not need this app.** The addon works on its own — prices ship inside it
and refresh with every addon release. The companion only makes them hourly
instead of per-release. If you would rather not run an installer, install the
addon and stop there.

Download: **[goldcap.gg/downloads](https://goldcap.gg/downloads)**

## What it does

Every 30 minutes, or when you press "Sync now":

1. Fetches a price string for your realm from the public API.
2. Writes it into `Interface/AddOns/GoldCap_AppData/AppData.lua`. The addon picks
   it up on your next login or `/reload`.
3. If you paired it with a code from your account page, it also reads the GoldCap
   addon's own saved data and sends your sales, your listings and the prices you
   saw to your ledger.

Its window shows those three stages separately, so you can see which one works
and which does not.

## Everything it talks to

The complete list. Every address is ours, and nothing else is contacted.

| Request | What for |
| --- | --- |
| `GET api.goldcap.gg/v1/addon/import-string` | the price string for your realm |
| `GET api.goldcap.gg/v1/addon/region-data` | region-wide market facts for every commodity, written beside the price string |
| `GET api.goldcap.gg/v1/addon/realms`, `/v1/addon/resolve-realm` | realm names, and which region the realm you played last is on when your game's `Config.wtf` does not say |
| `GET api.goldcap.gg/v1/addon/forever-market` | WoW: Forever only, while no scan of yours has gone up: which auction house your newest scan is from (region, server number, realm and faction from that scan, nothing else), so every player's prices come back without pairing |
| `GET api.goldcap.gg/v1/forever/addon-data` | WoW: Forever only: every player's prices for your auction house |
| `POST /v1/forever/scans` | WoW: Forever only: your auction house scan (realm, faction, game build and the price of each item, no names) |
| `POST /v1/forever/blackwater-scans` | WoW: Forever only: your scan of Blackwater, the neutral auction house (the same as above: region, realm, faction, game build and the price of each item, no names), so every player's BLACKWATER board has fresher prices |
| `POST /v1/forever/run-purchases` | WoW: Forever only: what you bought in the addon's BUY tab from a list made on goldcap.gg (item, amount, price, time, character), so the list on the site shows what is done |
| `POST /v1/forever/ledger/upload` | WoW: Forever only: your trades and gold readings, for the ledger on goldcap.gg |
| `POST /v1/forever/sources` | WoW: Forever only: the trainers and merchants you opened (npc id, name, zone, your game language, and what they teach or sell with prices); nothing about your character |
| `POST /v1/forever/loot` | WoW: Forever only: what the GoldCap addon counted about your loot. For each creature, herb, vein or chest and the zone it was in: how often you looted it, the copper and the items it gave, and the lowest and highest level you were when you did. With it go a random id the addon drew for your game install, your region and the game build. No character or realm name |
| `POST /v1/forever/loot-names` | WoW: Forever only, with the loot counts: the names of the creatures, herbs, veins and chests you looted, in your game language, and the dungeon each was looted in, so the site can name them. Nothing about your character. Not sent while `/gc loot off` is on |
| `POST /v1/forever/farm-sessions` | WoW: Forever only: your farm sessions (when, how long, how many loots, the copper and items they gave, the zones and dungeon, the spots on the zone's map where you looted what, your level and class, your mining and herbalism skill, your party size), under the random id the addon drew for your game install. No character or realm name. The addon says so in chat before the first one goes; turn it off in its Settings > LOOT or with `/gc loot off`, and none is read |
| `POST /v1/forever/owned-lots` | WoW: Forever only: your own auctions (auction id, item, amount, price, character, when it was seen, when it ends or was cancelled), so the site can show them to you and tell you what sold and what came back while you were away |
| `POST api.goldcap.gg/v1/companion/claim` | trades your pairing code for a token |
| `POST /v1/ledger/upload`, `/v1/live-observations`, `/v1/owned-lots`, `/v1/addon/item-names` | your own rows, from the addon's saved data |
| `POST /v1/ledger/holdings`, `/v1/forever/ledger/holdings` | what your characters hold (item and amount per character and place: bags, bank, warband, mail, auctions, guild bank, and when each was read) and the items you mailed between characters, so stock you no longer have leaves your ledger |
| `GET /v1/lists/companion`, `/v1/ledger/summary/companion` | what the window shows you |
| `GET /v1/companion/notifications` | while paired, once a minute: the notifications goldcap.gg has for you, shown on your desktop |
| `GET /v1/companion/home` | while paired, and only with the window open: your week, the lots you have up, what happened to them while you were away and your plan, for the window to show |
| `GET /v1/companion/forever-gear` | WoW: Forever only, while paired and after every player's prices came back: goldcap.gg's Blue and purple gear list for your auction house, for the GoldCap addon. Only a Pro account gets one |
| `GET goldcap.gg/downloads/updater.json` | checking for a new version, every four hours — unless you turn that off in Settings and check with the button instead |
| `GET goldcap.gg/downloads/addon/addon.json`, `addon.json.sig` | which GoldCap addon release is the newest, at start and every four hours, whoever looks after your copy and even before a game folder is set up; every two minutes while an update waits for the game to close or after one failed, then less often while it keeps failing. None of the addon requests are made while "Install and update the GoldCap addon" is off in Settings |
| `GET goldcap.gg/downloads/addon/GoldCap-addon-v<version>.zip` | the GoldCap addon itself, only when an AddOns folder has none, has an older copy the Companion installed, or has one you handed over |

Every `POST` in that list is refused by the app itself until you pair it, so an
unpaired companion only ever reads. There is no usage tracking of any kind. The
only address it can open in your browser is `goldcap.gg`, and that limit is
enforced by the app's own permissions file rather than by good intentions. A
page opened from the window says in its address that it was opened from here
(`utm_source=companion`).

On disk it writes three things: the price file in your `AddOns` folder, the
`GoldCap` addon folder next to it (only where there is none, where the Companion
put it or where you handed it over, and only while the game is closed), and its own
settings and log in your user profile. A `GoldCap` folder that CurseForge, Wago,
another app or you yourself put there is left alone unless you press "Let the
Companion update it". It reads the GoldCap addon's saved variables. It never
reads or changes the game's memory. To tell whether the game is open before it
changes the addon, it lists the programs running (`tasklist` on Windows, `ps` on
macOS and Linux), and on Windows it also asks Windows where each running program
was started from, the path Task Manager shows: a program started from the game
folder counts as the game, whatever its name. It opens no game file to find out.

On Windows the installer is an `.msi`. It installs the app into Program Files, so
Windows asks for administrator rights once while it installs, and again when you
accept an update. A copy installed from the older `-setup.exe` installer keeps
updating from that installer, for your user only, and needs no reinstall.

On Linux the download is an `.AppImage` from the
[latest release](https://github.com/goldcap-gg/goldcap-companion/releases/latest):
make it executable (`chmod +x`) and run it, there is nothing to install. It looks
for World of Warcraft inside the Wine prefixes that Lutris (`~/Games`), Steam
(Proton, also as a Flatpak or Snap, in every library it has), Heroic, Bottles,
Faugus and plain Wine (`$WINEPREFIX`, `~/.wine`) keep, where
Battle.net says it installed the game or in its default Program Files folder. If
yours is somewhere else, pick the folder in Settings. The tray icon needs a desktop
that shows tray icons; on GNOME that is the AppIndicator extension. If the file
does not start and the error mentions FUSE, install `libfuse2` (`libfuse2t64` on
Ubuntu 24.04 and later).

**WoW: Forever.** If you also play WoW: Forever, the Companion finds that install next to retail. After your first auction house scan there it writes every player's Forever prices into the Forever install's `GoldCap_AppData`, paired or not: unpaired, it asks goldcap.gg which auction house that scan is from, sending only the scan's region, server number, realm and faction, never its prices. Once paired, after each /reload it also sends your Forever auction house scan to goldcap.gg, and what you bought in the BUY tab from a list made on goldcap.gg, so that list shows what is done; never the rest of your ledger. It tells the two games apart by what the addon writes into its own save file, not by folder names. Retail works exactly as before.

## Checking the file you downloaded

1. **Compare the hash.** Each release's SHA-256 is published at
   [goldcap.gg/downloads](https://goldcap.gg/downloads) under "Checksums", written
   by the build itself. Until that page lists the Linux file, its SHA-256 is the one
   GitHub shows next to it on the
   [release page](https://github.com/goldcap-gg/goldcap-companion/releases/latest).
   The file name carries the version, for example on
   Windows: `Get-FileHash .\GoldCap-Companion_1.19.0_x64.msi`.
   On macOS: `shasum -a 256 GoldCap-Companion_1.19.0_universal.dmg`.
   On Linux: `sha256sum GoldCap-Companion_1.19.0_amd64.AppImage`.
2. **Or have it scanned.** Upload the file itself to
   [virustotal.com](https://www.virustotal.com) under File, or search there for
   its SHA-256. The URL tab only checks the address against blocklists, not the
   file. Unsigned installers can collect a generic machine-learning hit or two;
   that is the missing signature, not a finding about behaviour.
3. **Or build your own** and trust none of the above. With a Rust toolchain
   installed (on Linux, plus the system libraries from Tauri's
   [prerequisites](https://v2.tauri.app/start/prerequisites/#linux)):

   ```bash
   cargo install tauri-cli --version "^2"
   cargo tauri build
   ```

Windows says "unknown publisher" because the installer is not code-signed yet —
a certificate we have not bought, not something about the build. Updates, on the
other hand, are signed: the app verifies a signature against the key built into
it and refuses anything that does not match.

## Licence

Source-available: read it, audit it, build it for yourself. Redistributing it, or
reusing the code elsewhere, needs permission — see [LICENSE](LICENSE).

## Questions, bugs and ideas

Open an issue here, or post on the [GoldCap Discord](https://goldcap.gg/discord):
**#help** for questions, **#bug-reports** when something is broken,
**#feature-requests** for what you would like it to do. Both places are read.
For anything you would rather not post in public: support@goldcap.gg.
