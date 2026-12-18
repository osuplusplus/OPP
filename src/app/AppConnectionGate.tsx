import { useEffect, useRef } from "react";
import { markStartup } from "../shared/lib/performance";
import { ModeProvider, useMode } from "./ModeContext";
import { DownloadDialogHost } from "../features/beatmap-downloads/DownloadDialog";
import { useSettings } from "../features/settings/api";
import { AppRoutes } from "./AppRoutes";
import { AppLoading } from "./AppLoading";
import { AuthSetup } from "../features/auth/AuthSetup";
import { useAuthStatus } from "../features/auth/api";
import { ErrorPanel } from "../shared/components/ErrorPanel";
import { TournamentPoolHost } from "../features/tournament-pools/TournamentPoolHost";
import { PlaylistImportProvider } from "../features/online-beatmaps/PlaylistImportContext";
import { useLocalArtworkSample } from "../features/local-analysis/api";
import { desktopApi, isTauri } from "../shared/lib/tauri";
import { beatmapHubAuthKey } from "../features/beatmaphub/api";
import { useQueryClient } from "@tanstack/react-query";
import { useLocation } from "react-router-dom";
import { isOnlineHome } from "./startup";
import { trendingBeatmapsetsOptions } from "../features/online-beatmaps/api";

function ConnectedApplication() {
  useLocalArtworkSample();
  return (
    <ModeProvider>
      <PlaylistImportProvider>
        <CareerBootstrap />
        <OnlineHomePrefetch />
        <AppRoutes />
        <ConnectedDownloadDialog />
        <TournamentPoolHost />
      </PlaylistImportProvider>
    </ModeProvider>
  );
}

function OnlineHomePrefetch() {
  const { ruleset, rulesetResolved } = useMode();
  const { pathname, search } = useLocation();
  const queryClient = useQueryClient();
  const onlineHome = isOnlineHome(pathname, search);
  useEffect(() => {
    if (!rulesetResolved || !onlineHome) return;
    const options = trendingBeatmapsetsOptions(ruleset);
    if (!queryClient.getQueryState(options.queryKey)) void queryClient.prefetchQuery(options);
  }, [onlineHome, queryClient, ruleset, rulesetResolved]);
  return null;
}

function ConnectedDownloadDialog() {
  const { client } = useMode();
  const settings = useSettings();
  return <DownloadDialogHost defaultClient={client} settings={settings.data} />;
}

function CareerBootstrap() {
  const { ruleset, rulesetResolved } = useMode();
  const auth = useAuthStatus();
  const queryClient = useQueryClient();
  const captured = useRef(new Set<string>());
  const captureKey = `${auth.data?.user_id ?? "unknown"}:${ruleset}`;
  useEffect(() => {
    if (!isTauri() || !rulesetResolved || !auth.data?.user_id || captured.current.has(captureKey)) return;
    captured.current.add(captureKey);
    void desktopApi.captureCareerSnapshot(ruleset).then(() => {
      void queryClient.invalidateQueries({ queryKey: ["career-calendar", ruleset] });
      void queryClient.invalidateQueries({ queryKey: ["career-status"] });
    }).catch(() => {
      void queryClient.invalidateQueries({ queryKey: ["career-calendar", ruleset] });
      void queryClient.invalidateQueries({ queryKey: ["career-status"] });
    });
  }, [auth.data?.user_id, captureKey, queryClient, ruleset, rulesetResolved]);
  return null;
}

/** Resolves desktop authentication before mounting feature routes. */
export function AppConnectionGate() {
  const auth = useAuthStatus();
  const queryClient = useQueryClient();
  const bootstrapped = useRef(false);
  const gateOutcome = auth.isPending ? null : auth.error || !auth.data ? "error" : auth.data.connected ? "connected" : "disconnected";
  useEffect(() => { if (gateOutcome) markStartup("auth_gate_resolved", gateOutcome); }, [gateOutcome]);
  useEffect(() => {
    if (!auth.data?.connected) {
      bootstrapped.current = false;
      return;
    }
    if (!isTauri() || bootstrapped.current) return;
    bootstrapped.current = true;
    void desktopApi.bootstrapBeatmapHub()
      .then(() => queryClient.invalidateQueries({ queryKey: beatmapHubAuthKey }))
      .catch(() => undefined);
  }, [auth.data?.connected, queryClient]);

  if (auth.isPending) return <AppLoading />;
  if (auth.error || !auth.data) {
    return (
      <main className="mx-auto grid min-h-screen max-w-2xl place-items-center px-8">
        <div className="w-full">
          <ErrorPanel error={auth.error} onRetry={() => auth.refetch()} />
        </div>
      </main>
    );
  }
  if (!auth.data.connected) return <AuthSetup status={auth.data} />;

  return <ConnectedApplication key={auth.data.user_id} />;
}
