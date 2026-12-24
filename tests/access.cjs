const { chromium } = require("playwright-core");
const fs = require("node:fs"),
  net = require("node:net"),
  cp = require("node:child_process");

const dir = fs.mkdtempSync("/tmp/nomore-browser-");
fs.writeFileSync(dir + "/hosts", "127.0.0.1 localhost\n");
fs.writeFileSync(
  dir + "/rules.json",
  JSON.stringify({
    sequence: ["math"],
    difficulty: 1,
    blanks: 8,
    sites: ["x.com", "reddit.com"],
    schedule: { enabled: false, days: [0], start: 540, end: 1020 },
    focusUntil: Math.floor(Date.now() / 1000) + 3600,
    breakUntil: 0,
    siteBreaks: {},
  }),
);
const helper = cp.spawn(
  process.env.NOMORE_HELPER_BIN || "dist/Nomore.app/Contents/MacOS/fokus-helper",
  ["--sandbox", dir],
);

function query(action) {
  return new Promise((resolve, reject) => {
    const socket = net.createConnection({
      path: dir + "/control.sock",
      allowHalfOpen: true,
    });
    let raw = "";
    socket
      .on("data", (d) => (raw += d))
      .on("error", reject)
      .on("end", () => {
        const r = JSON.parse(raw);
        r.error ? reject(Error(r.error)) : resolve(r);
      });
    socket.end(JSON.stringify(action));
  });
}

async function waitForSocket() {
  for (let i = 0; i < 100; i++) {
    if (fs.existsSync(dir + "/control.sock")) return;
    await new Promise((r) => setTimeout(r, 50));
  }
  throw Error("Helper socket did not start");
}

