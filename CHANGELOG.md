# GoldCap Companion

Release notes for the desktop companion. Written for the person running it,
not for the repository: what changed on screen, and what it means for your
data.

## 1.37.0 (unreleased)

- WoW: Forever: if you play on more than one auction house, Horde and Alliance for example, the Companion now brings the prices of up to three of them: the ones you scanned in the last two weeks. Change character and its prices are there as you log in. It needs addon 0.71.0 or newer.

## 1.36.1 (2026-12-31)

- WoW: Forever: with more than one copy of the game on your computer, the Companion now finds the one you play, not the first one it comes across. A second copy is common on a Steam Deck.
- On Linux and Steam Deck the Companion also looks for the game in Steam libraries on an SD card or another drive, and in Heroic.
- WoW: Forever: when the game is not in the folder the Companion was given, or GoldCap has saved nothing there yet, the window now shows that folder and has a button to find the right one. Before, it said "Waiting for your first scan" for as long as it ran.
- WoW: Forever: the card is there before the first scan too, with what to do next: open the auction house, then type /reload.
- Picking a folder with only Retail in it as your WoW: Forever folder now tells you the game is not there.

## 1.36.0 (2026-12-27)

- WoW: Forever: your farm sessions now go up with your mining and herbalism skill, so Where to farm on goldcap.gg can tell the ore and herbs you can gather from the ones you cannot yet. It needs addon 0.68.0 or newer.

## 1.35.0 (2026-12-26)

- The window now shows your own auction house, in WoW: Forever and Retail: what sold, what came back and what was undercut while you were away, your week in gold and the lots you have up, with buttons to your Ledger, My auctions and the pages that go with them. It needs a paired account.
- With Pro it also names what sold, for how much and on which character, and shows the week's profit.
- It says when your free Pro is about to end, when a payment did not go through, and when an order on goldcap.gg was left half way.
- WoW: Forever: scan at a Blackwater auctioneer and, after your /reload, other players get those prices on their BLACKWATER board, with the matching addon release. Your goldcap.gg account needs Battle.net linked for that, and the /reload has to come soon after the scan: old prices are not shared.

## 1.34.0 (2026-12-24)

- WoW: Forever: on busy auction houses the addon's prices had almost outgrown what it can read, and the week chart was the first thing to be left out. With the matching addon release (0.66.0) the same prices take a third less space, so everything fits. Older addons keep getting them as before.

## 1.33.0 (2026-12-13)

- WoW: Forever: once paired, the Companion also shares the names of what you looted, so goldcap.gg can name the creatures in its drop rates. Nothing goes while loot counting is off in the addon.
- WoW: Forever: your farms go along too, with no character or realm name. See what each one made an hour on goldcap.gg, Where to farm > My farms, right after you log out or type /reload. The addon's Settings > LOOT turns it off.

## 1.32.1 (2026-12-12)

- On Linux the Companion no longer syncs again every few seconds for as long as it runs. It syncs when the game saves your data and on its usual schedule, as on Windows and Mac.

## 1.32.0 (2026-12-10)

- Paired with a goldcap.gg account that has Pro, the Companion now shows a PRO badge next to its name, and Settings says it is paired with your Pro account.

## 1.31.0 (2026-12-09)

- With the Companion on two computers, the GoldCap addon now knows what items bought on the other computer cost, once it has the matching addon release.

## 1.30.0 (2026-12-07)

- With two WoW accounts on this computer, the cost of items you mail from one to the other now follows the items in the GoldCap addon, once both have the matching addon release (0.51.0).

## 1.29.0 (2026-12-07)

- WoW: Forever: once paired, the Companion shares the loot counts the GoldCap addon keeps (what dropped from which creature, herb, vein or chest, and in which zone, with no character or realm name), so goldcap.gg can show drop rates. In game, /gc loot off stops the counting and /gc loot clear removes the counts kept on this computer.

## 1.28.2 (2026-12-06)

- The data GoldCap reads loads again on patch 12.1.7 without ticking "Load out of date AddOns".

## 1.28.1 (2026-11-30)

- WoW: Forever: the Blue and purple gear line is gone from the window while that strategy is
  paused on goldcap.gg. It comes back with the strategy.

## 1.28.0 (2026-11-30)

- WoW: Forever: paired with a Pro account, the Companion now brings goldcap.gg's Blue and
  purple gear list for your auction house into the GoldCap addon, next to every player's
  prices. Needs the matching addon release. Without Pro nothing changes.
