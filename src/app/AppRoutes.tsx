import { lazy, Suspense, useEffect, useState } from "react";
import { Navigate, Route, Routes, useLocation, useNavigate, useSearchParams, type Location } from "react-router-dom";
import { isOverlayRoute, RouteOverlayContext } from "./routeOverlay";
import { AppShell } from "./AppShell";
import { AppLoading } from "./AppLoading";

// Keep feature bundles at the route boundary: the shell becomes interactive
// without eagerly loading charts, local scans, and tooling screens.
const DataCenterPage = lazy(() => import("../features/profile/DataCenterPage").then((module) => ({ default: module.DataCenterPage })));
const OverviewPage = lazy(() => import("../features/profile/OverviewPage").then((module) => ({ default: module.OverviewPage })));
const ProfileDetailsPage = lazy(() => import("../features/profile/ProfileDetailsPage").then((module) => ({ default: module.ProfileDetailsPage })));
const MedalsPage = lazy(() => import("../features/profile/MedalsPage").then((module) => ({ default: module.MedalsPage })));
const CareerPage = lazy(() => import("../features/profile/CareerPage").then((module) => ({ default: module.CareerPage })));
const ScoresPage = lazy(() => import("../features/scores/ScoresPage").then((module) => ({ default: module.ScoresPage })));
const OnlineBeatmapsPage = lazy(() => import("../features/online-beatmaps/OnlineBeatmapsPage").then((module) => ({ default: module.OnlineBeatmapsPage })));
const PlaylistImportPage = lazy(() => import("../features/online-beatmaps/PlaylistImportPage"));
const SimilarBeatmapsPage = lazy(() => import("../features/similar-beatmaps/SimilarBeatmapsPage").then((module) => ({ default: module.SimilarBeatmapsPage })));
const SkillAnalysisPage = lazy(() => import("../features/skill-analysis/SkillAnalysisPage").then((module) => ({ default: module.SkillAnalysisPage })));
const LocalAnalysisPage = lazy(() => import("../features/local-analysis/LocalAnalysisPage").then((module) => ({ default: module.LocalAnalysisPage })));
const SkinWorkshopPage = lazy(() => import("../features/skin-workshop/SkinWorkshopPage").then((module) => ({ default: module.SkinWorkshopPage })));
const LocalMediaPage = lazy(() => import("../features/local-media/LocalMediaPage").then((module) => ({ default: module.LocalMediaPage })));
const ReplayRenderPage = lazy(() => import("../features/local-media/ReplayRenderPage").then((module) => ({ default: module.ReplayRenderPage })));
const SettingsPage = lazy(() => import("../features/settings/SettingsPage").then((module) => ({ default: module.SettingsPage })));
const ToolsLayout = lazy(() => import("../features/tools/ToolsLayout").then((module) => ({ default: module.ToolsLayout })));
const ToolCategoryPages = {
  game: lazy(() => import("../features/tools/ToolCategoryPages").then((module) => ({ default: module.GameToolsPage }))),
  beatmaps: lazy(() => import("../features/tools/ToolCategoryPages").then((module) => ({ default: module.BeatmapToolsPage }))),
  system: lazy(() => import("../features/tools/ToolCategoryPages").then((module) => ({ default: module.SystemToolsPage }))),
  live: lazy(() => import("../features/tools/ToolCategoryPages").then((module) => ({ default: module.LiveToolsPage }))),
};
const ViewTrainerPage = lazy(() => import("../features/view-trainer/ViewTrainerPage").then((module) => ({ default: module.ViewTrainerPage })));
const CollectionsPage = lazy(() => import("../features/collections/CollectionsPage").then((module) => ({ default: module.CollectionsPage })));
const BeatmapHubPage = lazy(() => import("../features/beatmaphub/BeatmapHubPage").then((module) => ({ default: module.BeatmapHubPage })));
const TournamentsPage = lazy(() => import("../features/community/TournamentsPage").then((module) => ({ default: module.TournamentsPage })));
const LobbiesPage = lazy(() => import("../features/community/LobbiesPage").then((module) => ({ default: module.LobbiesPage })));

function LegacyTrainerRedirect() {
  const location = useLocation();
  return <Navigate replace to={`/view-trainer${location.search}`} />;
}

function ToolsIndexRedirect() {
  const [params] = useSearchParams();
  const query = params.get("preview_bid");
  return <Navigate replace to={query ? `/tools/beatmaps?preview_bid=${encodeURIComponent(query)}` : "/tools/game"} />;
}

function TosuRedirect() {
  const location = useLocation();
  return <Navigate replace to={`/tools/live${location.search}`} />;
}

