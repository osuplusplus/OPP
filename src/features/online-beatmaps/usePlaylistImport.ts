import { useCallback, useEffect, useRef, useState } from "react";
import { desktopApi } from "../../shared/lib/tauri";
import { errorMessage } from "../../shared/lib/format";
import type {
  CommandError,
  OnlineBeatmapSearchQuery,
  OnlineBeatmapset,
  Ruleset,
} from "../../shared/types/osu";
import {
  DEFAULT_PLAYLIST_STATUS_SCOPE,
  buildPlaylistSearchPlans,
  matchesStatusScope,
  pickBestCandidate,
  type PlaylistEntry,
  type PlaylistStatusScope,
} from "./playlistModel";
import {
  MAX_CONSECUTIVE_FAILURES,
  MAX_RATE_LIMIT_HITS,
  RATE_LIMIT_COOLDOWN_MS,
  applySearchResult,
  createRows,
  entriesFromTracks,
  isRateLimitError,
  markRowFailed,
  markRowSearching,
  playlistSourceLabel,
  resolvePlaylistInput,
  type PlaylistInputMode,
  type PlaylistRow,
} from "./playlistImportModel";

/**
 * 歌单导入的编排层：负责拉歌单、逐首搜索、会话级查询去重缓存、限流退避与进度维护。
 *
 * 匹配与状态迁移都在 `playlistImportModel.ts` 里以纯函数实现，这里只处理副作用。
 */

export type PlaylistImportPhase = "idle" | "loading" | "searching" | "done";

/** 3 路并发在 osu! 1200 次/分钟限流口径下兼顾速度与稳定性。 */
const SEARCH_CONCURRENCY = 3;

/** 单次 429 退避基数：生产环境 1.5s 起步（上限 5s），测试环境 10ms 避免拖慢回归。 */
const RATE_LIMIT_BACKOFF_BASE_MS = import.meta.env.MODE === "test" ? 10 : 1500;
const RATE_LIMIT_BACKOFF_MAX_MS = 5000;

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms));
}

function queryCacheKey(query: OnlineBeatmapSearchQuery): string {
  return [
    query.ruleset ?? "all",
    query.status,
    query.sort,
    query.query.trim().toLowerCase(),
    query.title.trim().toLowerCase(),
    query.title_unicode.trim().toLowerCase(),
    query.artist.trim().toLowerCase(),
  ].join("|");
}

function retryDelayMs(caught: unknown, hits: number): number {
  const retryAfter = (caught as CommandError | null)?.retry_after_seconds;
  if (typeof retryAfter === "number" && Number.isFinite(retryAfter) && retryAfter > 0) {
    return Math.min(RATE_LIMIT_BACKOFF_MAX_MS, Math.round(retryAfter * 1000));
  }
  return Math.min(RATE_LIMIT_BACKOFF_MAX_MS, RATE_LIMIT_BACKOFF_BASE_MS * hits);
}

/** 固定并发的任务池：按顺序取任务，任何一个失败都不影响其它任务继续。 */
async function runPool<T>(
  items: T[],
  limit: number,
  worker: (item: T) => Promise<void>,
): Promise<void> {
  let cursor = 0;
  const runners = Array.from({ length: Math.min(limit, items.length) }, async () => {
    while (cursor < items.length) {
      const item = items[cursor];
      cursor += 1;
      await worker(item);
    }
  });
  await Promise.all(runners);
}

export type PlaylistStopReason = "rate-limit" | "network" | "manual";

export interface PlaylistStartOptions {
  inputMode?: PlaylistInputMode;
  /** 本次搜索使用的模式；`null` 表示不限制单模式（多模式写入时跨模式召回）。 */
  searchRuleset?: Ruleset | null;
  /** 可覆盖当前收录状态范围。 */
  statusScope?: PlaylistStatusScope;
  /** 可覆盖是否启用第 5 级宽松自由文本兜底（默认 false）。 */
  allowFreeTextFallback?: boolean;
}

