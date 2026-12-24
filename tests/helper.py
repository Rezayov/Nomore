"""Exercise the packaged daemon against a disposable hosts file on macOS."""
import json
import os
import re
from pathlib import Path
import socket
import subprocess
import tempfile
import time

CONTENTS = Path(__file__).resolve().parents[1] / "dist/Nomore.app/Contents"
BINARY = Path(os.environ.get("NOMORE_HELPER_BIN", str(CONTENTS / "MacOS/fokus-helper")))


def request(endpoint, payload, delay=0):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(4)
        client.connect(str(endpoint))
        # Darwin can inherit O_NONBLOCK from the listener. A client need not send
        # the request in the same instant it connects.
        time.sleep(delay)
        client.sendall(json.dumps(payload).encode())
        client.shutdown(socket.SHUT_WR)
        return json.load(client.makefile())


def wait_for_socket(endpoint):
    for _ in range(100):
        if endpoint.exists():
            return
        time.sleep(0.05)
    raise RuntimeError(f"Helper socket did not appear at {endpoint}")


def solve_math(question):
    nums = list(map(int, re.findall(r"[0-9]+", question)))
    if "+" in question and "²" in question:
        a, b, c = nums
        return a * b + c * c
    if "−" in question:
        a, b, c = nums
        return a * b - c
    if "×" in question:
        a, b = nums
        return a * b
    a, b = nums
    return a + b


# 1. Legacy upgrade, strict mode persistence, weakening protection, and version negotiation.
with tempfile.TemporaryDirectory(prefix="nomore-", dir="/tmp") as folder:
    root = Path(folder)
    hosts = root / "hosts"
    endpoint = root / "control.sock"
    original = "127.0.0.1 localhost\n# external entry\n192.0.2.1 existing.test\n"
    hosts.write_text(original)
    # Legacy v0.5.0 rules.json (no sequence, blanks, strictMode, pomodoro, plannedWindows).
    (root / "rules.json").write_text(json.dumps({
        "sites": ["x.com", "reddit.com", "instagram.com"],
        "schedule": {"enabled": False, "start": 540, "end": 1020, "days": [0]},
        "focusUntil": int(time.time()) + 300,
        "breakUntil": 0,
        "siteBreaks": {}
    }))
    worker = subprocess.Popen([BINARY, "--sandbox", root])
    try:
        wait_for_socket(endpoint)
        state = request(endpoint, {"type": "status"}, delay=0.1)
        # Older daemons already advertised v8 before any of these commands existed.
        assert state["version"] > 8, state
        assert len(state["blocked"]) == 3 and state["problem"] is None
        assert state["rules"]["strictMode"] is False
        assert state["policy"]["finalWaitSecs"] == 12, state["policy"]

        # Helper-provided lock preview works and rejects invalid Sudoku tiers.
        pv = request(endpoint, {"type": "previewLock", "sequence": ["sudoku", "math"], "difficulty": 5, "blanks": 8})
        assert pv["preview"]["puzzleMinimumSecs"] == 19 and pv["preview"]["finalWaitSecs"] == 12
        assert "error" in request(endpoint, {"type": "previewLock", "sequence": ["sudoku"], "difficulty": 5, "blanks": 7})

        profile = {"id": "test-profile", "name": "Test blocker",
                   "mode": "reducer", "steps": [{"id": "wait", "kind": "wait", "durationSecs": 15}]}
        assert request(endpoint, {"type": "previewProfile", "profile": profile})["preview"]
        state = request(endpoint, {"type": "profileSave", "profile": profile})
        assert any(p["id"] == profile["id"] for p in state["rules"]["profiles"])
        targets = ["example.com", "app:com.apple.Safari"]
        for index, target in enumerate(targets):
            limit = {"id": f"test-limit-{index}", "target": target, "limitMinutes": 20}
            state = request(endpoint, {"type": "dailyLimitSave", "limit": limit})
            assert any(dl["target"] == target for dl in state["rules"]["dailyLimits"])

        state = request(endpoint, {"type": "strict", "enabled": True})
        assert state["strictUntil"] == state["rules"]["focusUntil"]

        # Restart helper: strict mode persists cleanly.
        worker.terminate()
        worker.wait(timeout=4)
        endpoint.unlink()
        worker = subprocess.Popen([BINARY, "--sandbox", root])
        wait_for_socket(endpoint)
        strict_status = request(endpoint, {"type": "strictStatus"})
        restarted_rules = request(endpoint, {"type": "status"})["rules"]
        assert any(p["id"] == profile["id"] for p in restarted_rules["profiles"])
        assert {dl["target"] for dl in restarted_rules["dailyLimits"]} == set(targets)
        assert strict_status["strictUntil"] == state["strictUntil"]
        assert strict_status["strictActive"] == state["strictActive"]
        assert strict_status["strictContinuous"] == state["strictContinuous"]
        strict_off = request(endpoint, {"type": "strict", "enabled": False})
        assert strict_off.get("kind") == "protectedEdit"
        assert strict_off["currentProtection"] == "strict"
        assert strict_off["countdownSecs"] == 86400
        assert "startCountdown" in strict_off["choices"]
        assert request(endpoint, {"type": "strictStatus"})["strictActive"] is True
        assert "error" in request(endpoint, {"type": "endFocus"})
        assert "error" in request(endpoint, {"type": "math", "questions": 1, "difficulty": 1})
        assert "error" in request(endpoint, {
            "type": "plannedWindows",
            "windows": [{"enabled": True, "days": [0], "start": 600, "end": 660, "groupIds": [1]}]
        })
        assert "error" in request(endpoint, {"type": "break", "site": "x.com", "minutes": 241})
        assert "0.0.0.0 x.com" in hosts.read_text()
    finally:
        worker.terminate()
        worker.wait(timeout=4)


