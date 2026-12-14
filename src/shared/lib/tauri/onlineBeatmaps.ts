import type { BeatmapCalculationRequest, BeatmapCalculationResult, BeatmapDownloadJob, BeatmapDownloadJobRequest, BeatmapDownloadProgress, BeatmapDownloadRequest, BeatmapDownloadResult, BeatmapOpenResult, BeatmapSourceStatus, CollectedBeatmapsets, MusicPlaylist, NeteasePlaylist, OnlineBeatmapSearchQuery, OnlineBeatmapSearchResponse, OnlineBeatmapset, OsuClient } from "../../types/osu";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { call, isTauri } from "./invoke";

// onlineBeatmaps 域的 Tauri 命令适配（从 lib/tauri.ts 拆分，desktopApi 组合导出不变）。
export const onlineBeatmapsApi = {
  searchOnlineBeatmapsets: (query: OnlineBeatmapSearchQuery) =>
    call<OnlineBeatmapSearchResponse>("search_online_beatmapsets", { query }),

  collectOnlineBeatmapsets: (
    query: OnlineBeatmapSearchQuery,
    limit: number,
  ) =>
    call<CollectedBeatmapsets>("collect_online_beatmapsets", { query, limit }),

  getOnlineBeatmapset: (beatmapsetId: number) =>
    call<OnlineBeatmapset>("get_online_beatmapset", { beatmapsetId }),

  getOnlineBeatmapBackground: (beatmapsetId: number) =>
    call<string | null>("get_online_beatmap_background", { beatmapsetId }),

  getOnlineBeatmap: (beatmapId: number) =>
    call<Record<string, unknown>>("get_online_beatmap", { beatmapId }),

  getOnlineBeatmapProviderStatus: () =>
    call<BeatmapSourceStatus[]>("get_online_beatmap_provider_status"),

  calculateBeatmapPp: (request: BeatmapCalculationRequest) =>
    call<BeatmapCalculationResult>("calculate_beatmap_pp", { request }),

  submitBeatmapDownload: (request: BeatmapDownloadJobRequest) =>
    call<BeatmapDownloadJob>("submit_beatmap_download", { request }),

  getBeatmapDownloadJobs: () => call<BeatmapDownloadJob[]>("beatmap_download_jobs"),
  getBeatmapDownloadDefaultDirectory: () => call<string | null>("beatmap_download_default_directory"),
  cancelBeatmapDownloadJob: (id: number) => call<void>("cancel_beatmap_download_job", { id }),
  prepareBeatmapDownloadRetry: (id: number) => call<BeatmapDownloadJobRequest>("prepare_beatmap_download_retry", { id }),
  onBeatmapDownloadJob: async (handler: (job: BeatmapDownloadJob) => void): Promise<UnlistenFn> => {
    if (!isTauri()) return () => undefined;
    return listen<BeatmapDownloadJob>("beatmap-download-job", (event) => handler(event.payload));
  },

  downloadOnlineBeatmapsets: (request: BeatmapDownloadRequest) =>
    call<BeatmapDownloadResult>("download_online_beatmapsets", { request }),

  fetchNeteasePlaylist: (playlistId: string) =>
    call<NeteasePlaylist>("fetch_netease_playlist", { playlistId }),

  fetchMusicPlaylist: (link: string) =>
    call<MusicPlaylist>("fetch_music_playlist", { link }),

  openDownloadedPath: (path: string) => call<void>("open_downloaded_path", { path }),

  openBeatmapFiles: (client: OsuClient, archivePaths: string[]) =>
    call<BeatmapOpenResult>("open_beatmap_files", { client, archivePaths }),

  onBeatmapDownloadProgress: async (
    handler: (progress: BeatmapDownloadProgress) => void,
  ): Promise<UnlistenFn> => {
    if (!isTauri()) return () => undefined;
    return listen<BeatmapDownloadProgress>(
      "beatmap-download-progress",
      (event) => handler(event.payload),
    );
  },
};
