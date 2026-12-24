<p align="center">
  <img src="public/icons/nomore.png" alt="Nomore logo" width="96" height="96" />
</p>

<h1 align="center">Nomore for Mac</h1>

<p align="center">
  An independent, open-source macOS app for deliberate, mindful access to distracting apps and websites.
</p>

<p align="center">
  <a href="https://github.com/Rezayov/Nomore/releases"><strong>Releases</strong></a> ·
  <a href="#installation"><strong>Installation Guide</strong></a> ·
  <a href="#features"><strong>Features</strong></a> ·
  <a href="#set-up-your-first-session"><strong>First-Time Setup</strong></a> ·
  <a href="#removal-and-recovery"><strong>Removal</strong></a>
</p>

<p align="center">
  <a href="https://github.com/Rezayov/Nomore/releases/latest">
    <img src="https://img.shields.io/github/v/release/Rezayov/Nomore?include_prereleases&label=Latest%20Release&style=flat-square" alt="Latest Release" />
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-GPL--3.0--or--later-blue?style=flat-square" alt="License: GPL-3.0-or-later" />
  </a>
  <img src="https://img.shields.io/badge/macOS-Apple%20Silicon%20(12%2B)-black?style=flat-square" alt="macOS Apple Silicon 12+" />
</p>

---