# 2. Full timed-unlock lifecycle with a REAL foreground wait on macOS, focus-loss reset,
#    stats/export/deletion during an active request, and helper restart invalidation.
with tempfile.TemporaryDirectory(prefix="nomore-timed-", dir="/tmp") as folder:
    root = Path(folder)
    hosts = root / "hosts"
    endpoint = root / "control.sock"
    original = "127.0.0.1 localhost\n# external entry\n"
    hosts.write_text(original)
    now = int(time.time())
    (root / "rules.json").write_text(json.dumps({
        "sequence": ["math"],
        "difficulty": 1,
        "blanks": 8,
        "sites": ["x.com", "reddit.com"],
        "schedule": {"enabled": False, "start": 540, "end": 1020, "days": [0]},
        "focusStartedAt": now,
        "focusUntil": now + 300,
        "breakUntil": 0,
        "siteBreaks": {}
    }))
    worker = subprocess.Popen([BINARY, "--sandbox", root])
    try:
        wait_for_socket(endpoint)
        st = request(endpoint, {"type": "status"})
        assert st["sessionId"] == f"manual:{now}", st
        assert st["stats"]["collectionMode"] == "off"
        assert st["stats"]["collectStatistics"] is False
        assert "sessionAttempts" not in st["stats"]
        assert "0.0.0.0 x.com" in hosts.read_text()
        assert "0.0.0.0 old.reddit.com" in hosts.read_text()

        # Enable all metrics explicitly to exercise full statistics lifecycle.
        all_true = {k: True for k in [
            "attempts", "grants", "grantedSeconds", "cancellations", "failures",
            "expirations", "interruptions", "quickReturns", "earlySessionEnds",
            "disabledLimits", "puzzleOutcomes", "puzzleSolveTimes",
            "puzzleDifficultyBreakdowns", "feedbackReasons",
        ]}
        enabled_st = request(endpoint, {
            "type": "statsPrefs",
            "collectionMode": "custom",
            "confirmChoice": True,
            "metrics": all_true,
        })
        assert enabled_st["stats"]["collectStatistics"] is True

        # Request scoped access to x.com with idempotency key.
        res = request(endpoint, {"type": "break", "minutes": 5, "site": "x.com", "idempotencyKey": "k-site"})
        q = res["challenge"]
        rid = q["requestId"]
        assert q["phase"] == "puzzle" and q["stepMinimumSecs"] == 3 and q["finalWaitSecs"] == 15
        assert res["stats"]["sessionAttempts"] == 1 and res["stats"]["todayAttempts"] == 1

        # Duplicate idempotency key does NOT double-count.
        dup = request(endpoint, {"type": "break", "minutes": 5, "site": "x.com", "idempotencyKey": "k-site"})
        assert dup["challenge"]["requestId"] == rid
        assert dup["stats"]["sessionAttempts"] == 1

        # Early correct answer locks input instead of granting access immediately.
        seq = 1
        request(endpoint, {"type": "foreground", "challengeId": rid, "seq": seq, "eligible": True})
        ans = solve_math(q["question"])
        early = request(endpoint, {"type": "answer", "requestId": rid, "id": q["id"], "answer": ans})
        assert early["challenge"]["phase"] == "earlyCorrect" and early["challenge"]["answerLocked"] is True
        assert "error" in request(endpoint, {"type": "confirmBreak", "requestId": rid})
        assert "0.0.0.0 x.com" in hosts.read_text()

        # Drive real foreground heartbeats across the 3s step minimum -> transitions to Wait (15s).
        phase = "earlyCorrect"
        deadline = time.monotonic() + 8.0
        while phase == "earlyCorrect" and time.monotonic() < deadline:
            time.sleep(0.3)
            seq += 1
            upd = request(endpoint, {"type": "foreground", "challengeId": rid, "seq": seq, "eligible": True})
            phase = upd["challenge"]["phase"]
        assert phase == "wait", f"Expected wait phase after 3s minimum, got {phase}"

        # Accumulate ~1s of wait, then switch away -> wait MUST reset to full 15s with zero background credit.
        for _ in range(3):
            time.sleep(0.3)
            seq += 1
            request(endpoint, {"type": "foreground", "challengeId": rid, "seq": seq, "eligible": True})
        seq += 1
        reset = request(endpoint, {
            "type": "foreground", "challengeId": rid, "seq": seq, "eligible": False, "reason": "appSwitched"
        })
        assert reset["challenge"]["waitRemainingSecs"] == 15, reset
        time.sleep(0.6)
        seq += 1
        still_bg = request(endpoint, {
            "type": "foreground", "challengeId": rid, "seq": seq, "eligible": False, "reason": "appSwitched"
        })
        assert still_bg["foreground"]["continuousMs"] == 0 and still_bg["challenge"]["waitRemainingSecs"] == 15

        # Complete the REAL 15-second uninterrupted foreground wait on macOS.
        wait_start = time.monotonic()
        phase = "wait"
        while phase == "wait" and (time.monotonic() - wait_start) < 20.0:
            time.sleep(0.3)
            seq += 1
            upd = request(endpoint, {"type": "foreground", "challengeId": rid, "seq": seq, "eligible": True})
            phase = upd["challenge"]["phase"]
        elapsed = time.monotonic() - wait_start
        assert phase == "confirm", f"Expected confirm phase after real 15s wait, got {phase}"
        assert elapsed >= 14.5, f"Mandatory 15s wait completed too early ({elapsed:.2f}s)"
        assert "0.0.0.0 x.com" in hosts.read_text(), "Must not unlock before fresh confirmation"

        # Fresh confirmBreak grants access to x.com ONLY; reddit.com stays blocked.
        granted = request(endpoint, {"type": "confirmBreak", "requestId": rid})
        assert "rules" in granted and "x.com" in granted["rules"]["siteBreaks"], granted
        assert "0.0.0.0 x.com" not in hosts.read_text()
        assert "0.0.0.0 old.reddit.com" in hosts.read_text()
        assert granted["stats"]["todayGrants"] == 1 and granted["stats"]["todayGrantedSeconds"] > 0

        # Duplicate confirmation rejected.
        assert "error" in request(endpoint, {"type": "confirmBreak", "requestId": rid})

        # Early return (Block now) restores x.com immediately.
        resumed = request(endpoint, {"type": "resume", "site": "x.com"})
        assert "x.com" in resumed["blocked"] and "0.0.0.0 x.com" in hosts.read_text()

        # Verify privacy-safe CSV & JSON exports exclude target names.
        exp_json = request(endpoint, {"type": "exportStats", "format": "json", "timeZone": "UTC"})
        exp_csv = request(endpoint, {"type": "exportStats", "format": "csv", "timeZone": "UTC"})
        assert "x.com" not in exp_json["content"] and "reddit.com" not in exp_json["content"]
        assert "x.com" not in exp_csv["content"] and "access_granted_seconds" in exp_csv["content"]

        # Deletion during an active request keeps the request valid and prevents history repopulation.
        app = {"id": "org.example.social", "name": "Test app"}
        request(endpoint, {"type": "group", "change": {"op": "addApp", "id": 1, "app": app}})
        req_app = request(endpoint, {"type": "break", "minutes": 5, "site": "app:" + app["id"]})
        rid_app = req_app["challenge"]["requestId"]
        deleted = request(endpoint, {"type": "deleteStats"})
        assert deleted["stats"]["todayAttempts"] == 0 and deleted["stats"]["sessionAttempts"] == 0
        # Active challenge is still alive and cancel works without repopulating history.
        cancelled = request(endpoint, {"type": "cancelChallenge", "requestId": rid_app})
        assert cancelled["cancelled"] is True
        after_cancel = request(endpoint, {"type": "status"})
        assert after_cancel["stats"]["todayAttempts"] == 0

        # Restart helper while a challenge is pending -> pending challenge expires on restart,
        # and deleted statistics stay deleted after restart!
        req_restart = request(endpoint, {"type": "break", "minutes": 5, "site": None})
        rid_restart = req_restart["challenge"]["requestId"]
        request(endpoint, {"type": "deleteStats"})
        worker.terminate()
        worker.wait(timeout=4)
        endpoint.unlink()
        worker = subprocess.Popen([BINARY, "--sandbox", root])
        wait_for_socket(endpoint)
        assert "error" in request(endpoint, {"type": "confirmBreak", "requestId": rid_restart})
        assert request(endpoint, {"type": "challengeStatus"})["challenge"] is None
        restarted_status = request(endpoint, {"type": "status"})
        assert restarted_status["stats"]["todayAttempts"] == 0
    finally:
        worker.terminate()
        worker.wait(timeout=4)