export function usePlaylistImport(ruleset: Ruleset) {
  const [rows, setRows] = useState<PlaylistRow[]>([]);
  const [phase, setPhase] = useState<PlaylistImportPhase>("idle");
  const [playlistName, setPlaylistName] = useState<string | null>(null);
  const [sourceLabel, setSourceLabel] = useState<string | null>(null);
  const [declaredTotal, setDeclaredTotal] = useState<number | null>(null);
  const [unavailableCount, setUnavailableCount] = useState(0);
  const [error, setError] = useState<string | null>(null);
  /** 本轮已发出的真实网络请求数（命中会话缓存不计入）。 */
  const [requestCount, setRequestCount] = useState(0);
  const [stopReason, setStopReason] = useState<PlaylistStopReason | null>(null);
  const [cooldownLeft, setCooldownLeft] = useState(0);
  /** 收录状态范围：默认 Ranked + Loved（leaderboard），允许切换仅 Ranked 或全部状态。 */
  const [statusScope, setStatusScope] = useState<PlaylistStatusScope>(DEFAULT_PLAYLIST_STATUS_SCOPE);
  /** 第 5 级宽松自由文本兜底：按产品约定默认关闭。 */
  const [allowFreeTextFallback, setAllowFreeTextFallback] = useState(false);

  /** 运行令牌。每次开始或取消都会自增，拦截迟到的异步回调。 */
  const runRef = useRef(0);
  const requestRef = useRef(0);
  const failureRef = useRef(0);
  const rateLimitRef = useRef(0);
  const stopRef = useRef(false);
  /** 本次搜索生效的参数快照，供 `resume` / `retryRow` 保持一致。 */
  const activeSearchRef = useRef<{
    ruleset: Ruleset | null;
    statusScope: PlaylistStatusScope;
    allowFreeTextFallback: boolean;
  }>({
    ruleset,
    statusScope: DEFAULT_PLAYLIST_STATUS_SCOPE,
    allowFreeTextFallback: false,
  });
  /** 会话级查询缓存 & 在途请求复用：同一歌单内相同查询零重复网络开销。 */
  const queryCacheRef = useRef<Map<string, Promise<OnlineBeatmapset[]>>>(new Map());

  const halt = useCallback(
    (reason: PlaylistStopReason, message: string, cooldownMs = 0) => {
      stopRef.current = true;
      setStopReason(reason);
      if (cooldownMs > 0) setCooldownLeft(Math.ceil(cooldownMs / 1000));
      setError(message);
      setPhase("done");
      setRows((current) =>
        current.map((row) => (row.status === "searching" ? { ...row, status: "pending" } : row)),
      );
    },
    [],
  );

  /** 每秒把冷却减一，减到 0 按钮自动恢复可用。 */
  useEffect(() => {
    if (cooldownLeft <= 0) return;
    const timer = window.setTimeout(() => setCooldownLeft((value) => Math.max(0, value - 1)), 1000);
    return () => window.clearTimeout(timer);
  }, [cooldownLeft]);

  /**
   * 发起单次查询（带会话缓存与在途复用）。
   * 仅真实发起网络请求时递增 `requestCount`；失败时移除缓存条目，不阻断后续重试。
   */
  const executeQuery = useCallback(
    async (query: OnlineBeatmapSearchQuery, token: number): Promise<OnlineBeatmapset[]> => {
      const key = queryCacheKey(query);
      const cached = queryCacheRef.current.get(key);
      if (cached) return cached;

      const pending = desktopApi
        .searchOnlineBeatmapsets(query)
        .then((page) => {
          if (token === runRef.current) {
            requestRef.current += 1;
            setRequestCount(requestRef.current);
          }
          return page.beatmapsets ?? [];
        })
        .catch((caught) => {
          if (token === runRef.current) {
            requestRef.current += 1;
            setRequestCount(requestRef.current);
          }
          if (queryCacheRef.current.get(key) === pending) {
            queryCacheRef.current.delete(key);
          }
          throw caught;
        });

      queryCacheRef.current.set(key, pending);
      return pending;
    },
    [],
  );

  /**
   * 逐级搜索一首歌：按“精确 → 别名替换 → 宽松”依次尝试，首次拿到可信匹配即停。
   * 多级结果按 `beatmapset.id` 去重合并；偶发单次 429 先短暂退避再重试当前级一次。
   */
  const searchOne = useCallback(
    async (row: PlaylistRow, token: number) => {
      const active = activeSearchRef.current;
      const plans = buildPlaylistSearchPlans(row.entry, active.ruleset, {
        statusScope: active.statusScope,
        allowFreeTextFallback: active.allowFreeTextFallback,
      });
      const collectedMap = new Map<number, OnlineBeatmapset>();
      let lastError: unknown = null;

      for (const plan of plans) {
        if (token !== runRef.current || stopRef.current) return;
        let retriedOnRateLimit = false;
        for (;;) {
          if (token !== runRef.current || stopRef.current) return;
          try {
            const beatmapsets = await executeQuery(plan.query, token);
            if (token !== runRef.current || stopRef.current) return;
            failureRef.current = 0;
            rateLimitRef.current = 0;
            for (const set of beatmapsets) {
              if (!collectedMap.has(set.id)) collectedMap.set(set.id, set);
            }
            const collected = [...collectedMap.values()];
            const confident = pickBestCandidate(
              row.entry,
              collected.filter((set) => matchesStatusScope(set.status, active.statusScope)),
              { statusScope: active.statusScope },
            );
            if (confident) {
              setRows((current) =>
                applySearchResult(current, row.key, collected, { statusScope: active.statusScope }),
              );
              return;
            }
            break;
          } catch (caught) {
            if (token !== runRef.current || stopRef.current) return;
            lastError = caught;
            const message = errorMessage(caught);
            if (isRateLimitError(message)) {
              rateLimitRef.current += 1;
              if (rateLimitRef.current >= MAX_RATE_LIMIT_HITS) {
                halt(
                  "rate-limit",
                  `osu! 接口连续 ${MAX_RATE_LIMIT_HITS} 次返回“请求过于频繁”（429），这一分钟的额度已经用完。已完成的匹配结果保留，等 ${Math.round(RATE_LIMIT_COOLDOWN_MS / 1000)} 秒后点击“继续导入”即可接着搜索。`,
                  RATE_LIMIT_COOLDOWN_MS,
                );
                return;
              }
              // 单次偶发 429：短暂退避后重试当前级别一次，避免直接丢级或并发继续撞限流。
              await sleep(retryDelayMs(caught, rateLimitRef.current));
              if (!retriedOnRateLimit) {
                retriedOnRateLimit = true;
                continue;
              }
              break;
            }
            rateLimitRef.current = 0;
            failureRef.current += 1;
            if (failureRef.current >= MAX_CONSECUTIVE_FAILURES) {
              halt(
                "network",
                `连续 ${MAX_CONSECUTIVE_FAILURES} 次请求失败，已暂停核对，避免继续发出注定失败的请求。请检查网络或代理后点击“继续导入”重试。最后一次错误：${message}`,
              );
              return;
            }
            break;
          }
        }
      }

      if (token !== runRef.current) return;
      const collected = [...collectedMap.values()];
      if (collected.length) {
        setRows((current) =>
          applySearchResult(current, row.key, collected, { statusScope: active.statusScope }),
        );
        return;
      }
      setRows((current) =>
        lastError
          ? markRowFailed(current, row.key, errorMessage(lastError))
          : applySearchResult(current, row.key, [], { statusScope: active.statusScope }),
      );
    },
    [executeQuery, halt],
  );

  const searchAll = useCallback(
    async (initial: PlaylistRow[], token: number) => {
      await runPool(initial, SEARCH_CONCURRENCY, async (row) => {
        if (token !== runRef.current || stopRef.current) return;
        setRows((current) => markRowSearching(current, row.key));
        await searchOne(row, token);
      });
      if (token !== runRef.current) return;
      if (stopRef.current) {
        setRows((current) =>
          current.map((row) => (row.status === "searching" ? { ...row, status: "pending" } : row)),
        );
      }
      setPhase("done");
    },
    [searchOne],
  );

  const start = useCallback(
    async (input: string, options?: PlaylistStartOptions) => {
      const resolved = resolvePlaylistInput(input, options?.inputMode);
      if (resolved.kind === "empty") {
        setError(options?.inputMode === "link"
          ? "没有找到歌单链接。请粘贴公开歌单的分享链接，或切换到曲目列表。"
          : "没解析出任何曲目。请每行填写一首“歌名 - 歌手”。");
        return;
      }
      const effectiveStatus = options?.statusScope ?? statusScope;
      const effectiveFreeText = options?.allowFreeTextFallback ?? allowFreeTextFallback;
      const effectiveRuleset = options && "searchRuleset" in options ? (options.searchRuleset ?? null) : ruleset;

      activeSearchRef.current = {
        ruleset: effectiveRuleset,
        statusScope: effectiveStatus,
        allowFreeTextFallback: effectiveFreeText,
      };
      queryCacheRef.current.clear();

      const token = runRef.current + 1;
      runRef.current = token;
      stopRef.current = false;
      requestRef.current = 0;
      failureRef.current = 0;
      rateLimitRef.current = 0;
      setRequestCount(0);
      setStopReason(null);
      setCooldownLeft(0);
      setError(null);
      setRows([]);
      setPlaylistName(null);
      setSourceLabel(null);
      setDeclaredTotal(null);
      setUnavailableCount(0);
      setPhase("loading");

      let entries: PlaylistEntry[];
      if (resolved.kind !== "text") {
        try {
          const playlist = await (resolved.kind === "link"
            ? desktopApi.fetchMusicPlaylist(resolved.link)
            : desktopApi.fetchNeteasePlaylist(resolved.playlistId));
          if (token !== runRef.current) return;
          entries = entriesFromTracks(playlist.tracks);
          setPlaylistName(playlist.name || null);
          setDeclaredTotal(playlist.total || null);
          setUnavailableCount(playlist.unavailable_count);
        } catch (caught) {
          if (token !== runRef.current) return;
          setError(errorMessage(caught));
          setPhase("idle");
          return;
        }
        if (!entries.length) {
          setError("这个歌单里没有可读取的曲目。");
          setPhase("idle");
          return;
        }
      } else {
        entries = resolved.entries;
      }

      const initial = createRows(entries);
      setSourceLabel(playlistSourceLabel(resolved));
      setRows(initial);
      setPhase("searching");
      await searchAll(initial, token);
    },
    [allowFreeTextFallback, ruleset, searchAll, statusScope],
  );

  /** 重试单首（搜索失败的项），沿用本次会话参数并走完整降级链。 */
  const retryRow = useCallback(
    async (key: string) => {
      const row = rows.find((item) => item.key === key);
      if (!row || row.status !== "failed" || stopRef.current) return;
      const token = runRef.current;
      setRows((current) => markRowSearching(current, key));
      await searchOne(row, token);
    },
    [rows, searchOne],
  );

  /** 取消当前这一轮：迟到的结果会被令牌拦掉，已出的结果保留。 */
  const cancel = useCallback(() => {
    runRef.current += 1;
    setStopReason("manual");
    setPhase("done");
    setRows((current) => current.map((row) => (row.status === "searching" ? { ...row, status: "pending" } : row)));
  }, []);

  /** 继续导入：只重跑还没出结果的行，已完成的匹配原样保留。 */
  const resume = useCallback(async () => {
    const targets = rows.filter((row) => row.status === "pending" || row.status === "failed");
    if (!targets.length) return;
    if (cooldownLeft > 0) {
      setError(`接口仍在限流，请再等 ${cooldownLeft} 秒后点击“继续导入”。`);
      return;
    }
    const token = runRef.current + 1;
    runRef.current = token;
    stopRef.current = false;
    failureRef.current = 0;
    rateLimitRef.current = 0;
    setStopReason(null);
    setCooldownLeft(0);
    setError(null);
    setPhase("searching");
    await searchAll(targets, token);
  }, [rows, cooldownLeft, searchAll]);

  const reset = useCallback(() => {
    runRef.current += 1;
    stopRef.current = true;
    requestRef.current = 0;
    failureRef.current = 0;
    rateLimitRef.current = 0;
    queryCacheRef.current.clear();
    setRequestCount(0);
    setStopReason(null);
    setCooldownLeft(0);
    setRows([]);
    setPhase("idle");
    setPlaylistName(null);
    setSourceLabel(null);
    setDeclaredTotal(null);
    setUnavailableCount(0);
    setError(null);
  }, []);

  return {
    rows,
    setRows,
    phase,
    playlistName,
    sourceLabel,
    declaredTotal,
    unavailableCount,
    error,
    setError,
    requestCount,
    stopReason,
    cooldownLeft,
    statusScope,
    setStatusScope,
    allowFreeTextFallback,
    setAllowFreeTextFallback,
    start,
    retryRow,
    resume,
    cancel,
    reset,
  };
}