- A new look: the Companion window now looks like the game, with stone frames, gold
  lettering, a portrait for each game and the game's own item icons. Long names and
  messages wrap instead of being cut off.
- WoW: Forever: the window names your auction house as goldcap.gg does, by region, server type
  and faction, for example "EU · Normal · Horde", instead of the game's technical realm name.
- WoW: Forever: with Pro, the status window says how many pieces of Blue and purple gear
  went into the addon and when. Without Pro it links to the list on goldcap.gg.
- When goldcap.gg no longer accepts your pairing, the window says "Pairing refused" and
  offers "Pair again", and Settings no longer says you are paired. Pairing again counts
  at once.
- When goldcap.gg can't be reached, the window says so and when it tries again. Your
  sales wait on this computer and go up later, instead of showing as refused.
- Retail: when no realm or no game folder is set, the window says which one is missing
  and where to set it. Your realm shows by its name, as the game writes it.
- The reminder to type /reload shows only when the addon holds prices the game has not
  loaded yet.
- The tray menu's status line covers WoW: Forever too and says when the Companion last
  synced.

## 1.27.0 (2026-11-26)

- Retail: the Companion no longer assumes EU. It takes your region from the game's own
  settings, and when those do not say, from the realm you played last. If that realm
  name exists in more than one region, setup asks you instead of guessing. Korean and
  Taiwanese realms are told apart by the realm.
- Retail: if the Companion is set to one region but your game files point at another,
  the status window says so, with a "Switch to" button. Nothing changes until you
  press it.
- WoW: Forever: every player's prices now come back without pairing, after your first
  auction house scan. Pairing also shares your own scans with goldcap.gg. Until
  goldcap.gg knows your auction house, nothing changes.

## 1.26.0 (2026-11-25)

- WoW: Forever: goldcap.gg now learns where your own auctions stand in line from what the addon saw on the auction house: behind cheaper listings, tied with others at your price, or first in line. Needs the matching addon release.

## 1.25.0 (2026-11-25)

- The Companion now sends goldcap.gg what your characters hold, so stock you no
  longer have leaves your ledger by itself. Needs the matching addon release;
  an older addon sends nothing new.

## 1.24.0 (2026-11-23)

- WoW: Forever: your own auctions now go up to goldcap.gg, for My auctions on the site and its alerts when one is undercut, sold or expired. They are sent after you log out or type /reload, when the game saves them.
- Notifications from goldcap.gg now show on your desktop while the Companion is paired. Only the ones that arrive after this update are shown, none from before. During your quiet hours they come without a sound, and on Windows a click on one opens its page on goldcap.gg.

## 1.23.2 (2026-11-22)

- WoW: Forever: a scan that goldcap.gg is still matching to your market is shown as "Scan accepted, waiting to be matched to your market" instead of nothing. It is counted as soon as it is matched; you don't need to do anything.

## 1.23.1 (2026-11-22)

- After your computer wakes from sleep the Companion syncs again within a few seconds, instead
  of waiting out the rest of the interval. If a sync fails because goldcap.gg can't be reached,
  it tries again after a minute, then two, then five, instead of waiting for the next full
  interval. The same goes when only the region-wide prices failed to download.
- The Status window says "Syncing soon" when a sync is about to start, instead of "Next sync in due".

## 1.23.0 (2026-11-22)

- WoW: Forever: since game version 1.60.1.71037 the game no longer tells the addon your realm name. With GoldCap addon 0.31.2 or newer your scans are sent anyway: the addon notes which game server you scanned on, and goldcap.gg files the scan under the realm it knows for that server. The Status window shows that realm's name.
- If goldcap.gg does not know your realm yet, the Status window says so: it learns it as soon as another player on your realm scans, or after you play a character the game named the realm for. A scan goldcap.gg turns down for any other reason is shown on the card too.
- When your last scan cannot be sent at all, the Status window says why and what to do, instead of waiting for a first scan forever. A scan with neither a realm nor a server (an addon older than 0.31.2) is never filed under a guessed realm: update the GoldCap addon.
- The Companion's log names the reason once per scan, and every scan goldcap.gg turned down, so a support request can point straight at it.

## 1.22.0 (2026-11-16)