> **Inspiration:** The whole idea behind Nomore came from [Curbox](https://github.com/curbox-app/curbox-android). We loved how they framed the problem as **controlling your actions and usage** rather than just bluntly blocking them — adding deliberate friction and intentionality is far more effective than a hard wall alone. Nomore is an independent macOS fork of [Fokus](https://github.com/AtotheY/fokus) inspired by that philosophy. See the [implementation and validation plan](PLAN.md) and [notices](NOTICE.md).

## What's new in 0.7.0

- **Lower background CPU use.** The blocker shares schedule calculations and sends compact status replies. Timed exceptions, calendar boundaries, edits and exhausted budgets invalidate the cached decisions. Hidden windows stop refreshing charts and countdowns.
- **Browser monitoring.** App launches, activations and supported Accessibility events trigger a check. A 300 ms fallback remains while a browser is running and website protection is active. Checks pause during display sleep. Battery power and Low Power Mode slow optional discovery when no browser is running.
- **Foreground statistics.** A single app switch supplies a timestamp for the previous app. Ambiguous changes, gaps and changes in protection keep the conservative accounting rules. Three-second foreground checks remain for idle detection, and active usage limits retain one-second checks. Optional usage writes are batched separately from durable daily balances.
- **Settings → Performance.** Choose **Measure now** for a five-second sample of the main process and connected blocker. The page shows CPU, memory footprint, idle wakeups and bytes written. Measurements stay in the window. Web content processes, the recovery agent and overall battery drain are outside this sample.
- **Strict recovery.** The recovery agent listens for the app process to exit and checks whether protection still requires a relaunch. The helper keeps enforcing website rules independently.

When upgrading from an earlier version, wait until Strict protection ends, quit Nomore, install the new app, then open **Settings → Blocker → Update blocker**. This replaces the background helper while keeping saved rules. Installing the app alone leaves the previous helper running.

If the blocker is offline, existing website blocks may stay in place. Choose **Reconnect blocker** in **Overview** or **Settings → Blocker** and approve the macOS prompt. This reinstalls the helper and reapplies the saved rules, including any active Strict schedule.

## What's new in 0.6.0

- **Statistics** shows your most-visited apps, an hourly time map, and 7- and 28-day usage. Compare minutes per active hour with and without app protection. Start a timed **Complete ban** for a configured app from the same screen.
- **Blockers** lets you save Reducer and Complete ban profiles. Assign them to groups and reusable **Focus times**, or pick one when you start a session. **Daily limits** can meter foreground use or a granted access allowance.
- **Research reports** let you preview and export selected aggregate statistics. App usage reports exclude app identities and hourly history.

## Releases

Download the latest packaged builds from the [**GitHub Releases**](https://github.com/Rezayov/Nomore/releases) page:

| Download | Format | Best for |
| --- | --- | --- |
| [**Nomore.pkg**](https://github.com/Rezayov/Nomore/releases/latest) | macOS Installer | Standard installation into `/Applications/Nomore.app` |
| [**Nomore-arm64.zip**](https://github.com/Rezayov/Nomore/releases/latest) | App Bundle Archive | Drag-and-drop into `/Applications` |

> [!NOTE]
> The v0.7.0 app uses an ad-hoc signature. The installer is unsigned and the release has no Apple notarization. The installer places `Nomore.app` in `/Applications` without activating any blocking automatically.

## Installation

### Option 1: Install from Releases (Recommended)

1. Open the [**Releases**](https://github.com/Rezayov/Nomore/releases) page and download **`Nomore.pkg`** (or **`Nomore-arm64.zip`**).
2. **If using `Nomore.pkg`:**
   - Double-click `Nomore.pkg` (if macOS blocks the unsigned installer, right-click `Nomore.pkg` → **Open**, or go to **System Settings → Privacy & Security** and click **Open Anyway**).
   - Follow the installer prompts to install `Nomore.app` into `/Applications`.
3. **If using `Nomore-arm64.zip`:**
   - Unzip `Nomore-arm64.zip` and drag `Nomore.app` into `/Applications`.
   - On first launch, right-click `Nomore.app` → **Open** (or allow it in **System Settings → Privacy & Security**).
4. Open **Nomore** from `/Applications`.

### Option 2: Build from Source

Requires macOS (Apple Silicon), Apple Command Line Tools, a recent stable Rust toolchain, Node.js 22.12+, and npm. The packaged browser test also uses Google Chrome. Run builds and tests as your normal user account:

```sh
git clone https://github.com/Rezayov/Nomore.git
cd Nomore
npm ci
npm run build:ui
npm test
npm run build
npm run test:packaged
open dist/Nomore.app
```

The build produces `dist/Nomore.app`, `dist/Nomore-arm64.zip`, and `dist/Nomore.pkg`.

Run `python3 tests/energy.py --paced` to replay menu and recovery requests at fixed intervals with 132 synthetic targets and temporary hosts files. Add `--baseline /path/to/older/Nomore.app/Contents/MacOS/fokus-helper` to compare CPU time, reply sizes and enforcement results. Omit `--paced` for a quick test. This benchmark measures helper work. Actual battery life also depends on browser activity and the rest of the system.

### Verify release downloads

The GitHub release workflow audits the npm and Cargo lockfiles and scans for secrets before building. It tests the Apple Silicon package and publishes SHA-256 checksums alongside the ZIP and installer. To check a download, save `SHA256SUMS.txt` in the same folder and run:

```sh
shasum -a 256 -c SHA256SUMS.txt
```

The checksum file lists both packages. A download matches when its line says `OK`.

## Features

- **Timed puzzle unlocks & mandatory foreground wait**: Solve configurable math and Sudoku (4×4, 6×6, 9×9) steps—each with a minimum foreground time and solve deadline—followed by an uninterrupted 10–15 second foreground wait and a fresh **Start break** confirmation within 60 seconds.
- **Statistics dashboard**: See which configured apps you visit most, when you use them, and how much time you spend in them per active hour with and without app protection. Nomore samples only while running, including outside sessions. Start a timed **Complete ban** for a configured app directly from Statistics. Opt-in research reports include usage totals without app identities or hourly detail.
- **Optional, per-metric local statistics & attempt warnings**: Statistics start **off** on new installs (**Keep no statistics**). Under **Settings → Privacy**, choose **Choose what to track** to enable any subset of 15 metrics (foreground app usage, unlock attempts, grants, access granted seconds, cancellations, failures, expirations, interruptions, quick returns, early session ends, disabled limits, puzzle outcomes, solve times, difficulty breakdowns, and optional feedback reasons), pause collection anytime, delete selected history or all data, export personal CSV/JSON, or prepare and preview an allowlisted developer report locally.
- **Short breaks & automatic return**: Scopes access to one target by default with 2, 5, and 10 minute presets (5 selected), live menu-bar countdown, **Block now**, a quiet 30-second warning, and draft-preserving return at expiry.
- **Pomodoro sessions & planned social windows**: Run alternating focus sessions and rests with distractions blocked during rests by default for new installs (configurable pre-session), plus group-scoped planned social windows that never weaken Strict mode.
- **One-click Quit & Close Tab**: Put **Close tab** and **Back to work** first, keeping **Request access** secondary.
- **Browser overlays**: Covers blocked sites even when a browser VPN or proxy is active.
- **Working hours & Strict mode**: Explicit opt-in for recurring schedules and tamper-resistant strict sessions with background recovery.

## Set up your first session

1. On first run, Nomore walks you through picking 2–3 distractions (fresh installs start with an empty site list so only the selected sites are blocked), previewing the timed unlock flow (without creating statistics or grants), choosing local statistics preferences (off by default), reviewing permissions, and starting a 25-minute manual session. Existing installs keep their saved rules, sequences, and schedules unchanged.
2. Open **Blockers** to customize a Reducer profile and preview step minimums, deadlines, and the mandatory final wait. New installs start with one medium 4×4 Sudoku (12s minimum + 15s mandatory foreground wait). Approve the macOS administrator prompt once to install the local helper (which updates `/private/etc/hosts` system-wide).
3. For website overlays and **Close tab**, choose **Settings → Blocker → Open Accessibility**. In **System Settings → Privacy & Security → Accessibility**, click **+**, choose the Nomore app you’re running, and turn on access. If an older copy is listed after an update, use **Reset Accessibility** and re-add Nomore using the app path shown. Use **Check website blocking** to verify the running copy, active rules, and visible overlays.
4. From **Overview**, choose **Start session** or **Start Pomodoro**, even while a daily schedule is running. Pick a blocker profile and check the groups for this run. Groups covered by an active schedule are preselected alongside your defaults. To set recurring protection, open **Focus times** and assign a profile to each group.
5. Close the window to continue in the menu bar. During an active timed break, the menu bar shows a live countdown, **Block now**, and a quiet 30-second warning before automatically re-covering tabs or hiding apps without discarding drafts.

### Combining a daily reducer with an exam block

Keep the daily reducer on. In **Overview**, start a timed session with **No scrolling** (or any **Complete ban** profile) and select the social media group. For the duration of the ban, its sites and apps offer no timed access. When the ban ends, the daily reducer applies again. Expand a group to see which profile controls each item.

For a Pomodoro, leave **Keep distractions blocked during rests** on to cover the entire exam. Turning it off pauses only that Pomodoro’s protection during rests. Schedules and daily limits continue.

### Strict mode

On macOS 13 or later, open the packaged app and go to **Settings → Blocker → Strict mode**. If **Update blocker** is available, install the update first. If prompted, allow Nomore in **System Settings → Login Items** and try enabling Strict mode again.

During a manual or scheduled strict session, Nomore refuses Quit from its menus and locks early ending, weaker rules and blocker removal in the app until the session ends. Puzzle-based timed access and closing the window still work. With its background item allowed, macOS runs a Nomore recovery agent that reopens the menu bar app after a force quit, crash or process kill, including a kill issued with `sudo`. The agent checks for process exit through macOS and uses a five-second fallback if the exit watch is unavailable. While Nomore is closed, it checks for new Strict sessions about every twenty seconds. Administrators retain control of the service and its recovery paths. [Abstand’s strict enforcement design](https://github.com/builder-group/abstand/blob/develop/docs/decisions/strict-enforcement-tamper-boundary.md)

## Design your unlock sequence

In **Blockers**, create or edit a **Reducer** profile. Set its challenge steps and wait, then save it and assign it to a session or focus time. Reducers support waits, math, and Sudoku in several sizes. A **Complete ban** keeps its apps and sites blocked for the duration without temporary unlocks.

![Unlock settings with three math steps and two mini Sudoku steps](docs/lock-settings.png)

- **Math** uses a shared starting level of 1–10. Sudoku steps leave the adaptive math level unchanged.
- **Sudoku** supports 4×4 mini boards, 6×6 medium boards, and 9×9 classic boards. Type into empty cells and use Tab or click to revisit an entry. Each board has exactly one solution.
- **Progress** is shared across the sequence. A wrong submission replaces the current puzzle and starts a 15-second wait. Completed steps stay solved. Cancelling and requesting again starts over.

![Step 1 of a timed Mini Sudoku unlock](docs/mini.png)

### Challenge and protection rules

- **Minimum and deadline per step**: Every math level (1–10) and Sudoku tier (4×4, 6×6, 9×9 × Light/Standard/Hard) has both a foreground minimum and a solve deadline. Early correct answers lock input until the foreground minimum completes; solutions are never revealed.
- **Retries and penalties**: A wrong answer or step timeout replaces only the current step, keeps completed steps and the current math level unchanged, and applies a 15-second retry penalty (preserved across reopening). Two failures or timeouts on one step end the request immediately.
- **Mandatory foreground wait & confirmation**: After the final puzzle, Nomore requires an uninterrupted foreground wait (15s when puzzle minimums sum under 15s, 12s for 15–44s, 10s for 45s+), temporarily floating the challenge on the current Space only. Switching apps, Spaces, covering the window, locking, or sleeping resets the wait to its full duration. After the wait, you must perform a fresh **Start break** confirmation within 60 seconds while Nomore remains frontmost; the break clock starts only after confirmation and is capped at the session boundary.
- **Protected edits**: During standard focus, ending early, shortening a manual session, editing working hours or planned social windows, disabling or removing protected items, or weakening saved unlock steps require a 30-minute confirmation wait. Strict sessions lock those changes until the session ends, and planned social windows never weaken Strict mode.
- **Local-only privacy**: Rules live in `/Library/Application Support/Nomore/rules.json` and optional 28-day local statistics live in `/Library/Application Support/Nomore/stats.json` (schema v2). New installs start with statistics off (**Keep no statistics**); upgraded v1 collectors are paused until they choose which metrics to keep. Inactive metrics never store skipped values, identifiers, or supporting timestamps. Manage per-metric toggles, master pause, selective or full deletion, personal CSV/JSON exports, and manually shared **Prepare a report for the developer** previews under **Settings → Privacy**. No external analytics, A/B testing, or automatic uploads exist.

## How it works

| Layer | Responsibility |
| --- | --- |
| React and Radix UI in a Tauri webview | Groups, schedules, Pomodoro timers, challenges, settings, and timed access |
| Rust desktop process | macOS menu bar, Pomodoro alarms, workspace notifications, native app hiding/quitting, browser tab closing, and local IPC |
| Rust helper | Validates math and Sudoku, applies rules and Pomodoro phases, persists deadlines and maintains the Nomore section in `/private/etc/hosts` |
| Nomore recovery agent | Checks for active strict sessions and relaunches the desktop app in the menu bar |
| macOS | Administrator authorization, launchd service management and workspace events |

The helper listens on an owner-only Unix socket at `/var/run/io.github.rezayov.nomore.sock`. A break request returns a question. Each answer includes the current question ID. Only a completed challenge can apply the stored break. The owner account controls the service through this local interface. Other users share system-wide website effects.

Hosts rules cover configured domains, `www` variants and selected aliases. An HTTP or SOCKS proxy can resolve destinations separately from macOS. With Accessibility enabled, Nomore detects blocked domains and their subdomains in visible browser tabs and covers the page independently of the connection. You can leave Xray, v2rayN or a browser VPN enabled. The overlay blocks page input and lets you close the blocked tab directly. [Abstand’s browser overlay design](https://github.com/builder-group/abstand/blob/develop/docs/decisions/window-overlays.md)

For covered pages, Nomore checks key codes, modifier flags and pointer positions to block page input while allowing browser shortcuts. These checks do not save typed text or a history of keystrokes.

With Accessibility enabled, Nomore silences a blocked tab when the browser exposes a per-tab mute control. This uses the browser’s own controls, such as Brave’s **Mute tab** button. Muting applies to that tab’s audio.

### Use app statistics

1. Open **Statistics** and choose **Track app usage**. You can also enable **Foreground app usage** under **Settings → Privacy**.
2. Add the apps you want to measure to **Groups** or give them an enabled **Daily limit**. Nomore estimates active foreground time while it runs, including outside sessions. It skips idle, locked, and sleeping time.
3. Switch between the last 7 and 28 days. The time map counts visits by weekday and hour. The comparison shows minutes per active hour with app protection in purple and without it in teal. Both conditions need observed time before a difference appears.
4. Use **Prepare a research report** to choose and preview aggregates before sharing a file. **Settings → Privacy** lets you pause recording or delete selected history.

### Privacy and energy

Rules live in `/Library/Application Support/Nomore/rules.json`. The app caches rules and preferences under the user account, including `~/Library/Application Support/io.github.rezayov.nomore/`. Webview preferences use local storage. Challenge answers and observed browser addresses are never logged. Overlay matching uses hostnames, and Nomore discards paths and query strings in memory. No account, telemetry, automatic update requests or remote favicon downloads are required. Explicit DNS checks and links can use the network. Optional debug logs are stored separately and stay on this Mac until you share them.

## Removal and recovery

**Uninstall the blocker before deleting the app.** In Settings → Blocker choose **Uninstall blocker**, confirm, and approve administrator authorization. This unloads the daemon, clears Nomore's hosts entries and removes the service files. The app preserves a local copy of your settings. Quit Nomore and move it to Trash. Remove the user support folder separately if you want to discard saved rules.

If the app was already deleted, the installer also keeps an administrator recovery script with the helper. Review it before running from Terminal.

```sh
sudo /bin/bash "/Library/Application Support/Nomore/uninstall-helper.sh"
```

If removal reports an error, keep the service files and inspect the message before retrying. Do not overwrite the entire hosts file. A successful removal leaves no Nomore launch daemon or Nomore hosts section. If you used the script while the Strict mode background item was enabled, disable Nomore under **System Settings → Login Items** as well. The recovery agent requires a running blocker and an active strict session to reopen Nomore.

## Contributing

Run the tests above before sending changes. The packaged tests use a temporary hosts file and socket, without sudo. Run `npm run build:ui` after UI edits and `npm run build` before testing the packaged helper. Internal Rust names `fokus` and `fokus-helper` preserve build compatibility. The bundle, launch daemon, socket, app storage and hosts markers are separate from Fokus. Updates are manual. Use Update blocker when prompted to upgrade the installed helper.

Source and modifications are distributed under [GPL-3.0-or-later](LICENSE). Retain the [upstream and asset notices](NOTICE.md).