(async () => {
  await waitForSocket();
  const browser = await chromium.launch({ channel: "chrome", headless: true });
  const page = await browser.newPage({
    viewport: { width: 1020, height: 730 },
  });
  page.setDefaultTimeout(12000);
  page.on("pageerror", (err) => console.error(err.message));

  let blockedApp = null;
  let quitAppId = null;
  let websiteRequest = null;
  let closedTab = false;
  let overlayAllowed = false;
  let accessibilityResets = 0;
  let firstSetup = true;
  let helperNeedsUpdate = false;
  let disconnected = false;
  let optionalUpdate = false;
  let measurements = 0;
  let cancelNextExport = false;
  let lastSavedExportPath = null;
  let fgTimer = null;
  let fgSeq = 0;
  let fgChallengeId = null;
  let fgEligible = true;
  let fgReason = null;

  function stopForeground() {
    if (fgTimer) {
      clearInterval(fgTimer);
      fgTimer = null;
    }
    fgChallengeId = null;
  }

  function startForeground(challengeId) {
    if (fgChallengeId === challengeId && fgTimer) return;
    stopForeground();
    fgChallengeId = challengeId;
    fgSeq = 0;
    fgEligible = true;
    fgReason = null;
    const tick = async () => {
      if (!fgChallengeId) return;
      try {
        fgSeq += 1;
        const payload = await query({
          type: "foreground",
          challengeId: fgChallengeId,
          seq: fgSeq,
          eligible: fgEligible,
          reason: fgEligible ? null : fgReason || "appSwitched",
        });
        await page
          .evaluate((data) => {
            window.__nomoreEmit?.("nomore-foreground", data);
          }, payload)
          .catch(() => {});
      } catch {
        // Challenge ended or was cancelled.
      }
    };
    tick();
    fgTimer = setInterval(tick, 350);
  }

  const uiUrl = "file://" + process.cwd() + "/web/index.html";
  await page.exposeFunction("bridge", async (cmd, args) => {
    if (cmd === "performance_sample") {
      const helper = await query({type:"performanceSample"});
      if (!helper.memoryBytes || helper.cpuUs == null) throw Error("Missing helper counters");
      measurements++;
      return {app:{pid:1,cpuUs:measurements*10000,writes:0,wakeups:0,memoryBytes:10485760},
              helper, lowPower:true, battery:true, browser:"Active", tracking:false};
    }
    if (cmd === "focus_request") {
      if (helperNeedsUpdate && ["previewProfile", "profileSave", "dailyLimitSave"].includes(args.action.type)) {
        throw Error("An outdated helper received " + args.action.type);
      }
      const res = await query(args.action);
      if (res.challenge && res.challenge.requestId && res.challenge.phase !== "terminal") {
        startForeground(res.challenge.requestId);
      } else if ((res.rules && args.action.type !== "status") || args.action.type === "cancelChallenge") {
        stopForeground();
      }
      if (res.rules) res.browserAccess = overlayAllowed;
      if (res.rules && firstSetup) {
        res.ready = false;
        res.installed = false;
      }
      if (res.rules && helperNeedsUpdate) {
        res.version = 8;
        res.needsUpdate = true;
      }
      if (res.rules && disconnected) {
        res.installed = true;
        res.ready = false;
        res.problem = "The blocker is offline.";
      }
      if (res.rules && optionalUpdate) {
        res.version = 10;
        res.helperUpdateAvailable = true;
        res.strictUntil = res.now + 3600;
      }
      return res;
    }
    if (cmd === "configure_helper" && args.install) {
      helperNeedsUpdate = false;
      disconnected = false;
      return null;
    }
    if (cmd === "installed_apps") {
      return [
        { id: "com.apple.Safari", name: "Safari" },
        { id: "com.apple.iCal", name: "Calendar" },
      ];
    }
    if (cmd === "stop_challenge_monitor") {
      stopForeground();
      return null;
    }
    if (cmd === "save_statistics_export") {
      if (cancelNextExport) {
        cancelNextExport = false;
        return { saved: false, cancelled: true };
      }
      const exp = await query({
        type: "exportStats",
        snapshotId: args.snapshotId,
        format: args.format,
        timeZone: args.timeZone,
      });
      const filename = exp.defaultFilename || ("export." + exp.format);
      const dest = dir + "/" + filename;
      fs.writeFileSync(dest, exp.content);
      lastSavedExportPath = dest;
      return { saved: true, cancelled: false, format: exp.format, path: dest };
    }
    if (cmd === "theme_files") return {};
    if (cmd === "reset_browser_access") {
      accessibilityResets += 1;
      return "/Applications/Nomore.app";
    }
    if (cmd === "check_website_overlays")
      return {
        appPath: "/Applications/Nomore.app",
        accessibilityAllowed: overlayAllowed,
        helperConnected: true,
        sessionActive: true,
        blockedSites: 2,
        browserWindows: 1,
        readableTabs: 1,
        matchingTabs: 1,
        visibleOverlays: overlayAllowed ? 1 : 0,
      };
    if (cmd === "take_blocked_app") {
      const app = blockedApp;
      blockedApp = null;
      return app;
    }
    if (cmd === "quit_blocked_app") {
      quitAppId = args.id;
      return null;
    }
    if (cmd === "take_website_request") {
      const target = websiteRequest;
      websiteRequest = null;
      return target;
    }
    return null;
  });

  await page.addInitScript(() => {
    const listeners = {};
    window.__nomoreEmit = (event, payload) => {
      for (const fn of listeners[event] || []) fn({ payload });
    };
    window.__TAURI__ = {
      core: { invoke: window.bridge },
      event: {
        listen: async (event, cb) => {
          listeners[event] = listeners[event] || [];
          listeners[event].push(cb);
          return () => {
            listeners[event] = (listeners[event] || []).filter((x) => x !== cb);
          };
        },
      },
    };
  });

  try {
    await page.goto(uiUrl);
    const click = (name) =>
      page.getByRole("button", { name, exact: true }).first().click();

    const setupPermissions = page.getByRole("tab", { name: "3. Permissions & start" });
    const groupGuide = page.getByRole("region", { name: "Group your distractions" });
    const overviewHelp = page.getByRole("button", { name: "Help for Overview", exact: true });
    await setupPermissions.click();
    await click("Open workspace only");
    await groupGuide.getByRole("button", { name: "Skip tour" }).click();
    await overviewHelp.waitFor();
    await groupGuide.waitFor({ state: "hidden" });

    firstSetup = false;
    await page.reload();
    await overviewHelp.waitFor();
    await click("Settings");
    await click("Performance");
    if (measurements) throw Error("Performance measured without consent");
    await click("Measure now");
    await page.getByRole("table", {name:"Resource use"}).waitFor();
    await page.getByText("10.0 MiB", {exact:true}).first().waitFor();
    if (measurements !== 2) throw Error("Expected one pair of samples");
    await click("Measure now");
    await page.getByText("Measuring…", {exact:true}).waitFor();
    await click("About");
    await page.waitForTimeout(5100);
    if (measurements !== 3) throw Error("Measurement continued after leaving Performance");
    console.log("Passed manual performance sampling, real helper counters and cancellation");
    await click("Open guide");
    await setupPermissions.click();
    await click("Open workspace only");
    await overviewHelp.waitFor();
    await groupGuide.waitFor({ state: "hidden" });
    console.log("Passed automatic first-setup tour, Skip tour, and reopening setup without starting another tour");

    disconnected = true;
    await page.reload();
    await page.getByRole("button", { name: "Reconnect blocker", exact: true }).waitFor();
    await click("Settings");
    await click("Blocker");
    await click("Reconnect blocker");
    await page.getByText("Blocker connected", { exact: true }).waitFor();

    optionalUpdate = true;
    await page.reload();
    await click("Settings");
    await click("Blocker");
    const update = page.getByRole("button", { name: "Update blocker", exact: true });
    await update.waitFor();
    if (await update.isEnabled()) throw Error("Strict session allowed a blocker update");
    await click("Open Blockers");
    await page.getByRole("button", { name: "Create profile", exact: true }).waitFor();
    optionalUpdate = false;
    console.log("Passed disconnected blocker recovery and v10 controls during Strict mode");

    helperNeedsUpdate = true;
    await page.reload();
    for (const [view, control] of [["Blockers", "Create profile"], ["Daily limits", "Add daily limit"]]) {
      await click(view);
      await page.getByRole("heading", { name: view }).waitFor();
      await page.getByRole("button", { name: "Update blocker", exact: true }).waitFor();
      if (await page.getByRole("button", { name: control, exact: true }).count()) {
        throw Error(`${view} exposed an unsupported save with the old helper`);
      }
    }
    await click("Update blocker");
    const targetInput = page.getByRole("textbox", { name: "Website or app" });
    await targetInput.fill("https://www.example.com/path");
    await click("Add daily limit");
    await page.getByText("Daily limit saved for example.com.", { exact: true }).waitFor();

    const dailyHelp = page.getByRole("button", { name: "Help for Daily limits" });
    await dailyHelp.click();
    const dailyGuide = page.getByRole("region", { name: "Give an app a daily cap" });
    await dailyGuide.getByRole("button", { name: "Try choosing an app" }).click();
    const appPicker = page.getByRole("dialog", { name: "Choose an app" });
    const appSearch = appPicker.getByRole("searchbox", { name: "Search installed apps" });
    await appSearch.fill("missing app");
    await appPicker.getByText("No matching apps").waitFor();
    await appSearch.fill("saf");
    const safariOption = appPicker.getByRole("button", { name: "Safari", exact: true });
    await safariOption.waitFor();
    await page.keyboard.press("Tab");
    await page.keyboard.press("Enter");
    await appPicker.waitFor({ state: "hidden" });
    if ((await targetInput.inputValue()) !== "Safari") {
      throw Error("The selected app name did not appear in the daily limit form");
    }
    await page.getByRole("spinbutton", { name: "Daily limit minutes" }).fill("35");
    await click("Add daily limit");
    await page.getByText("Daily limit saved for Safari.", { exact: true }).waitFor();
    const appLimit = (await query({ type: "status" })).rules.dailyLimits.find(
      (limit) => limit.target === "app:com.apple.Safari",
    );
    if (appLimit?.mode !== "usage" || appLimit.limitMinutes !== 35) {
      throw Error("The selected app did not save with a 35-minute usage limit");
    }
    await click("Choose app");
    if (!(await appPicker.getByRole("button", { name: "Safari Limit added" }).isDisabled())) {
      throw Error("An app with an existing daily limit can still be selected");
    }
    await appPicker.getByRole("button", { name: "Cancel" }).click();
    await dailyGuide.getByRole("button", { name: "Close guide" }).click();
    if ((await dailyHelp.getAttribute("aria-expanded")) !== "false") {
      throw Error("The daily limits guide did not close");
    }
    await click("Blockers");
    await click("Create profile");
    await page.getByRole("textbox", { name: "Profile name" }).fill("Test blocker");
    await click("Create profile");
    await page.getByText("Created Test blocker.", { exact: true }).waitFor();
    await click("Overview");
    console.log("Passed outdated helper update flow, profile creation, and daily limits for a website and picked app");

    await click("Help for Overview");
    await click("Start app tour");
    await groupGuide.getByRole("button", { name: "Try the app picker" }).click();
    const groupPicker = page.getByRole("dialog", { name: "Add apps" });
    await groupPicker.getByRole("button", { name: "Safari" }).waitFor();
    await groupPicker.getByRole("button", { name: "Close" }).click();
    await groupGuide.getByRole("button", { name: "Next" }).click();
    const scheduleGuide = page.getByRole("region", { name: "Make focus repeat" });
    await scheduleGuide.getByRole("button", { name: "Find the schedule editor" }).click();
    if ((await page.evaluate(() => document.activeElement?.textContent?.trim())) !== "New focus time") {
      throw Error("The tour did not focus the real schedule control");
    }
    await scheduleGuide.getByRole("button", { name: "Next" }).click();
    await dailyGuide.getByRole("button", { name: "Finish tour" }).click();
    await dailyGuide.waitFor({ state: "hidden" });
    await page.setViewportSize({ width: 430, height: 640 });
    await dailyHelp.click();
    await dailyGuide.waitFor();
    if (!(await dailyGuide.evaluate((guide) => {
      const { left, right } = guide.getBoundingClientRect();
      return left >= 0 && right <= window.innerWidth &&
        document.documentElement.scrollWidth <= window.innerWidth;
    }))) {
      throw Error("The daily limits guide does not fit the smallest app window");
    }
    await dailyGuide.getByRole("button", { name: "Close guide" }).click();
    await page.setViewportSize({ width: 1020, height: 730 });
    for (const [view, title] of [
      ["Blockers", "Choose how a block works"],
      ["Activities", "Take a puzzle break"],
      ["Daily shelf", "Keep your daily games together"],
      ["Settings", "Choose what Nomore keeps"],
    ]) {
      await click(view);
      const help = page.getByRole("button", { name: `Help for ${view}` });
      await help.click();
      const guide = page.getByRole("region", { name: title });
      await guide.waitFor();
      await page.keyboard.press("Escape");
      await guide.waitFor({ state: "hidden" });
      if ((await help.getAttribute("aria-expanded")) !== "false") {
        throw Error(`${view} did not return to its closed guide state`);
      }
    }
    await click("Overview");
    console.log("Passed three-step app tour, page guides, real controls, and Escape dismissal");

    // 1. Blocked Mac app screen with statistics OFF by default: blocker works without tracking,
    //    and no attempt warning banner is shown.
    const app = { id: "org.example.social", name: "Test app" };
    await query({ type: "group", change: { op: "addApp", id: 1, app } });
    await page.getByRole("heading", { name: /blocked/ }).waitFor();
    blockedApp = "app:" + app.id;
    await page.evaluate(() => {
      window.dispatchEvent(new CustomEvent("fokus-menu", { detail: "blocked-app" }));
    });
    await page.getByRole("heading", { name: "Test app can wait" }).waitFor();
    await click("Request access");
    await page.getByRole("dialog", { name: "Allow Test app" }).waitFor();
    await click("Allow for 5 min");
    await page.getByText(/Test app · up to 5 min/).waitFor();
    if (await page.getByRole("dialog").getByText(/You’ve tried to unlock/).count()) {
      throw Error("Attempt warning appeared while statistics collection was off");
    }
    await page.keyboard.press("Escape");
    await click("Quit Test app");
    if (quitAppId !== "app:" + app.id) {
      throw Error("Quit button did not invoke quit_blocked_app for the blocked app");
    }
    await page.getByText("Quit Test app.").waitFor();
    if (!(await query({ type: "status" })).blockedApps.includes("app:" + app.id)) {
      throw Error("App was unblocked without completing the challenge");
    }
    console.log("Passed blocked-app page with stats off, Escape cancel, and quit action");

    // Enable ONLY Unlock attempts and Puzzle solve times in Settings -> Privacy
    // (verifying other metrics remain off and attempt warnings now appear).
    await click("Settings");
    await click("Privacy");
    await page.getByRole("radio", { name: /Choose what to track/ }).click();
    await page.getByRole("switch", { name: "Unlock attempts", exact: true }).click();
    await page.getByRole("switch", { name: "Puzzle solve times", exact: true }).click();
    await click("Back");

    blockedApp = "app:" + app.id;
    await page.evaluate(() => {
      window.dispatchEvent(new CustomEvent("fokus-menu", { detail: "blocked-app" }));
    });
    await page.getByRole("heading", { name: "Test app can wait" }).waitFor();
    await click("Request access");
    await page.getByRole("dialog", { name: "Allow Test app" }).waitFor();
    await click("Allow for 5 min");
    await page.getByRole("dialog").getByText(/You’ve tried to unlock 1 time this session and 1 time today/).waitFor();
    await page.keyboard.press("Escape");
    await click("Back to work");
    console.log("Passed per-metric Unlock attempts warning banner");

    // 2. Website overlay: Close tab first, Request access secondary, attempt banner shown.
    const cover = await browser.newPage({ viewport: { width: 820, height: 560 } });
    try {
      await cover.exposeFunction("bridge", async (cmd) => {
        if (cmd === "close_blocked_tab") {
          closedTab = true;
          return;
        }
        if (cmd !== "request_website_break") throw Error("Unexpected overlay command");
        websiteRequest = "x.com";
        await page.evaluate(() => {
          window.dispatchEvent(new CustomEvent("fokus-menu", { detail: "website-break" }));
        });
      });
      await cover.addInitScript(() => {
        window.__TAURI__ = { core: { invoke: window.bridge } };
        window.nomoreWebsiteOverlay = {
          site: "x.com",
          host: "www.x.com",
          sessionEnd: Math.floor(Date.now() / 1000) + 3600,
          sessionAttempts: 1,
          todayAttempts: 1,
          showAttemptWarnings: true,
        };
      });
      await cover.goto(uiUrl);
      await cover.getByRole("heading", { name: "www.x.com can wait" }).waitFor();
      await cover.getByText(/1 time this session and 1 time today/).waitFor();
      await cover.getByRole("button", { name: "Close tab" }).click();
      if (!closedTab) throw Error("Close tab button did not invoke close_blocked_tab");
      await cover.getByRole("button", { name: "Request access" }).click();
      await page.getByRole("dialog", { name: "Allow X" }).waitFor();
      await click("Allow for 5 min");
      await page.getByText(/x.com · up to 5 min/).waitFor();
      await click("Back to work");
      if (!(await query({ type: "status" })).blocked.includes("x.com")) {
        throw Error("Website was unblocked without completing the challenge");
      }
      console.log("Passed website overlay, Close tab, and site-specific challenge handoff");
    } finally {
      await cover.close();
    }

    // 3. Real timed unlock (1-step Level 1 math: 3s minimum + real 15s foreground wait +
    //    focus-loss reset + fresh Start break confirmation).
    await click("Temporarily unblock x.com");
    await click("5 min");
    await page.getByText(/Question 1 of 1 · Math · Level 1/).waitFor();
    const expr = await page.locator('[aria-live="polite"]').filter({ hasText: "+" }).innerText();
    const [a, b] = expr.match(/[0-9]+/g).map(Number);
    await page.getByLabel("Your answer").fill(String(a + b));
    await click("Next");
    // Early answer must lock and NOT grant immediately.
    await page.getByText(/Correct\. Hold steady/).waitFor();
    if (!(await query({ type: "status" })).blocked.includes("x.com")) {
      throw Error("Unlocked before step minimum and mandatory wait");
    }

    // Wait for automatic transition to Mandatory foreground wait.
    await page.getByRole("heading", { name: "Mandatory foreground wait" }).waitFor({ timeout: 8000 });
    await new Promise((r) => setTimeout(r, 1200));

    // Simulate focus loss -> wait MUST reset and show explanation.
    fgEligible = false;
    fgReason = "appSwitched";
    await page.locator(".unlock-note").filter({ hasText: /You switched to another app/ }).waitFor({ timeout: 5000 });
    fgEligible = true;
    fgReason = null;

    // Complete real 15-second uninterrupted foreground wait -> transitions to Confirm.
    await page.getByRole("heading", { name: "Confirm timed break" }).waitFor({ timeout: 22000 });
    if (!(await query({ type: "status" })).blocked.includes("x.com")) {
      throw Error("Unlocked before fresh Start break confirmation");
    }
    await click("Start break");
    await page.getByRole("button", { name: "Manage access to x.com" }).waitFor();
    const postGrant = await query({ type: "status" });
    if (!postGrant.blocked.includes("reddit.com")) {
      throw Error("Unrelated site reddit.com was accidentally unblocked");
    }
    console.log("Passed real timed unlock with early-answer lock, focus-loss wait reset, and fresh confirmation");

    // 4. Settings -> Blocker: overlay diagnostics, live timing preview, long-sequence warning,
    //    strengthening sequence with 4x4/6x6/9x9 Sudoku, and verifying downgrade protection.
    await click("Settings");
    await click("Blocker");
    await click("Check website blocking");
    await page.getByText("/Applications/Nomore.app", { exact: true }).waitFor();
    await click("Reset Accessibility");
    const resetHint = page.getByText(
      "In Accessibility settings, click +, select this copy of Nomore, and turn on access.",
      { exact: true },
    );
    await resetHint.waitFor();
    await page.getByText("/Applications/Nomore.app", { exact: true }).waitFor();
    if (accessibilityResets !== 1) throw Error("Accessibility reset should run once");
    overlayAllowed = true;
    // Live polling must clear the stale `false` check result automatically without
    // requiring a manual second click on "Check website blocking".
    await page.getByText("Accessibility is allowed for this copy.", { exact: true }).waitFor({ timeout: 5000 });
    await resetHint.waitFor({ state: "hidden" });
    await click("Check website blocking");
    await page
      .getByText("Nomore found a matching tab and a visible website overlay.", { exact: true })
      .waitFor();
    await click("Open Blockers");
    await page.getByRole("heading", { name: "Blockers" }).waitFor();
    await click("Edit");
    await click("Sudoku puzzle");
    await click("Sudoku puzzle");
    await page.getByLabel("Step 2 Sudoku size").selectOption("6x6");
    await page.getByLabel("Step 2 Sudoku tier").selectOption("10");
    await page.getByLabel("Step 3 Sudoku size").selectOption("9x9");
    await page.getByLabel("Step 3 Sudoku tier").selectOption("10");
    await page.getByText(/Long unlock sequence/).waitFor();
    // Reorder Step 3 up and confirm its independent 9x9 Hard setting moved with it.
    await page.getByRole("button", { name: "Move step 3 up" }).click();
    if ((await page.getByLabel("Step 2 Sudoku size").inputValue()) !== "9x9") {
      throw Error("Independent Sudoku size did not follow reorder");
    }
    if ((await page.getByLabel("Step 3 Sudoku size").inputValue()) !== "6x6") {
      throw Error("Independent Sudoku size was overwritten on reorder");
    }
    await click("Save profile");
    await page.getByText(/Saved Standard unlock/).waitFor();

    // Attempt to weaken active profile -> must open ProtectedEditDialog with Cancel focused first!
    await click("Edit");
    await page.getByRole("button", { name: "Remove step 2" }).click();
    await page.getByRole("button", { name: "Remove step 2" }).click();
    await click("Save profile");
    const editDialog = page.getByRole("dialog", { name: "When would you like to change this limit?" });
    await editDialog.waitFor();
    const focusedText = await page.evaluate(() => document.activeElement?.textContent?.trim() || "");
    if (!focusedText.includes("Cancel and keep current limits")) {
      throw Error("Initial focus must land on Cancel and keep current limits, got: " + focusedText);
    }
    await editDialog.getByRole("button", { name: "Cancel and keep current limits" }).click();
    await click("Back to profiles");
    console.log("Passed Blocker profiles editor, independent Sudoku reorder, helper preview, and protected-edit dialog focus check");

    // Verify Focus times and Daily limits navigation pages render cleanly.
    await click("Focus times");
    await page.getByRole("heading", { name: "Focus times" }).waitFor();
    // Verify Start session & Pomodoro require choosing a blocker profile in the dialog footer.
    await click("Start session");
    const sessionDialog = page.getByRole("dialog", { name: "Start session" });
    await sessionDialog.waitFor();
    const startBtn = sessionDialog.getByRole("button", { name: "Start session" });
    if (!(await startBtn.isDisabled())) {
      throw Error("Start session must remain disabled until a blocker profile is selected");
    }
    await sessionDialog.getByLabel("Session blocker profile").selectOption({ index: 1 });
    if (await startBtn.isDisabled()) {
      throw Error("Start session should enable once a blocker profile is selected");
    }
    await sessionDialog.getByRole("button", { name: "Pomodoro", exact: true }).click();
    const pomoDialog = page.getByRole("dialog", { name: "Start Pomodoro" });
    await pomoDialog.waitFor();
    const pomoStartBtn = pomoDialog.getByRole("button", { name: "Start Pomodoro" });
    if (!(await pomoStartBtn.isDisabled())) {
      throw Error("Start Pomodoro must remain disabled until a blocker profile is selected");
    }
    await pomoDialog.getByLabel("Pomodoro blocker profile").selectOption({ index: 1 });
    if (await pomoStartBtn.isDisabled()) {
      throw Error("Start Pomodoro should enable once a blocker profile is selected");
    }
    await pomoDialog.getByRole("button", { name: "Cancel" }).click();
    await click("Daily limits");
    await page.getByRole("heading", { name: "Daily limits" }).waitFor();
    await click("Settings");
    await click("Privacy");
    await page.getByText("7-day total").waitFor();
    const tableText = await page.locator(".stats-table").innerText();
    if (!tableText.includes("—")) {
      throw Error("Disabled metrics in weekly table should render as unavailable (—), got: " + tableText);
    }
    await page.getByRole("switch", { name: "Pause statistics collection" }).click();

    const devSection = page.getByRole("region", { name: "Prepare a report for the developer" });
    const saveDevBtn = devSection.getByRole("button", { name: "Save report…" });
    if (!(await saveDevBtn.isDisabled())) {
      throw Error("Developer report Save button must be disabled before preview");
    }
    await devSection.getByLabel("Puzzle solve times").check();
    await devSection.getByRole("button", { name: "Preview exact report" }).click();
    const devPreviewText = await devSection.locator(".stats-preview-code").innerText();
    if (
      !devPreviewText.includes("puzzleSolveSeconds") ||
      devPreviewText.includes("acceptedRequests") ||
      devPreviewText.includes("timeZone") ||
      devPreviewText.includes("x.com")
    ) {
      throw Error("Developer report preview leaked excluded fields: " + devPreviewText);
    }
    cancelNextExport = true;
    await saveDevBtn.click();
    await devSection.getByText("Save cancelled. No file was written.").waitFor();
    await saveDevBtn.click();
    await devSection.getByText(/Nothing was sent or uploaded/).waitFor();
    const devSaved = fs.readFileSync(lastSavedExportPath, "utf8");
    if (devSaved.trim() !== devPreviewText.trim()) {
      throw Error("Saved developer report did not match preview snapshot");
    }

    const personalSection = page.getByRole("region", { name: "Personal export" });
    await personalSection.getByLabel(/^Unlock attempts/).check();
    await personalSection.getByRole("button", { name: "Preview export" }).click();
    await personalSection.getByRole("button", { name: "Save CSV…" }).click();
    await personalSection.getByText(/Nothing was sent or uploaded/).waitFor();
    const csv = fs.readFileSync(lastSavedExportPath, "utf8");
    if (!csv.includes("accepted_requests") || csv.includes("x.com")) {
      throw Error("Personal CSV export failed privacy or format check: " + csv);
    }

    await click("Delete selected history");
    const selDialog = page.getByRole("dialog", { name: "Delete selected history" });
    await selDialog.getByLabel("Unlock attempts", { exact: true }).check();
    await selDialog.getByLabel(/I understand this permanently deletes/).check();
    await selDialog.getByRole("button", { name: "Delete selected history" }).click();

    await click("Delete all statistics");
    await page.getByRole("dialog", { name: "Delete all local statistics?" }).getByRole("button", { name: "Delete all statistics" }).click();
    await page.getByText("No unlock activity recorded in the last 7 days.").waitFor();
    console.log("Passed Task 09A privacy controls, developer report preview/save, personal export, and selective/full deletion");
  } catch (e) {
    console.error(e.message, await page.locator("body").innerText());
    process.exitCode = 1;
  } finally {
    stopForeground();
    await browser.close();
  }
})().finally(() => {
  helper.kill();
  fs.rmSync(dir, { recursive: true, force: true });
});