export function AppRoutes() {
  const location = useLocation();
  const navigate = useNavigate();
  const overlay = isOverlayRoute(location.pathname);
  const [history, setHistory] = useState<{ current: Location; background: Location | null; exiting: Location | null }>({
    current: location, background: null, exiting: null,
  });
  let { background, exiting } = history;
  if (history.current !== location) {
    const wasOverlay = isOverlayRoute(history.current.pathname);
    background = overlay ? (wasOverlay ? history.background : history.current) : null;
    exiting = overlay ? null : (wasOverlay ? history.current : history.exiting);
    setHistory({ current: location, background, exiting });
  }
  useEffect(() => {
    if (!exiting) return;
    // Fallback for reduced motion, suspended chunks, or an interrupted animation.
    const timeout = window.setTimeout(() => {
      setHistory((state) => state.exiting === exiting ? { ...state, exiting: null } : state);
    }, 200);
    return () => window.clearTimeout(timeout);
  }, [exiting]);
  const overlayLocation = overlay ? location : exiting;
  const fallbackLocation = { ...location, pathname: "/online/beatmaps", search: "", hash: "" };
  return (
    <Suspense fallback={<AppLoading />}>
      <Routes location={overlay ? background ?? fallbackLocation : location}>
        <Route element={<AppShell />}>
          <Route index element={<Navigate replace to="/online/beatmaps" />} />
          <Route path="/data" element={<DataCenterPage />}>
            <Route index element={<Navigate replace to="overview" />} />
            <Route path="overview" element={<OverviewPage />} />
            <Route path="scores" element={<ScoresPage />} />
            <Route path="recent" element={<ScoresPage category="recent" title="近期成绩" />} />
            <Route path="pinned" element={<ScoresPage category="pinned" title="Pinned 成绩" />} />
            <Route path="medals" element={<MedalsPage />} />
            <Route path="career" element={<Navigate replace to="/career" />} />
            <Route path="profile" element={<ProfileDetailsPage />} />
          </Route>
          <Route path="/career" element={<CareerPage />} />
          <Route path="/online/overview" element={<Navigate replace to="/data/overview" />} />
          <Route path="/online/profile" element={<Navigate replace to="/data/profile" />} />
          <Route path="/online/scores" element={<Navigate replace to="/data/scores" />} />
          <Route path="/online/beatmaps" element={<OnlineBeatmapsPage />} />
          <Route path="/playlist-import" element={<PlaylistImportPage />} />
          <Route path="/collections" element={<CollectionsPage />} />
          <Route path="/beatmaphub" element={<BeatmapHubPage />} />
          <Route path="/community/tournaments" element={<TournamentsPage />} />
          <Route path="/community/lobbies" element={<LobbiesPage />} />
          <Route path="/online/similar" element={<SimilarBeatmapsPage />} />
          <Route path="/skill-analysis" element={<SkillAnalysisPage />} />
          <Route path="/trainer" element={<LegacyTrainerRedirect />} />
          <Route path="/view-trainer" element={<ViewTrainerPage />} />
          <Route path="/local" element={<Navigate replace to="/local/maps" />} />
          <Route path="/local/maps" element={<LocalAnalysisPage section="maps" />} />
          <Route path="/local/skins" element={<SkinWorkshopPage />} />
          <Route path="/local/media" element={<LocalMediaPage />} />
          <Route path="/local/media/screenshots" element={<Navigate replace to="/local/media?type=screenshot" />} />
          <Route path="/local/media/replays" element={<Navigate replace to="/local/media?type=replay" />} />
          <Route path="/local/media/render" element={<ReplayRenderPage />} />
          <Route path="/game" element={<Navigate replace to="/online/beatmaps" />} />
          <Route path="/tools/replay-render" element={<Navigate replace to="/local/media/render" />} />
          <Route path="/tosu" element={<TosuRedirect />} />
          <Route path="*" element={<Navigate replace to="/online/beatmaps" />} />
        </Route>
      </Routes>
      {overlayLocation ? <RouteOverlayContext.Provider value={{
        open: overlay,
        close: () => { if (background) navigate(-1); else navigate("/online/beatmaps", { replace: true }); },
        finishExit: () => setHistory((state) => state.exiting === overlayLocation ? { ...state, exiting: null } : state),
      }}>
        <Suspense fallback={overlay ? <div role="status" className="fixed inset-0 z-[70] grid place-items-center bg-black/50 text-sm text-white">正在加载…</div> : null}>
          <Routes location={overlayLocation}>
            <Route path="/settings" element={<SettingsPage />} />
            <Route path="/tools" element={<ToolsLayout />}>
              <Route index element={<ToolsIndexRedirect />} />
              <Route path="game" element={<ToolCategoryPages.game />} />
              <Route path="beatmaps" element={<ToolCategoryPages.beatmaps />} />
              <Route path="system" element={<ToolCategoryPages.system />} />
              <Route path="live" element={<ToolCategoryPages.live />} />
            </Route>
          </Routes>
        </Suspense>
      </RouteOverlayContext.Provider> : null}
    </Suspense>
  );
}
