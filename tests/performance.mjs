import test from "node:test";
import assert from "node:assert/strict";
import { rates } from "../ui/performance.mjs";

test("performance sample normalizes elapsed time to one CPU core", () => {
  const first = { pid: 3, cpuUs: 600, writes: 1024, wakeups: 1 };
  const last = { pid: 3, cpuUs: 50600, writes: 3072, wakeups: 4, memoryBytes: 10485760 };
  assert.deepEqual(rates(first, last, 5000), {cpu:"1.00%", ram:"10.0 MiB", wakes:"3", writes:"2.0 KiB"});
  assert.equal(rates(first, null, 5000), null);
  assert.equal(rates(first, {...last, pid:4}, 5000), null);
  assert.equal(rates(last, first, 5000), null);
  assert.equal(rates(first, last, 0), null);
});
