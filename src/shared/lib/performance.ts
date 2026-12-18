// Opt in before launch with localStorage["opp:performance"] = "1".
// Payloads, arguments, resource IDs and credentials are never retained.
type Sample = { kind: string; name: string; start_ms: number; duration_ms: number; outcome?: string };
type StartupSignal = "frontend_entry" | "app_shell_committed" | "database_status" | "database_gate_open"
  | "auth_status" | "auth_gate_resolved" | "online_route_ready" | "online_search_ready"
  | "online_trending_settled" | "local_index_restore_settled";
const limit = 2048;
let enabled = false;
try { enabled = localStorage.getItem("opp:performance") === "1"; } catch { /* unavailable storage */ }
const samples: Sample[] = [];
const startupSignals = new Set<StartupSignal>();
function record(sample: Sample) {
  if (samples.length === limit) samples.shift();
  samples.push(sample);
}
export function measureCommand(name: string): (outcome: "success" | "error") => void {
  if (!enabled) return () => {};
  const started = performance.now();
  return (outcome: "success" | "error") => {
    record({ kind: "ipc", name, start_ms: started, duration_ms: performance.now() - started, outcome });
  };
}
export function markStartup(name: StartupSignal, outcome?: string) {
  if (!enabled || startupSignals.has(name)) return;
  startupSignals.add(name);
  record({ kind: "startup", name, start_ms: 0, duration_ms: performance.now(), outcome });
}
if (enabled) {
  if (typeof PerformanceObserver !== "undefined" && PerformanceObserver.supportedEntryTypes.includes("longtask")) {
    const observer = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) record({ kind: "longtask", name: "main_thread", start_ms: entry.startTime, duration_ms: entry.duration });
    });
    observer.observe({ type: "longtask", buffered: true });
  }
  Object.assign(window, { oppPerformance: { snapshot: () => ({ captured_at: new Date().toISOString(), time_origin_ms: performance.timeOrigin, samples: samples.slice() }), reset: () => { samples.length = 0; startupSignals.clear(); } } });
}
