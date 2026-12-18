import { useEffect } from "react";
import { observeLocalIndex } from "./indexCache";
import { markStartup } from "../../shared/lib/performance";
import { keepPreviousData, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { desktopApi } from "../../shared/lib/tauri";
import type {
  BeatmapQuery,
  OsuClient,
  Ruleset,
  SkinQuery,
} from "../../shared/types/osu";

export function fetchCompleteLocalSet(queryClient: QueryClient, client: OsuClient, setKey: string, ruleset: Ruleset) {
  return queryClient.fetchQuery({ queryKey: ["local-complete-set", client, setKey, ruleset], queryFn: () => desktopApi.getLocalBeatmapSet(client, setKey, ruleset), staleTime: Infinity });
}

export function pickLocalSet(query: BeatmapQuery, excludeSetKey: string | null = null) {
  return desktopApi.pickRandomLocalBeatmapSet(query, excludeSetKey);
}

export const localSourcesKey = ["local-sources"] as const;
export const localIndexStatusKey = ["local-index-status"] as const;
export const localArtworkSampleKey = ["local-artwork-sample"] as const;

/** One small sample per application session; image data is loaded only when displayed. */
export function useLocalArtworkSample() {
  const index = useLocalIndexStatus();
  return useQuery({ queryKey: localArtworkSampleKey, queryFn: desktopApi.getLocalArtworkSample,
    enabled: index.data?.phase === "ready", staleTime: Infinity, gcTime: Infinity,
    refetchOnWindowFocus: false, refetchOnReconnect: false });
}
export const localSummaryKey = (client: OsuClient) =>
  ["local-summary", client] as const;
export const localBeatmapSetsKey = (query: BeatmapQuery) =>
  ["local-beatmap-sets", query] as const;
export const localSkinsKey = (query: SkinQuery) =>
  ["local-skins", query] as const;

export function useLocalSources() {
  return useQuery({
    queryKey: localSourcesKey,
    queryFn: desktopApi.getLocalSources,
    staleTime: 30_000,
  });
}

export function useLocalIndexStatus(enabled = true) {
  const queryClient = useQueryClient();
  const result = useQuery({
    queryKey: localIndexStatusKey,
    enabled,
    refetchOnWindowFocus: true,
    refetchIntervalInBackground: false,
    networkMode: "always",
    queryFn: async () => {
      const status = await desktopApi.getLocalIndexStatus();
      if (status.phase !== "loading") {
        const failedClient = Object.values(status.clients ?? {}).some((client) => client?.restore_error);
        markStartup("local_index_restore_settled", status.phase === "error" ? "error" : failedClient ? "partial" : "ready");
      }
      return status;
    },
    refetchInterval: (query) => {
      const status = query.state.data;
      if (query.state.status === "error") return 5000;
      if (!status || status.phase === "loading") return 1000;
      const watching = Object.values(status.clients ?? {}).some((client) =>
        client?.phase === "pending" || client?.phase === "scanning",
      );
      return watching ? 500 : 5000;
    },
  });
  useEffect(() => { if (result.data) observeLocalIndex(queryClient, result.data); }, [queryClient, result.data]);
  return result;
}

export function useLocalLibraryIndex(client: OsuClient, enabled = true) {
  const statusQuery = useLocalIndexStatus(enabled);
  const status = statusQuery.data;
  const clientStatus = status?.clients?.[client];
  const restoreError = clientStatus?.restore_error || null;
  const taskError = status?.phase === "error" ? status.error ?? "本地索引恢复任务失败" : null;
  const hasIndex = Boolean(clientStatus?.last_scan_at);
  return {
    statusQuery,
    clientStatus,
    restoreError,
    taskError,
    loading: !statusQuery.error && (!status || status.phase === "loading"),
    canRead: (status?.phase === "ready" && !restoreError) || (hasIndex && (status?.phase === "ready" || status?.phase === "error")),
  };
}

export function useLocalBeatmapPresence(ids: number[], client: OsuClient | null, enabled: boolean) {
  const index = useLocalIndexStatus(enabled);
  const normalized = [...new Set(ids.filter((id) => Number.isInteger(id) && id > 0))].sort((a, b) => a - b);
  return useQuery({
    // 索引就绪阶段进 key 即可:数据新鲜度由 observeLocalIndex 在
    // last_scan_at revision 变化时失效驱动,无需定时轮询全量重查。
    queryKey: ["local-beatmap-presence", client, normalized, index.data?.phase],
    queryFn: async () => {
      const results = [];
      for (let start = 0; start < normalized.length; start += 1000) {
        results.push(...await desktopApi.queryLocalBeatmapPresence(normalized.slice(start, start + 1000), client));
      }
      return results;
    },
    enabled: enabled && normalized.length > 0 && index.data?.phase === "ready",
    staleTime: 60_000,
  });
}

export function useLocalLibrarySummary(client: OsuClient) {
  const index = useLocalLibraryIndex(client);
  const summaryQuery = useQuery({
    queryKey: localSummaryKey(client),
    queryFn: () => desktopApi.getLocalSummary(client),
    enabled: index.canRead,
    staleTime: 30_000,
  });
  return { ...index, summaryQuery };
}

export function useLocalBeatmapSets(query: BeatmapQuery, enabled: boolean) {
  return useQuery({
    queryKey: localBeatmapSetsKey(query),
    queryFn: () => desktopApi.queryLocalBeatmapSets(query),
    enabled,
    placeholderData: keepPreviousData,
  });
}

export function useLocalBeatmapBackground(
  client: OsuClient,
  resourceId: string | null,
  size: "thumbnail" | "stage" = "thumbnail",
) {
  return useQuery({
    queryKey: ["local-beatmap-background", client, resourceId, size],
    queryFn: () => desktopApi.getLocalBeatmapBackground(client, resourceId!, size),
    enabled: Boolean(resourceId),
    staleTime: Number.POSITIVE_INFINITY,
  });
}

export function useLocalSkins(query: SkinQuery, enabled: boolean) {
  return useQuery({
    queryKey: localSkinsKey(query),
    queryFn: () => desktopApi.queryLocalSkins(query),
    enabled,
    placeholderData: keepPreviousData,
  });
}

export function useLocalBeatmapDetail(
  client: OsuClient,
  resourceId: string | null,
) {
  return useQuery({
    queryKey: ["local-beatmap-detail", client, resourceId],
    queryFn: () => desktopApi.getLocalBeatmapDetail(client, resourceId!),
    enabled: Boolean(resourceId),
  });
}

export function useLocalSkinDetail(
  client: OsuClient,
  resourceId: string | null,
) {
  return useQuery({
    queryKey: ["local-skin-detail", client, resourceId],
    queryFn: () => desktopApi.getLocalSkinDetail(client, resourceId!),
    enabled: Boolean(resourceId),
  });
}

export function useLocalSkinPreview(
  client: OsuClient,
  resourceId: string | null,
) {
  return useQuery({
    queryKey: ["local-skin-preview", client, resourceId],
    queryFn: () => desktopApi.getLocalSkinPreview(client, resourceId!),
    enabled: Boolean(resourceId),
  });
}

export function useLocalSkinAsset(
  client: OsuClient,
  skinResourceId: string | null,
  assetResourceId: string | null,
  enabled = true,
) {
  return useQuery({
    queryKey: [
      "local-skin-asset",
      client,
      skinResourceId,
      assetResourceId,
    ],
    queryFn: () =>
      desktopApi.getLocalSkinAsset(
        client,
        skinResourceId!,
        assetResourceId!,
      ),
    enabled:
      enabled && Boolean(skinResourceId) && Boolean(assetResourceId),
    staleTime: Number.POSITIVE_INFINITY,
  });
}
