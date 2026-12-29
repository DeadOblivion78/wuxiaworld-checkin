# Wuxiaworld Check-In

A small tray app (Windows system tray, macOS menu bar) that does the daily
Wuxiaworld check-in and the "read 2 / 5 / 10 new chapters" missions in the
background, then redeems the mission keys. **It never spends keys
on its own, and never spends karma.**

Click the tray icon for the popup: today's check-in, mission progress, your key
balance, and your stories, each with the next chapter, whether you own it, and
a live countdown to its next free chapter.

Right-click the tray icon for the same view as a menu, with Open and Quit at
the bottom. It is prepared as your pointer reaches the icon and kept hidden
between uses, so it appears instantly. After 5 idle minutes it is released to
keep the app light.

## Install

Download the latest installer from
[the downloads page](https://github.com/DeadOblivion78/wuxiaworld-checkin-releases/releases/latest)
(or this repo's Releases):

- **Windows:** run the `.exe` (or `.msi`) installer. Windows 10/11 already
  include the WebView2 runtime it uses for signing in.
- **macOS (Apple Silicon: M1 or newer):** open the `.dmg` and drag the app to
  Applications. Apple hasn't checked the app, so the first time macOS refuses
  to open it: click **Done**, then **System Settings → Privacy & Security →
  Open Anyway**. Or run
  `xattr -dr com.apple.quarantine "/Applications/Wuxiaworld Check-In.app"`.

## First run

1. The popup opens. Click **Sign in** and log in to Wuxiaworld in the window
   that appears, the same way you do in your browser. It closes on its own once
   you're signed in. If your account uses an authenticator app, enter the code
   there as usual; the window waits for you. Your password goes to Wuxiaworld
   only; the app keeps the site's session cookie in its own private browser
   storage, like a browser does, so you rarely need to sign in again.
2. Add stories: paste a novel link (for example
   `https://www.wuxiaworld.com/novel/overgeared`) or slug, or use **Import from
   bookmarks** and switch on the ones you want. Stories are read top to bottom;
   use ↑ to reorder. Click the **star** on a novel to make it a favorite:
   favorites are read first, and Shuffle only mixes the rest. Only a novel
   with a free chapter left over from last time goes before them.
   - By default a story starts at its **Continue Reading** chapter. To pick
     the chapter yourself, paste a chapter link (for example
     `https://www.wuxiaworld.com/novel/overgeared/og-chapter-21`) into the add
     box, or click the ✎ next to the story's chapter and paste one there.
     **Use Continue Reading** switches back.
   - Click the chapter to open it in your browser, or the novel's title to
     open the novel's main page.
   - With many novels, the big window shows about 10 at a time and scrolls.
     **Search your novels** (Ctrl+F) finds one by title, **Show** filters the
     list (free chapter ready, has gaps, chapter count and more) and **Sort
     by** orders it. These only change what you see: runs keep the reading
     order, and ↑ works while the list is sorted by Reading order.
3. Click **Run now** to read chapters for the day's missions. **Read up to
   2 / 5 / 10** beside it sets where the run stops, and the line next to it
   estimates what a run can read, such as "10 of 10 possible: 10 free
   unlocks". If you stop at 5, pick 10 later and it reads
   only the other 5. Reading never
   starts on its own. The daily check-in, redeeming finished missions and
   keeping the list fresh do, on the interval you set (seconds, minutes or
   hours).

## Sync between computers

**Settings → Sync → Connect Dropbox** keeps your novels and reading settings
the same on all your computers. Approve it once on each, in your browser; the
Dropbox app isn't needed. This app sees only its own folder in your Dropbox.

- **Syncs:** the novel list and its order, favorites, on/off, Fill gaps and
  Refresh ticks per novel, start chapters you picked yourself, Check every,
  Read up to, seconds on each chapter, Shuffle, Fill gaps, the check after the
  reset and your key goal.
- **Stays on each computer:** your Wuxiaworld login and saved password, app
  style, window, start and notification settings, updates, Activity, and what
  the site knows (countdowns, missions, keys).
- The first time, both lists are put together and nothing is removed. After
  that the newest change wins, one setting at a time, so a computer that was
  offline can't undo newer changes, and a removed novel stays removed.
- Changes go up a few seconds after you make them. Other computers look every
  5 minutes, when you open the app, and with **Sync now**. During a run or
  refresh it waits. Syncing never starts a run.

Each computer writes only its own file, `device-….json`
(`src-tauri/src/sync.rs`). The Dropbox sign-in is kept in the system keychain.

## What a run does

1. Opens wuxiaworld.com signed in (this is what grants the daily check-in) and
   confirms the Check-In line on the Daily Rewards page.
2. Redeems any finished missions.
3. For each switched-on story, starting at its **Continue Reading** chapter,
   reads chapters in order (scrolling through each for a few seconds) until
   today's count is at the number you picked (2, 5 or 10):
   - a locked chapter is opened with the story's **free chapter timer** only
     when the timer says a free chapter is ready. Only these count toward the
     missions;
   - chapters that are already open (owned, or free for everyone) don't count,
     so they are read only on the way to a locked one that can be opened now;
   - otherwise the story stops there and the popup shows when its next free
     chapter is due.
   Once a run opens a novel, it uses **all the free chapters** that novel has
   ready, because the site starts the next countdown only when none is left.
   Novels already partly used go first. For the rest, the run picks novels in
   reading order whose free chapters add up to the goal exactly, skipping one
   that doesn't fit. When no mix fits, it goes past the goal by as little as
   possible (11 instead of 10, for example). It never starts another novel once
   the goal is reached.
4. Redeems the 2, 5 and 10 chapter missions it finished.

### Fill the gaps

When a novel's chapter grid shows **gaps** (locked chapters with owned
chapters after them), the free chapters go there instead: the app opens the
**oldest locked chapter** straight from the grid, uses the novel's free
unlock on it, reads it, and re-reads only that chapter's group to confirm it
now shows Owned. Then it moves to the next oldest gap until the novel's free
chapters are used up. Only chapters it unlocks this way
count; owned chapters between the gaps aren't opened. Once a novel has no
gaps left it goes back to reading on from where you are.

- On by default for novels with gaps, with a switch on each novel's row and in
  its chapter grid, and one in Settings for everything.
- If an unlock can't be confirmed in the grid, the app stops on that novel
  (no retry loop) and says why on its row. Switch it back on to try again.
- When every chapter of a novel is owned, its row says **Complete** with
  **Replace** (paste the novel that takes its place) and **Remove**. The app
  never picks a new novel on its own.
- Same safety rules as below: the free timer only, never keys or karma.

### Unlocking chapters with keys

In a novel's chapter grid, locked chapters are in chains. Click one and choose
how many to unlock from there: it counts locked chapters only, in story order,
and shows the cost and what you'd have left. Nothing is spent until you click
**Unlock**.

- They're unlocked one at a time, and your key count is read again after each.
  **Stop** ends it after the chapter being unlocked.
- If one doesn't open, it stops there. An unlock whose answer got lost is looked
  up in the chapter list, never sent twice.
- If more than one key goes for a chapter, or any karma, automation halts.
- There's no limit and no reserve: you can spend every key you have.
- Activity lists what was unlocked and how many keys it took.

The tray icon shows the day at a glance:

- a **diamond inside the key's ring** for the daily check-in: green once
  today's check-in is done, grey when it isn't (or isn't known yet);
- a **red diamond** (top right) once the daily reset passes, so the new day is easy
  to spot. It clears as soon as you open the app (the popup, the window or the
  right-click list);
- **three small dots** along the bottom for the 2, 5 and 10 chapter missions:
  green when done, grey when not.

The check-in and the missions all go grey at the reset.

Two rough forecasts, both on the wide window (a novel's estimate is also in
its chapter grid, and the key goal is in the popup):

- **Finish estimate:** each novel shows the earliest it could be fully
  unlocked, from its locked chapters and its free chapters per countdown, with
  one run a day. All novels share the daily reads, so the line above the list
  gives an estimate for the whole list. New chapters push both back.
- **Key goal:** set how many keys you want to hold in the Keys tile. The date
  comes from your daily average over up to 30 full days. The app keeps daily
  key totals for a year.

The app's main card also shows the rewards page's **My Cultivation Keys**
box: the streak tier (e.g. Immersed Reader), its progress (8/28 days) and the
next streak rewards (Day 8 to 12, with the bonus day). In the wide window its
**Daily rewards** link opens that page in your browser. In the Window style
the app remembers its size and place (and whether it was maximized).

If a run can't finish (not enough free chapters yet), click **Run now** again
once more are ready. A new day starts at the site's reset
(the "Resets in" timer, 00:00 UTC).

## Never spending keys on its own, or karma

Keys are only ever spent by the **Unlock** button in the chapter grid
(`src-tauri/src/direct/spend.rs`), on the chapters you chose there. Check-ins,
refreshes, runs and gap filling never spend one, and nothing spends karma.

The reader is an ordinary browser window, so the app adds layers of protection
in every Wuxiaworld page it opens (`src-tauri/src/page.js` and
`src-tauri/src/automation.rs`):

- Every purchase/karma/auto-unlock request the page tries to send is refused,
  and every unlock request is refused unless that one page load was opened for
  a free timed chapter.
- Clicks on "Unlock with", "Buy and read", "Enable Auto Unlock" and similar are
  swallowed, whoever makes them.
- A locked chapter is only opened for its free chapter when the novel's timer
  says one is ready, the chapter page shows no countdown, and Auto Unlock is
  off for that novel (if it's on, the story only reads chapters you already
  own and says so in the popup).
- An armed page load may send at most two unlock requests, and an unlock
  request that names a key, voucher or karma as payment is refused even then.
  The free-unlock button must say "free" and must not mention keys, karma,
  coins or a price, or carry a key/karma icon.
- The key balance is read before and after every free unlock and after every
  run. If it ever goes down, automation **halts** and the popup asks you to
  look before resuming.

## Settings

| Setting | Default |
| --- | --- |
| App style | Tray (popup by the tray icon). **Window** makes it a regular app window with a taskbar/dock icon; closing the window keeps it checking in from the tray |
| Check every | 15 minutes (any number of seconds, minutes or hours) |
| Seconds on each chapter | 6 |
| Launch at login | off |
| Notifications | on (problems, and once a day when the missions are done) |
| Show the reader window while it runs | off (it runs off-screen) |
| Fill gaps first (oldest locked chapter) | on. See [Fill the gaps](#fill-the-gaps); each novel can be switched off on its own |
| Sign back in automatically | off; if you turn it on, the login is saved in the Windows Credential Manager / macOS Keychain only. On a Mac the app uses Apple's `security` tool for it, so macOS doesn't ask for your password after each update; other programs you run could read it that way too. Accounts with an authenticator app get a "sign in" prompt instead, since the code can't be saved |

**Sign out** clears the app's browser storage and any saved login.

## Updates

From v0.1.3 on, the app updates itself. About a minute and a half after it starts,
and then every 6 hours, it checks the public downloads repo
([wuxiaworld-checkin-releases](https://github.com/DeadOblivion78/wuxiaworld-checkin-releases)).
When there's a newer version it waits for any reading run to finish, downloads
the installer, checks it against the SHA-256 in `latest.json`, installs it
quietly and restarts. Turn off **Settings → Install updates automatically** to
get an "Install" button instead, or use **Check now**.

Your data carries over: stories, settings and history live in the app's data
folder (`state.json`), which updates never touch, and the site session lives in
the app's own browser storage. The first time a new version starts it keeps a
copy as `state.v<old version>.json`; settings it doesn't know (from a newer or
older version) are kept as they are; and if the file is ever unreadable it's
set aside and the latest copy is used, never silently reset.

## Releases (for whoever maintains this)

Bump `version` in `src-tauri/tauri.conf.json` (and `Cargo.toml` /
`package.json`) in a PR and merge it. The Build workflow then publishes
`v<version>` with the installers here **and** in the public downloads repo,
including the `latest.json` feed installed apps read. No tagging or publishing
by hand.

One-time setup:

1. Make `DeadOblivion78/wuxiaworld-checkin-releases` public (it holds only
   installers; this code repo stays private).
2. Create a fine-grained GitHub token with **Contents: read and write** on that
   repo only, and add it to this repo as the Actions secret `RELEASES_TOKEN`.

## Light by design

- Rust throughout ([Tauri 2](https://tauri.app)). The window, the popup and the
  right-click menu are drawn natively with [Slint](https://slint.dev), without
  a browser or the graphics card. The system's webview opens only for signing
  in, and as a fallback if direct requests to the site stop working.
- When idle it's just a tray icon and a timer: no web pages are loaded. On
  Linux the idle process uses about 20 MB of private memory and ~0% CPU.
- The app's windows run in a second process of the same exe (`native/`), which
  starts when you open one and ends 5 minutes after you close it, so their
  memory is given back. If it fails, check-ins carry on.
- During a scan or run, the big window's header shows it as an animation
  (`native/src/show.rs`), drawn on the monitor's own refresh and only while
  something moves. Today's missions and the keys change together with it.
  In between, a deck of cards deals a cover every 3 seconds
  (`native/src/idle.rs`), only while that window is in focus. Both are off when
  Windows' "Animation effects" are.
- Requests are polite: one page at a time, a few seconds per chapter, about
  25–40 page loads per day.

## Develop

Needs Node 22+ and Rust (stable). On Linux also install the Tauri system
packages (`libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev libxdo-dev
libxkbcommon-x11-0`).

```sh
npm install
npm run dev
npm run build    # installers in src-tauri/target/release/bundle/
```

To see a screen without running the app:
`cargo run -p checkin-ui --example preview -- snap.json 1280x820 out.png`, from
`src-tauri/`, where `snap.json` is what `state::snapshot` returns.

End-to-end test (Linux, needs `xvfb`): `./e2e/run.sh`. It runs the app against
`e2e/mock-site.mjs`, a stand-in for the site that includes a novel with Auto
Unlock on and pages that try to spend keys and karma, and checks that the app
checks in, reads 10 chapters, redeems all three missions and spends nothing.
`e2e/unlock.mjs` checks unlocking with keys against `e2e/mock-api.mjs`.

### How it works with the site

Wuxiaworld has no public API for check-ins or missions, so the app drives the
real pages in a webview with your session, like you would in a browser. The
page probes look for the same things you see on screen ("Mission rewards",
"Read N new chapters", "N Free Chapters Every 23 Hrs", "Continue Reading", the
chapter lock). If the site changes its layout, those probes in
`src-tauri/src/page.js` are the place to update.
