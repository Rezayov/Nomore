const assert = require("node:assert/strict");
const fs = require("node:fs");
const net = require("node:net");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const { setTimeout: delay } = require("node:timers/promises");
const { chromium } = require("playwright-core");

const dir = fs.mkdtempSync("/tmp/nomore-overlap-");
const app = { id: "org.example.social", name: "Social app" };
const social = "app:" + app.id;
const daily = {
  id: "daily", name: "Daily reducer", enabled: true, paused: false, mode: "simple",
  days: Array.from({ length: 7 }, () => ({ enabled: true, allDay: true, ranges: [], exclusions: [] })),
  assignments: [{ groupId: 1, profileId: "pause" }],
};
fs.writeFileSync(dir + "/hosts", "127.0.0.1 localhost\n");
fs.writeFileSync(dir + "/rules.json", JSON.stringify({
  schemaVersion: 2, sites: [], schedule: { enabled: false, start: 540, end: 1020, days: [0] },
  focusUntil: 0, breakUntil: 0, siteBreaks: {},
  groups: [
    { id: 1, name: "Social", sites: ["x.com"], apps: [app], enabled: false },
    { id: 2, name: "Video", sites: ["youtube.com"], apps: [], enabled: true },
  ],
  profiles: [
    { id: "pause", name: "Simple blocker", mode: "reducer", steps: [{ id: "w", kind: "wait", durationSecs: 15 }] },
    { id: "ban", name: "No scrolling", mode: "completeBan", steps: [] },
  ],
  focusTimes: [daily, { ...daily, id: "later", name: "Study hours", paused: true }],
  dailyLimits: [{ id: "cap", target: "x.com", enabled: true, limitMinutes: 20 }],
}));
const helper = spawn(process.env.NOMORE_HELPER_BIN || "dist/Nomore.app/Contents/MacOS/fokus-helper", ["--sandbox", dir]);
helper.stderr.pipe(process.stderr);

async function request(action) {
  const socket = net.createConnection(dir + "/control.sock");
  socket.end(JSON.stringify(action));
  let raw = "";
  socket.setEncoding("utf8");
  for await (const chunk of socket) raw += chunk;
  const result = JSON.parse(raw);
  if (result.error) throw Error(result.error);
  return result;
}

(async () => {
  for (let i = 0; i < 100 && !fs.existsSync(dir + "/control.sock"); i++) {
    if (helper.exitCode !== null) throw Error("Sandbox helper failed to start");
    await delay(50);
  }
  const browser = await chromium.launch({ channel: "chrome", headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 1020, height: 730 } });
    page.setDefaultTimeout(10000);
    let blockedApp = null;
    await page.exposeFunction("bridge", async (cmd, args) => {
      if (cmd === "take_blocked_app") return blockedApp;
      if (cmd === "focus_request") return request(args.action);
      return null;
    });
    await page.addInitScript(() => {
      window.__TAURI__ = { core: { invoke: window.bridge } };
    });
    await page.goto("file://" + process.cwd() + "/web/index.html");
    const button = (name) => page.getByRole("button", { name, exact: true });
    const active = page.getByRole("region", { name: "Active sessions" });
    await active.getByText("Daily reducer").waitFor();
    await page.getByText("Study hours").waitFor();
    await page.getByText("20 min per day").waitFor();
    await button("Start session").waitFor();
    await button("Start with No scrolling").click();
    const dialog = page.getByRole("dialog");
    assert.equal(await dialog.getByLabel("Session blocker profile").inputValue(), "ban");
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await button("Start Pomodoro").click();
    const start = dialog.getByRole("button", { name: "Start Pomodoro" });
    await dialog.getByLabel("Pomodoro blocker profile").selectOption("ban");
    const group = dialog.getByRole("checkbox", { name: "Social" });
    assert.ok(await group.isChecked(), "Schedule-only group was left out");
    await dialog.getByRole("checkbox", { name: "Video" }).uncheck();
    await group.uncheck();
    assert.ok(await start.isDisabled(), "Empty selection must not silently use defaults");
    await group.check();
    await start.click();
    await active.getByText("Pomodoro session").waitFor();
    await active.getByText("Daily reducer").waitFor();
    await button("End Pomodoro").waitFor();
    assert.equal(await button("Take a break").count(), 0);
    assert.equal(await button("Temporarily unblock x.com").count(), 0);
    const status = await request({ type: "status" });
    assert.deepEqual(status.rules.manualGroupIds, [1]);
    assert.deepEqual(status.blocked, ["x.com"]);
    assert.deepEqual(status.blockedApps, [social]);
    assert.match(fs.readFileSync(dir + "/hosts", "utf8"), /x\.com/);
    for (const target of ["x.com", social]) {
      const rule = status.resolvedTargets.find((t) => t.target === target);
      assert.equal(rule.reason, "completeBan");
      assert.equal(rule.contributors.length, 2);
      await assert.rejects(request({ type: "break", site: target, minutes: 5 }), /Complete ban/);
    }
    await assert.rejects(request({ type: "break", site: null, minutes: 5 }), /Complete ban/);
    await page.setViewportSize({ width: 430, height: 490 });
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    blockedApp = social;
    await page.evaluate(() => window.dispatchEvent(new CustomEvent("fokus-menu", { detail: "blocked-app" })));
    await page.getByText(/No scrolling is active/).waitFor();
    assert.equal(await button("Request access").count(), 0);
    console.log("Passed daily reducer and overlapping Pomodoro ban on a website and Mac app");
  } finally {
    await browser.close();
  }
})().catch((err) => {
  console.error(err);
  process.exitCode = 1;
}).finally(async () => {
  if (helper.kill()) await once(helper, "exit");
  fs.rmSync(dir, { recursive: true, force: true });
});