# 3. Regression tests: 28-day retention on startup/export, durable stats writes,
#    and recording grants only after access rules commit successfully.
with tempfile.TemporaryDirectory(prefix="nomore-regress-", dir="/tmp") as folder:
    import datetime
    root = Path(folder)
    hosts = root / "hosts"
    endpoint = root / "control.sock"
    hosts.write_text("127.0.0.1 localhost\n")
    now = int(time.time())
    today_dt = datetime.date.today()
    old_date = (today_dt - datetime.timedelta(days=30)).isoformat()
    keep_date = (today_dt - datetime.timedelta(days=1)).isoformat()
    (root / "rules.json").write_text(json.dumps({
        "sequence": ["math"],
        "difficulty": 1,
        "blanks": 8,
        "sites": ["x.com"],
        "schedule": {"enabled": False, "start": 540, "end": 1020, "days": [0]},
        "focusStartedAt": now,
        "focusUntil": now + 300,
        "breakUntil": 0,
        "siteBreaks": {}
    }))
    (root / "stats.json").write_text(json.dumps({
        "schemaVersion": 1,
        "collectStatistics": True,
        "showAttemptWarnings": True,
        "daily": {
            old_date: {"acceptedRequests": 7},
            keep_date: {"acceptedRequests": 2}
        },
        "feedback": [
            {"date": old_date, "context": "session_end", "reason": "waited_too_long"},
            {"date": keep_date, "context": "session_end", "reason": "puzzle_too_hard"}
        ]
    }))
    worker = subprocess.Popen([BINARY, "--sandbox", root])
    try:
        wait_for_socket(endpoint)
        # Startup pruning removed the 30-day-old entry from disk and export,
        # and v1 migration pauses collection until the user explicitly chooses.
        persisted = json.loads((root / "stats.json").read_text())
        assert old_date not in persisted["daily"], persisted
        assert keep_date in persisted["daily"], persisted
        assert len(persisted["feedback"]) == 1 and persisted["feedback"][0]["date"] == keep_date
        exp = json.loads(request(endpoint, {"type": "exportStats", "format": "json", "timeZone": "UTC"})["content"])
        assert old_date not in exp["daily"] and keep_date in exp["daily"]
        pre_choice = request(endpoint, {"type": "status"})
        assert pre_choice["stats"]["needsCollectionChoice"] is True
        assert pre_choice["stats"]["collectStatistics"] is False

        # Choose custom collection so we can test durable writes & grant-after-commit.
        request(endpoint, {
            "type": "statsPrefs",
            "collectionMode": "custom",
            "confirmChoice": True,
            "metrics": {"attempts": True, "grants": True, "grantedSeconds": True, "feedbackReasons": True},
        })

        # Simulate stats.json write failure by replacing it with a directory.
        saved_stats = (root / "stats.json").read_bytes()
        (root / "stats.json").unlink()
        (root / "stats.json").mkdir()
        assert "error" in request(endpoint, {"type": "statsPrefs", "paused": True})
        assert "error" in request(endpoint, {"type": "deleteStats"})
        assert "error" in request(endpoint, {"type": "deleteSelectedStats", "metrics": {"attempts": True}})
        assert "error" in request(endpoint, {"type": "submitFeedback", "context": "session_end", "reason": "waited_too_long"})
        st = request(endpoint, {"type": "status"})
        assert st["stats"]["collectStatistics"] is True, "Failed pref write must not mutate in-memory state"
        assert st["stats"]["feedbackCount"] == 1, "Failed feedback write must not mutate in-memory state"
        weekly_map = {d["date"]: d.get("acceptedRequests") for d in st["stats"]["weekly"]}
        assert weekly_map[keep_date] == 2, "Failed deleteStats must not wipe in-memory state"
        (root / "stats.json").rmdir()
        (root / "stats.json").write_bytes(saved_stats)

        # Grant must NOT be recorded if committing rules.json fails.
        res = request(endpoint, {"type": "break", "minutes": 5, "site": "x.com", "idempotencyKey": "k-fail-grant"})
        rid = res["challenge"]["requestId"]
        seq = 1
        request(endpoint, {"type": "foreground", "challengeId": rid, "seq": seq, "eligible": True})
        ans = solve_math(res["challenge"]["question"])
        early = request(endpoint, {"type": "answer", "requestId": rid, "id": res["challenge"]["id"], "answer": ans})
        assert early["challenge"]["phase"] == "earlyCorrect"
        deadline = time.monotonic() + 25.0
        phase = "earlyCorrect"
        while phase in ("earlyCorrect", "wait") and time.monotonic() < deadline:
            time.sleep(0.3)
            seq += 1
            phase = request(endpoint, {"type": "foreground", "challengeId": rid, "seq": seq, "eligible": True})["challenge"]["phase"]
        assert phase == "confirm", f"Expected confirm, got {phase}"

        rules_bak = (root / "rules.json").read_bytes()
        (root / "rules.json").unlink()
        (root / "rules.json").mkdir()
        err_res = request(endpoint, {"type": "confirmBreak", "requestId": rid})
        assert "error" in err_res, err_res
        (root / "rules.json").rmdir()
        (root / "rules.json").write_bytes(rules_bak)

        after = request(endpoint, {"type": "status"})
        assert after["stats"]["todayGrants"] == 0, f"Grant recorded despite failed rules.json write: {after['stats']}"
        assert after["stats"]["todayGrantedSeconds"] == 0
    finally:
        worker.terminate()
        worker.wait(timeout=4)

