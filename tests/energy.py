"""Compare packaged macOS helpers using synthetic rules and private hosts files.

Run after packaging with python3 tests/energy.py [--baseline /path/to/old/fokus-helper].
Use --paced for the menu and recovery timers. The benchmark measures helper CPU.
"""
import argparse
from datetime import date
import json
from pathlib import Path
import resource
import socket
import subprocess
import tempfile
import time


def fixture(scheduled):
    groups = []
    for i, size in enumerate([22, 22, 21, 33, 33], start=1):
        groups.append(dict(id=i, name=f"Group {i}", enabled=True,
                           sites=[f"site-{i}-{n}.test" for n in range(size)],
                           apps=[dict(id="com.example.test", name="Test")] if i == 1 else []))
    today = date.today().weekday()
    schedule = dict(id="study", name="Study",
                    days=[dict(enabled=(d - today) % 7 in (6, 0, 1), allDay=True)
                          for d in range(7)],
                    assignments=[dict(groupId=g, profileId="wait") for g in (1, 2, 3)])
    return dict(schemaVersion=2, strictMode=True, groups=groups,
                profiles=[dict(id="wait", name="Wait", mode="reducer",
                               steps=[dict(id="w", kind="wait", durationSecs=15)])],
                focusTimes=[schedule] if scheduled else [],
                schedule=dict(enabled=False, start=540, end=1020, days=[0]),
                sites=[], focusUntil=0, breakUntil=0, siteBreaks={})


def cpu_time():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def measure(binary, rules, cycles, candidate, paced):
    with tempfile.TemporaryDirectory(prefix="nomore-perf-", dir="/tmp") as folder:
        root = Path(folder)
        (root / "hosts").write_text("127.0.0.1 localhost\n")
        (root / "rules.json").write_text(json.dumps(rules))
        endpoint = root / "control.sock"

        def call(kind, **kwargs):
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(15)
                client.connect(str(endpoint))
                client.sendall(json.dumps(dict(type=kind, **kwargs)).encode())
                client.shutdown(socket.SHUT_WR)
                data = client.makefile("rb").read()
                reply = json.loads(data)
                assert "error" not in reply, reply.get("error")
                return reply, len(data)

        start_cpu = cpu_time()
        worker = subprocess.Popen([binary, "--sandbox", root])
        try:
            for _ in range(300):
                if endpoint.exists():
                    break
                assert worker.poll() is None, "helper exited during setup"
                time.sleep(0.02)
            initial, _ = call("status")
            state, _ = call("statsPrefs", collectionMode="custom", confirmChoice=True,
                            metrics=dict(appUsage=True))
            assert state["stats"]["metrics"]["appUsage"]
            assert state["problem"] is None and len(state["resolvedTargets"]) == 132
            active = bool(rules["focusTimes"])
            assert state["strictActive"] == active
            assert len(state["blocked"]) == (65 if active else 0)
            assert len(state["blockedApps"]) == int(active)
            if candidate:
                # Preference edits invalidate even when the rules are identical.
                changed, _ = call("monitorStatus", revision=initial["monitorRevision"])
                assert changed["monitorRevision"] == state["monitorRevision"]
            size = hits = 0
            start = time.perf_counter()
            recovery_interval = 5 if active else 20
            for tick in range(cycles * 3):
                if tick % 3 and (not paced or tick % recovery_interval):
                    continue
                if paced:
                    time.sleep(max(0, start + tick - time.perf_counter()))
                if tick % 3 == 0:
                    if candidate:
                        reply, n = call("monitorStatus", revision=state["monitorRevision"])
                    else:
                        reply, n = call("status")
                    size += n
                    if reply.get("unchanged"):
                        hits += 1
                    else:
                        assert reply["resolvedTargets"] == state["resolvedTargets"]
                        state = reply
                    # Send the same sample to both helpers even though the new
                    # app can skip repeated ineligible samples while idle.
                    sample, _ = call("appUsageSample", eligible=False,
                                     privacyRevision=state["stats"]["privacyRevision"])
                    assert sample["ok"]
                if not paced or tick % recovery_interval == 0:
                    strict, _ = call("strictStatus")
                    assert strict == {key: state[key] for key in
                                      ("strictActive", "strictUntil", "strictContinuous")}
            if paced:
                time.sleep(max(0, start + cycles * 3 - time.perf_counter()))
            elapsed = time.perf_counter() - start
            if candidate:
                assert hits >= cycles - 1 - int(elapsed // 60), "unexpected cache misses"
            final, _ = call("status")
            keys = ("blocked", "blockedApps", "coverage", "nextRuleChange", "strictActive",
                    "strictUntil", "strictContinuous", "resolvedTargets", "transition")
            assert all(initial[k] == final[k] for k in keys)
        finally:
            worker.terminate()
            worker.wait(timeout=5)
        cpu = cpu_time() - start_cpu
        print(f"{binary}: {cpu * 1000:.1f} ms helper CPU including startup, "
              f"{elapsed * 1000:.1f} ms polling wall time, {size:,} status bytes")
        # Protocol 12 removed redundant copies of the profile body. Winner
        # identity, revision and all other decision fields must still match.
        for target in final["resolvedTargets"]:
            target.pop("winningProfileSnapshot", None)
        return {k: final[k] for k in keys}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--candidate", type=Path,
                        default=Path("dist/Nomore.app/Contents/MacOS/fokus-helper"))
    parser.add_argument("--cycles", type=int, default=10)
    parser.add_argument("--paced", action="store_true",
                        help="poll every 3 seconds and check recovery every 5 or 20 seconds")
    args = parser.parse_args()
    for scheduled in (False, True):
        print(f"{args.cycles} cycles, 132 targets, {'Strict schedule' if scheduled else 'no session'}")
        rules = fixture(scheduled)
        if args.baseline:
            reference = measure(args.baseline, rules, args.cycles, False, args.paced)
        result = measure(args.candidate, rules, args.cycles, True, args.paced)
        if args.baseline:
            assert result == reference, "enforcement or transitions differ from baseline"
