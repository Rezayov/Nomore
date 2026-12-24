import React, { useState } from "react";
import { Button, Switch, TextField } from "@radix-ui/themes";
import { Shield, Check, Play, Eye, ExternalLink } from "lucide-react";
import { invoke } from "./settings";
import { CollectionChoicePanel, EMPTY_METRICS } from "./statistics";

const STARTER_CHOICES = [
  "x.com",
  "reddit.com",
  "instagram.com",
  "youtube.com",
  "tiktok.com",
  "twitch.tv",
];

export function Onboarding({
  rules,
  ready,
  isFreshInstall,
  browserAccess,
  busy,
  act,
  configure,
  finish,
  report,
}) {
  const [step, setStep] = useState(0);
  const [picked, setPicked] = useState(["x.com", "reddit.com", "instagram.com"]);
  const [customSite, setCustomSite] = useState("");
  const [enableHours, setEnableHours] = useState(false);
  const [statsMode, setStatsMode] = useState("off");
  const [statsMetrics, setStatsMetrics] = useState(EMPTY_METRICS);
  const [previewStage, setPreviewStage] = useState("idle");
  const [submitting, setSubmitting] = useState(false);

  function toggleSite(domain) {
    setPicked((prev) =>
      prev.includes(domain)
        ? prev.filter((s) => s !== domain)
        : [...prev, domain],
    );
  }

  function addCustom(e) {
    e.preventDefault();
    const cleaned = customSite.trim().toLowerCase().replace(/^https?:\/\//, "").replace(/^www\./, "").split("/")[0];
    if (!cleaned || !cleaned.includes(".")) return;
    if (!picked.includes(cleaned)) setPicked([...picked, cleaned]);
    setCustomSite("");
  }

  async function saveStatsChoice() {
    if (statsMode === "off") return true;
    return act({
      type: "statsPrefs",
      collectionMode: statsMode,
      confirmChoice: true,
      metrics: statsMetrics,
    });
  }

  async function finishWithoutSession() {
    setSubmitting(true);
    try {
      await saveStatsChoice();
      finish();
    } catch (error) {
      report(error);
    } finally {
      setSubmitting(false);
    }
  }

  async function startFirstSession() {
    setSubmitting(true);
    try {
      const firstGroupId = rules?.groups?.[0]?.id ?? 1;
      const existing = rules?.groups?.[0]?.sites || [];
      const pickedSet = new Set(picked);
      if (isFreshInstall) {
        for (const site of existing) {
          if (!pickedSet.has(site)) {
            const ok = await act({
              type: "group",
              change: { op: "removeSite", id: firstGroupId, site },
            });
            if (!ok) return;
          }
        }
      }
      const existingSet = new Set(existing);
      const toAdd = picked.filter((s) => !existingSet.has(s));
      if (toAdd.length) {
        const ok = await act({
          type: "group",
          change: { op: "addSites", id: firstGroupId, sites: toAdd },
        });
        if (!ok) return;
      }
      if (enableHours) {
        const ok = await act({
          type: "schedule",
          schedule: {
            enabled: true,
            days: [0, 1, 2, 3, 4],
            start: 540,
            end: 1020,
          },
        });
        if (!ok) return;
      }
      if (!ready) {
        const installed = await configure(true);
        if (!installed) return;
      }
      await saveStatsChoice();
      const started = await act(
        { type: "focus", minutes: 25 },
        "25-minute focus session started.",
      );
      if (started) finish();
    } catch (error) {
      report(error);
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <section className="onboarding" aria-labelledby="onboarding-title">
      <div className="onboarding-head">
        <span className="onboarding-badge">
          <Shield size={16} /> Getting started
        </span>
        <h1 id="onboarding-title">Set up Nomore on this Mac</h1>
        <p>
          Pick a few distractions, preview the timed unlock flow without
          creating any statistics or breaks, and start a 25-minute focus
          session.
        </p>
      </div>

      <div className="onboarding-steps" role="tablist" aria-label="Setup steps">
        {["1. Distractions", "2. Preview flow", "3. Permissions & start"].map((label, idx) => (
          <button
            key={label}
            type="button"
            role="tab"
            data-guide-target={idx === 1 ? "setup-preview" : undefined}
            aria-selected={step === idx}
            onClick={() => setStep(idx)}
          >
            {label}
          </button>
        ))}
      </div>

      {step === 0 ? (
        <div className="onboarding-card">
          <h2>Choose two or three distractions to block</h2>
          <p>
            You can edit groups, add Mac apps, or change your unlock puzzles
            anytime. Your suggested starter unlock is one medium 4×4 Sudoku
            followed by a 15-second foreground wait.
          </p>
          <div className="onboarding-chips">
            {STARTER_CHOICES.map((site) => {
              const selected = picked.includes(site);
              return (
                <button
                  key={site}
                  type="button"
                  className={"onboarding-chip" + (selected ? " is-selected" : "")}
                  aria-pressed={selected}
                  onClick={() => toggleSite(site)}
                >
                  {selected && <Check size={13} />}
                  {site}
                </button>
              );
            })}
          </div>
          <form className="onboarding-custom" onSubmit={addCustom}>
            <TextField.Root
              aria-label="Add another website"
              placeholder="Add another domain (e.g. news.ycombinator.com)"
              value={customSite}
              onChange={(e) => setCustomSite(e.target.value)}
            />
            <Button type="submit" variant="soft" size="2">
              Add
            </Button>
          </form>
          <div className="onboarding-foot">
            <Button variant="ghost" color="gray" onClick={() => finish({ skipped: true })}>
              Skip setup
            </Button>
            <Button onClick={() => setStep(1)} disabled={picked.length === 0}>
              Continue to preview
            </Button>
          </div>
        </div>
      ) : step === 1 ? (
        <div className="onboarding-card">
          <h2>Dry-run preview of the unlock flow</h2>
          <p>
            This preview runs locally and records <strong>no statistics</strong>{" "}
            and grants <strong>no access</strong>. Every real unlock requires:
          </p>
          <ol className="onboarding-list">
            <li>Choosing a short break (2, 5, or 10 minutes — 5 min default, scoped to one target).</li>
            <li>Solving your puzzle sequence (each step has a minimum foreground time and a solve deadline).</li>
            <li>Completing one uninterrupted 10–15 second foreground wait (switching away resets it).</li>
            <li>Confirming a fresh <strong>Start break</strong> within 60 seconds while Nomore stays in front.</li>
          </ol>
          <div className="onboarding-preview-box">
            {previewStage === "idle" ? (
              <>
                <p>
                  <strong>Sample step:</strong> 4×4 Mini Sudoku (8 blanks · 12s
                  minimum, 45s limit) + 15s mandatory foreground wait.
                </p>
                <Button variant="soft" onClick={() => setPreviewStage("puzzle")}>
                  <Eye size={14} /> Try preview
                </Button>
              </>
            ) : previewStage === "puzzle" ? (
              <>
                <p>
                  <strong>Step 1 of 1 (Preview):</strong> While solving, you can
                  press <strong>Back to work</strong> or Escape at any moment to
                  cancel immediately and keep blocking active.
                </p>
                <div className="onboarding-preview-actions">
                  <Button variant="soft" onClick={() => setPreviewStage("idle")}>
                    Back to work
                  </Button>
                  <Button variant="soft" onClick={() => setPreviewStage("wait")}>
                    Simulate solved step
                  </Button>
                </div>
              </>
            ) : previewStage === "wait" ? (
              <>
                <p>
                  <strong>Mandatory foreground wait (Preview):</strong> Keep
                  Nomore uncovered for 15 seconds. Switching apps, Spaces, or
                  locking resets the wait to 15 seconds.
                </p>
                <div className="onboarding-preview-actions">
                  <Button variant="soft" onClick={() => setPreviewStage("idle")}>
                    Back to work
                  </Button>
                  <Button variant="soft" onClick={() => setPreviewStage("done")}>
                    Simulate wait complete
                  </Button>
                </div>
              </>
            ) : (
              <>
                <p>
                  <strong>Ready to confirm (Preview):</strong> You choose{" "}
                  <strong>Back to work</strong> or confirm{" "}
                  <strong>Start break</strong> within 60 seconds. No break was
                  started and no statistics were recorded.
                </p>
                <Button variant="soft" onClick={() => setPreviewStage("idle")}>
                  Reset preview
                </Button>
              </>
            )}
          </div>
          <div className="onboarding-foot">
            <Button variant="soft" color="gray" onClick={() => setStep(0)}>
              Back
            </Button>
            <Button onClick={() => setStep(2)}>
              Continue to permissions
            </Button>
          </div>
        </div>
      ) : (
        <div className="onboarding-card">
          <h2>Blocking, permissions, privacy &amp; removal</h2>
          <ul className="onboarding-list">
            <li>
              <strong>System-wide website blocking:</strong> Nomore uses a
              local macOS helper to update <code>/etc/hosts</code> for blocked
              domains. Diagnostics are available anytime under{" "}
              <em>Settings → Blocker</em>.
            </li>
            <li>
              <strong>Browser overlays &amp; Accessibility:</strong>{" "}
              {browserAccess ? (
                "Accessibility is already enabled for this copy."
              ) : (
                <>
                  Optional macOS Accessibility permission lets Nomore cover
                  cached blocked tabs without closing them. Add this copy of
                  Nomore in System Settings to enable it.{" "}
                  <button
                    type="button"
                    className="inline-link"
                    onClick={() =>
                      invoke("open_browser_access_settings").catch(report)
                    }
                  >
                    Open Accessibility <ExternalLink size={12} />
                  </button>
                </>
              )}
            </li>
            <li>
              <strong>Local statistics (off by default):</strong> New installs
              record nothing unless you turn specific metrics on below. Never
              stores websites, app names, browsing history, or external
              analytics. You can change, pause, export, or delete any metric
              anytime under <em>Settings → Privacy</em>.
            </li>
            <li>
              <strong>Strict mode, recovery &amp; removal:</strong> Strict mode
              and recurring hours are off until you explicitly enable them.
              Before moving Nomore to Trash, click{" "}
              <strong>Uninstall blocker</strong> in <em>Settings → Blocker</em>.
            </li>
          </ul>
          <div className="onboarding-privacy">
            <h3>Local statistics preference</h3>
            <CollectionChoicePanel
              mode={statsMode}
              paused={false}
              metrics={statsMetrics}
              needsChoice={false}
              disabled={busy || submitting}
              onSelectMode={setStatsMode}
              onToggleMetric={(key, value) =>
                setStatsMetrics((prev) => ({ ...prev, [key]: value }))
              }
            />
          </div>
          <label className="onboarding-opt">
            <Switch
              checked={enableHours}
              aria-label="Enable recurring weekday working hours"
              onCheckedChange={setEnableHours}
            />
            <span>
              Also enable recurring working hours (Mon–Fri, 9:00 AM–5:00 PM)
            </span>
          </label>
          <p className="onboarding-note">
            Distractions stay blocked during Pomodoro rests by default (you can
            change that before starting any Pomodoro). Strict mode can be
            enabled explicitly under Settings → Blocker after setup.
          </p>
          <div className="onboarding-foot">
            <Button variant="soft" color="gray" onClick={() => setStep(1)}>
              Back
            </Button>
            <Button
              variant="soft"
              color="gray"
              disabled={busy || submitting}
              onClick={finishWithoutSession}
            >
              Open workspace only
            </Button>
            <Button
              disabled={busy || submitting}
              onClick={startFirstSession}
            >
              <Play size={14} />
              {ready
                ? "Start 25-minute session"
                : "Enable blocking & start 25-min session"}
            </Button>
          </div>
        </div>
      )}
    </section>
  );
}