# 4. Task 09A helper verification: per-metric disk inspection, puzzle-time-only developer report,
#    preview parity, stale preview rejection, empty report rejection, and mid-request opt-out.
with tempfile.TemporaryDirectory(prefix="nomore-09a-", dir="/tmp") as folder:
    import datetime
    root = Path(folder)
    hosts = root / "hosts"
    endpoint = root / "control.sock"
    hosts.write_text("127.0.0.1 localhost\n")
    now = int(time.time())
    today_str = datetime.date.today().isoformat()
    (root / "rules.json").write_text(json.dumps({
        "sequence": ["math"],
        "difficulty": 1,
        "blanks": 8,
        "sites": ["x.com"],
        "schedule": {"enabled": False, "start": 540, "end": 1020, "days": [0]},
        "focusStartedAt": now,
        "focusUntil": now + 300,
        "breakUntil": 0,
        "siteBreaks": {}
    }))
    worker = subprocess.Popen([BINARY, "--sandbox", root])
    try:
        wait_for_socket(endpoint)
        # Volunteer 1: track ONLY attempts and puzzleSolveTimes.
        request(endpoint, {
            "type": "statsPrefs",
            "collectionMode": "custom",
            "confirmChoice": True,
            "metrics": {"attempts": True, "puzzleSolveTimes": True},
        })
        res = request(endpoint, {"type": "break", "minutes": 5, "site": "x.com", "idempotencyKey": "k-09a"})
        rid = res["challenge"]["requestId"]
        seq = 1
        request(endpoint, {"type": "foreground", "challengeId": rid, "seq": seq, "eligible": True})
        ans = solve_math(res["challenge"]["question"])
        request(endpoint, {"type": "answer", "requestId": rid, "id": res["challenge"]["id"], "answer": ans})
        deadline = time.monotonic() + 25.0
        phase = "earlyCorrect"
        while phase in ("earlyCorrect", "wait") and time.monotonic() < deadline:
            time.sleep(0.3)
            seq += 1
            phase = request(endpoint, {"type": "foreground", "challengeId": rid, "seq": seq, "eligible": True})["challenge"]["phase"]
        assert phase == "confirm"
        request(endpoint, {"type": "confirmBreak", "requestId": rid})

        on_disk = json.loads((root / "stats.json").read_text())
        day_disk = on_disk["daily"][today_str]
        assert day_disk["acceptedRequests"] == 1
        assert "puzzleSolveSeconds" in day_disk
        assert "grants" not in day_disk and "grantedSeconds" not in day_disk
        assert "puzzles" not in day_disk and "lastGrantEndedAt" not in on_disk

        # Preview puzzle-time-only developer report (JSON) and verify exact snapshot parity.
        pv_json = request(endpoint, {
            "type": "previewExport",
            "kind": "developerReport",
            "format": "json",
            "startDate": today_str,
            "endDate": today_str,
            "metrics": {"puzzleSolveTimes": True},
            "includeRelativeDays": False,
        })
        assert not pv_json["preview"]["isEmpty"]
        assert pv_json["preview"]["defaultFilename"] == "nomore-pilot-report.json"
        snap_json = request(endpoint, {"type": "exportStats", "snapshotId": pv_json["snapshotId"]})
        assert snap_json["content"] == pv_json["preview"]["content"]
        parsed_dev = json.loads(snap_json["content"])
        assert parsed_dev["includedMetrics"] == ["puzzleSolveTimes"]
        assert "puzzleSolveSeconds" in parsed_dev["totals"]
        assert "acceptedRequests" not in snap_json["content"]
        assert today_str not in snap_json["content"] and "timeZone" not in snap_json["content"]
        assert "x.com" not in snap_json["content"]

        # Preview puzzle-time-only developer report (CSV).
        pv_csv = request(endpoint, {
            "type": "previewExport",
            "kind": "developerReport",
            "format": "csv",
            "startDate": today_str,
            "endDate": today_str,
            "metrics": {"puzzleSolveTimes": True},
            "includeRelativeDays": False,
        })
        snap_csv = request(endpoint, {"type": "exportStats", "snapshotId": pv_csv["snapshotId"]})
        assert snap_csv["content"] == pv_csv["preview"]["content"]
        assert snap_csv["content"].splitlines()[0] == "period_days,puzzle_solve_seconds"

        # Empty preview cannot be saved.
        pv_empty = request(endpoint, {
            "type": "previewExport",
            "kind": "developerReport",
            "format": "json",
            "metrics": {},
        })
        assert pv_empty["preview"]["isEmpty"] is True
        assert "error" in request(endpoint, {"type": "exportStats", "snapshotId": pv_empty["snapshotId"]})

        # Stale preview rejected after selective deletion.
        pv_before_del = request(endpoint, {
            "type": "previewExport",
            "kind": "developerReport",
            "format": "json",
            "metrics": {"attempts": True},
        })
        request(endpoint, {"type": "deleteSelectedStats", "metrics": {"attempts": True}})
        stale = request(endpoint, {"type": "exportStats", "snapshotId": pv_before_del["snapshotId"]})
        assert "out of date" in stale["error"], stale
    finally:
        worker.terminate()
        worker.wait(timeout=4)

