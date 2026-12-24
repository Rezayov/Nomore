// Display the two processes separately so a helper restart never creates a
// negative rate and the main app's footprint isn't mistaken for a system total.
export function rates(first, last, ms) {
  if (!first || !last || first.pid !== last.pid || !(ms > 0)) return null;
  const delta = key => last[key] - first[key];
  if (!["cpuUs", "wakeups", "writes"].every(k => delta(k) >= 0)) return null;
  return {
    cpu: (delta("cpuUs") / (ms * 10)).toFixed(2) + "%",
    ram: (last.memoryBytes / 1048576).toFixed(1) + " MiB",
    wakes: String(delta("wakeups")),
    writes: (delta("writes") / 1024).toFixed(1) + " KiB",
  };
}
