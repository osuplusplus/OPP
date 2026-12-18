import type { QueryClient } from "@tanstack/react-query";
import { authStatusOptions } from "../features/auth/api";
import { localDatabaseStatusOptions } from "../features/local-database/api";
import { parseOnlineBeatmapDeepLink } from "../features/online-beatmaps/deepLink";
import { markStartup } from "../shared/lib/performance";

let onlineRoute: Promise<typeof import("../features/online-beatmaps/OnlineBeatmapsPage")> | undefined;

export function loadOnlineRoute() {
  return onlineRoute ??= import("../features/online-beatmaps/OnlineBeatmapsPage").then((module) => {
    markStartup("online_route_ready", "success");
    return module;
  }).catch((error) => {
    markStartup("online_route_ready", "error");
    onlineRoute = undefined;
    throw error;
  });
}

export function isOnlineRoute(pathname: string) {
  return pathname === "/" || pathname === "/online/beatmaps" || pathname === "/online/beatmaps/";
}

export function isOnlineHome(pathname: string, search: string) {
  if (pathname === "/") return true; // The index redirect discards its query.
  if (!isOnlineRoute(pathname)) return false;
  const params = new URLSearchParams(search);
  const { beatmapsetId, beatmapId } = parseOnlineBeatmapDeepLink(params);
  return !params.get("query")?.trim() && beatmapsetId === null && beatmapId === null;
}

/** Start independent local probes before React mounts their shared observers. */
export function startFrontendStartup(queryClient: QueryClient) {
  markStartup("frontend_entry");
  void queryClient.fetchQuery(localDatabaseStatusOptions()).then(
    (status) => markStartup("database_status", status.phase),
    () => markStartup("database_status", "error"),
  );
  void queryClient.fetchQuery(authStatusOptions()).then((status) => {
    markStartup("auth_status", status.connected ? "connected" : "disconnected");
    const pathname = window.location.hash.slice(1).split(/[?#]/, 1)[0] || "/";
    if (status.connected && isOnlineRoute(pathname)) void loadOnlineRoute().catch(() => undefined);
  }, () => markStartup("auth_status", "error"));
}