# Exercise real timed expiry without a window, a client poll or another edit.
with tempfile.TemporaryDirectory(prefix="nomore-expiry-", dir="/tmp") as folder:
    root = Path(folder)
    hosts = root / "hosts"
    endpoint = root / "control.sock"
    hosts.write_text("127.0.0.1 localhost\n")
    now = int(time.time())
    end = now + 3
    (root / "rules.json").write_text(json.dumps({
        "sites": ["break.test", "always.test"],
        "schedule": {"enabled": False, "start": 540, "end": 1020, "days": [0]},
        "focusUntil": now + 300, "breakUntil": 0, "siteBreaks": {"break.test": end},
        "dailyLimits": [{"id": "budget", "target": "limited.test", "limitMinutes": 1}],
    }))
    today = time.strftime("%Y-%m-%d")
    balances = root / "daily_balances.json"
    balances.write_text(json.dumps({"balances": {"limited.test": {
        "target": "limited.test", "dayKey": today, "consumedMs": 59990,
        "lastResetKey": today, "lastWallTs": now,
    }}}))
    worker = subprocess.Popen([BINARY, "--sandbox", root])
    try:
        wait_for_socket(endpoint)
        state = request(endpoint, {"type": "status"})
        assert state["blocked"] == ["always.test"]
        assert "break.test" not in hosts.read_text()
        monitor = {"type": "monitorStatus", "revision": state["monitorRevision"]}
        time.sleep(max(0, end + 0.35 - time.time()))
        assert "break.test" in hosts.read_text(), "protection did not resume autonomously"
        resumed = request(endpoint, monitor)
        assert "break.test" in resumed["blocked"]
        monitor["revision"] = resumed["monitorRevision"]
        before = balances.stat().st_mtime_ns
        request(endpoint, {"type": "dailyUsageSample", "targets": [], "eligible": False})
        assert balances.stat().st_mtime_ns == before, "idle sampling rewrote a balance"
        sample = {"type": "dailyUsageSample", "targets": ["limited.test"], "eligible": True}
        request(endpoint, sample)
        time.sleep(0.05)
        assert request(endpoint, sample)["exhausted"] == ["limited.test"]
        assert "limited.test" in request(endpoint, monitor)["blocked"]
        assert "limited.test" in hosts.read_text()
    finally:
        worker.terminate()
        worker.wait(timeout=4)