- WoW: Forever: sends what the profession trainers you talk to teach and what the merchants you open sell (ids, prices, the npc's name and zone), so recipe pages on goldcap.gg can say where a recipe is learned or bought.

## 1.21.1 (2026-11-08)

- WoW: Forever: if the Companion is not paired with your goldcap.gg account, the Status window now says so, instead of waiting for a scan that would never be sent. It tells you how to get a pairing code and has a Pair button. A scan you already made goes up at the next sync once you pair.
- WoW: Forever: first-time setup now always ends with pairing, since WoW: Forever gets no prices without it, and the Pair button opens Settings right on the code field.
- Once paired, until your first scan reaches goldcap.gg, the WoW: Forever card says the one thing left to do: open the auction house in game, then type /reload.

## 1.21.0 (2026-11-06)

- Sends your WoW: Forever trades and gold to goldcap.gg for the new WoW: Forever ledger.

## 1.20.1 (2026-11-04)

- WoW: Forever: the Companion now finds the game folder Battle.net installs for the launch on its own, even before you have played there, and puts the GoldCap addon into it. Ticking WoW: Forever in Settings finds it the same way, and choosing the `_forever_` folder itself in the folder picker now works too.
- The first time you log out of WoW: Forever, the Companion picks the game up within a minute, without a restart.

## 1.20.0 (2026-10-30)

- The Companion can now put the GoldCap addon into your game for you. If there is no GoldCap addon in your AddOns folder, it installs it, and it keeps that copy up to date. It only does this while World of Warcraft is closed.
- If CurseForge, Wago or another app already looks after your GoldCap addon, or you put it in by hand, the Companion leaves it alone and the Status window says so, with the newest version when yours is older. A button there lets you hand it over to the Companion.
- Settings has a checkbox, Install and update the GoldCap addon, on by default.
- Groups you follow on goldcap.gg now reach the GoldCap addon: their deal prices for DEALS and their selling rules for SELL.

## 1.19.1 (2026-10-13)

- On Linux the Companion also finds World of Warcraft in the Steam that Ubuntu's App Center
  installs (the Snap), when Battle.net runs there as a non-Steam game.

## 1.19.0 (2026-10-12)

- The Companion now runs on Linux, as an AppImage. It finds World of Warcraft in the Wine
  prefixes that Lutris, Steam (Proton), Bottles, Faugus or plain Wine keep; if yours is somewhere
  else, pick the folder in Settings. Opening it a second time brings up the running one's window.
- In the setup window each game's checkbox and folder line up on the left again, and the game
  folder is shown in full there and in Settings instead of cut short in the middle. Ticking a game
  whose folder wasn't found asks you for the folder instead of doing nothing.
- Checkboxes, dropdowns and links in the Companion's windows now look the same on every system,
  in GoldCap's own colours, instead of each system drawing its own.
- With the realm set to Auto, prices follow the realm you actually played last. Before, they
  could stay on the realm where you last created a character.

## 1.18.0 (2026-10-09)

- On Windows the Companion now downloads as an .msi installer. It installs into Program Files,
  so Windows asks for administrator rights while it installs and when you accept an update. If
  you already have the Companion, keep it: it goes on updating itself as before.
- The download's file name now says which version it is.
- Opening the Companion on Windows while it is already running brings up its window instead of
  starting a second one.

## 1.17.0 (2026-10-02)

- WoW: Forever: your BUY lists from goldcap.gg now reach the addon in your Forever install too,
  priced from the auction house you scan, and what you buy through the BUY tab there goes back to
  goldcap.gg, so the list's page shows how far you are. Needs the matching addon release.
- A line that a profession route crafts along the way reaches the addon as one to craft, not to
  buy, and a cap you set on a line on goldcap.gg reaches the addon as that line's cap.

## 1.16.0 (2026-09-29)

- WoW: Forever: after a scan is sent, the Forever card on the Status screen
  shows how many prices it updated on your auction house, and how many of
  them nobody else had in the last 24 hours. The first scan on an auction
  house nobody had scanned yet says you opened it.

## 1.15.0 (2026-09-29)

- First run now asks which WoW you play. A WoW: Forever player can finish
  setup and start syncing without ever pointing the Companion at a retail
  install — no realm, no retail folder, nothing to skip.
- Settings has a "Games" section to turn Retail or WoW: Forever on or off at
  any time, with its own folder and its own "Change…" for each — Retail and
  WoW: Forever no longer have to share one folder, so they work correctly
  even installed on two different drives.
- Setup now also looks where Battle.net says WoW is installed, so it finds
  WoW on another drive or in a folder of your own choosing.
- The Status screen shows a card per game you have turned on — a Forever
  card with your last scan and the crowd prices that came back, a Retail
  card with today's three stages — instead of one fixed layout for everyone.
- When goldcap.gg answers slowly, prices still come through: the Companion
  now waits longer for a realm's prices and tries again a couple of times
  before giving up.
- When prices cannot be fetched, the Status screen now says why: the site
  took too long to answer, or your computer could not connect to it.

## 1.14.0 (2026-09-28)

- WoW: Forever: the Companion now finds your Forever install next to retail.
  After each /reload it sends your Forever auction house scan to goldcap.gg,
  and it brings back the Forever prices every player's scans add up to, so the
  addon's tooltips and Deals board use them. Pair the Companion to share your
  scans; prices count in public only from accounts with Battle.net linked on
  goldcap.gg. Needs the matching addon release.
- The Status screen lists the game folders the Companion found and, for
  WoW: Forever, when your last scan was sent and how many prices came back.

## 1.13.0 (2026-09-24)

- The Companion now hands the addon the prices of your alert groups — every
  item with a price you set, or a target the site computed — so the in-game
  sniper can watch them live at the auction house. When an alert fires on
  gear you gave a minimum item level, its line in the BUY tab shows that item
  level too. Needs the matching addon release; older addons ignore the extra
  data.
- The Companion now also brings the prices of every commodity in your region,
  and how well each one sells, not just the few hundred busiest, so the addon's
  tooltips and sniper cover the whole market. The Status screen says how many
  items that was and how fresh they are. Needs the matching addon release;
  older addons ignore it.

## 1.12.0 (2026-09-20)

- **You decide when the Companion looks for updates.** Settings has a new
  "Check for updates automatically" box. Untick it and the Companion never
  checks for or downloads a new version on its own; the "Check for updates"
  button under it does that when you ask. It stays on unless you change it.
  On Windows an update has always waited for your click before installing —
  that part is unchanged.

## 1.11.0 (2026-09-16)

- **Shopping lists now carry what it would cost to craft an item.** When
  goldcap.gg knows a recipe for something on your list, the Companion brings
  its reagents and their prices along too, so the BUY tab can say whether
  crafting it beats buying it — and turn the line into its reagents when it
  does. Needs addon 0.12.0.
- **Alerts and lists shared with you reach the game as well.** The items your
  price alerts are firing on right now arrive as a shopping run of their own,
  each carrying the price ceiling it was set at and the realm it was seen on.
  A list someone shared with you arrives as a shopping run too.

- **Shopping lists arrive with prices.** A list from goldcap.gg now brings the
  site's price for each item along with it, so the addon's BUY tab knows what
  something usually costs — and what a vendor charges for it — even for items
  your price import has never carried. Needs addon 0.11.0.
- **What you buy from a list reaches your ledger on goldcap.gg.** Purchases made
  in the BUY tab now upload with the list they came from, so the site can total
  what a shopping run actually cost you.

- **Your saved lists reach the addon.** Lists with quantities saved on goldcap.gg
  (a profession's shopping list, for one) show up in the addon's BUY tab next
  time you log in or `/reload`. Needs addon 0.10.0.

## 1.8.0 (2026-09-08)

- **Sends goldcap.gg your posted and cancelled auctions.** With addon 0.8.0, the game
  remembers every lot your Auction House tab has seen, and the Companion uploads it on the
  regular sync tick — the same way ledger sales already sync. Powers the new My auctions page
  on the site. Nothing new to set up.

## 1.7.2 (2026-08-29)

- **The update banner no longer pushes the Sync now button off the bottom of
  the window.** When an update was ready, the "Sync now" button could end up
  half cut off below the edge of the window.
- **Sends the site the names of items it could not name.** With addon 0.6.2,
  the game resolves a short list of hotfix-only items (Tuskarr Jerky and about
  a hundred more) and the Companion passes those names to goldcap.gg on its
  next sync, so they show up in search there. Nothing new to set up.

## 1.7.1 (2026-08-28)

- **Written release notes start here.** Every version up to this one shipped
  without them. The companion kept working the way it always has — it watches
  your WoW folder, uploads what the addon recorded, and writes the market
  snapshot back so the addon has fresh prices — and from here on, each release
  says what changed in it.