print("Nomore sandbox passed legacy upgrade, strict mode, real 15s foreground wait, reset, privacy/export/deletion, retention, durable writes, grant-after-commit, Task 09A allowlists, restart, timed expiry and daily balance checks.")

# Compare the two statistics buckets against a controlled activation and idle gap.
from energy import fixture

for protected in (False, True):
    with tempfile.TemporaryDirectory(prefix="nomore-usage-", dir="/tmp") as folder:
        root = Path(folder)
        (root / "hosts").write_text("127.0.0.1 localhost\n")
        (root / "rules.json").write_text(json.dumps(fixture(protected)))
        endpoint = root / "control.sock"
        worker = subprocess.Popen([BINARY, "--sandbox", root])
        try:
            wait_for_socket(endpoint)
            state = request(endpoint, dict(type="statsPrefs", collectionMode="custom",
                                           confirmChoice=True, metrics={"appUsage": True}))
            revision = state["stats"]["privacyRevision"]
            def activate(bundle):
                result = request(endpoint, dict(type="appUsageSample", bundleId=bundle,
                                 eligible=bool(bundle), privacyRevision=revision, activationAgeMs=0))
                assert result["ok"]

            def summary():
                return request(endpoint, dict(type="appUsageSummary", days=7))["usage"]

            activate("com.example.test")
            time.sleep(0.15)
            activate("com.example.unlisted")
            activate(None)
            saved = summary()
            assert len(saved["apps"]) == 1 and saved["apps"][0]["visits"] == 1
            duration = saved["apps"][0]["foregroundMs"]
            assert 120 <= duration < 2000, duration
            assert saved["comparison"][int(protected)]["appMs"] == duration
            assert saved["comparison"][int(not protected)]["observedMs"] == 0
            assert sum(sum(day["hours"]) for day in saved["days"]) == 1
            assert request(endpoint, dict(type="performanceSample"))["memoryBytes"] > 0
            time.sleep(0.1)
            assert saved == summary()
            request(endpoint, dict(type="statsPrefs", paused=True, confirmChoice=True))
            activate("com.example.test")
            assert saved == summary(), "paused collection accepted a stale sample"
        finally:
            worker.terminate()
            worker.wait(timeout=4)
print("Passed event-based time, visits, idle gap, privacy pause and both protection buckets.")
