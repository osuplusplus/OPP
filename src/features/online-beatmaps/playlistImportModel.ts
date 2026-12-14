import type {
  CollectionCandidate,
  OnlineBeatmapset,
  Ruleset,
} from "../../shared/types/osu";
import {
  dedupeBeatmapsets,
  matchesStatusScope,
  parsePlaylistText,
  pickBestCandidate,
  rankCandidates,
  resolveStatusScope,
  type PickOptions,
  type PlaylistCandidate,
  type PlaylistEntry,
} from "./playlistModel";

/**
 * 复核界面的纯状态逻辑。
 *
 * 这里不依赖 React、Tauri 与网络：把「一次搜索结果如何变成一行复核记录」「用户改选
 * 之后状态怎么变」「最终写出哪些 CollectionCandidate」都写成纯函数，便于直接单元测试。
 * 真正的搜索与拉歌单由 `usePlaylistImport` 负责。
 */

/** 换选下拉里最多列出几个候选。太多会让界面变成第二个搜索结果页。 */
export const ALTERNATIVE_LIMIT = 5;

/**
 * osu! API v2 的限流口径是每客户端每分钟约 1200 次。
 *
 * 换算下来是 20 次/秒的余量。本功能单首最多 3 次请求（三级降级），
 * 一张 58 首的歌单最坏情况 174 次——即使全部走满降级链，也只占约 15% 的额度。
 */
export const OSU_RATE_LIMIT_PER_MINUTE = 1200;

/**
 * 连续多少次「请求过于频繁」才停止核对。
 *
 * 不设请求总数上限：一个 300 首的歌单走满三级降级就可能要 900 次，卡在 600 会让
 * 用户在进度一半时被迫从头再来。真正该停的信号是接口拒绝服务，而不是「数字到了」。
 *
 * 单次 429 也不足以断定额度用尽——并发下的偶发限流放过一次就过去了。连着 3 次仍然
 * 被挡，才说明这一分钟的额度确实用完，继续发只会白白消耗。
 */
export const MAX_RATE_LIMIT_HITS = 3;

/**
 * 被限流后建议等待多久再继续。
 *
 * osu! 的限流窗口是一分钟。这段时间内「继续导入」按钮禁用并倒计时，
 * 免得用户连点反复撞墙。
 */
export const RATE_LIMIT_COOLDOWN_MS = 60_000;

/**
 * 连续失败上限。
 *
 * 断网或接口挂掉时，若只靠总数上限，会把整张歌单的每一首都试一遍再停——用户要等很久，
 * 而且这些请求注定全失败。连续失败 5 次基本可以断定是链路问题而不是个别曲目问题。
 */
export const MAX_CONSECUTIVE_FAILURES = 5;

/** 是否属于「请求太频繁」类错误，需要停下来等一会儿而不是重试。 */
export function isRateLimitError(message: string): boolean {
  return /429|rate.?limit|too many requests/i.test(message);
}

/**
 * 一行的搜索状态。
 *
 * 三档「没成」必须分开，因为用户的下一步动作完全不同：
 * - `uncertain`：搜到了候选，但分数不够自动收录（多半是同名不同曲）。→ 看一眼，手动选
 * - `unmatched`：搜索成功但一个候选都没有。→ 改歌名重新搜
 * - `failed`：搜索本身出错（网络/限流）。→ 重试
 *
 * 把 `uncertain` 并进 `unmatched` 会让「未找到 202」这个数字失去意义——
 * 里面混着一批其实能一键收下的歌。
 */
export type PlaylistRowStatus =
  | "pending"
  | "searching"
  | "matched"
  | "uncertain"
  | "unmatched"
  | "failed";

/** 复核列表里的一行：一首歌 + 它的候选谱面 + 用户当前的选择。 */
export interface PlaylistRow {
  /** 稳定标识，用作 React key 与状态更新定位。 */
  key: string;
  entry: PlaylistEntry;
  status: PlaylistRowStatus;
  /** 按分数降序的候选，供用户换选。已按「只要上架」过滤。 */
  candidates: PlaylistCandidate[];
  /** 当前选中的候选；未匹配或用户清空时为 null。 */
  selected: PlaylistCandidate | null;
  /** 搜索失败原因；仅在 `status === "failed"` 时有值。 */
  error: string | null;
  /** 用户主动排除这首歌。与搜索状态正交，取消排除后能回到原状态。 */
  skipped: boolean;
  /** 是否是用户手动改选的结果（而非自动择优）。用于在界面上标注。 */
  manual: boolean;
}

export type PlaylistInputMode = "link" | "text";

export type ResolvedPlaylistInput =
  | { kind: "link"; link: string }
  | { kind: "netease-id"; playlistId: string }
  | { kind: "text"; entries: PlaylistEntry[] }
  | { kind: "empty" };

export function resolvePlaylistInput(input: string, mode?: PlaylistInputMode): ResolvedPlaylistInput {
  if (mode === "text") return resolvePlaylistText(input);
  const value = input.trim();
  if (/^\d{4,}$/.test(value)) return { kind: "netease-id", playlistId: value };
  // 兼容之前可直接粘贴的网易云相对歌单地址。
  if (/^(?:\/?#)?\/?(?:m\/)?playlist[/?]/i.test(value) && !/\s/.test(value)) {
    return { kind: "link", link: `https://music.163.com/${value.replace(/^\//, "")}` };
  }
  // 提取分享文案中的地址。来源和歌单路径由后端校验。
  const url = value.match(/https?:\/\/[^\s<>"'“”‘’《》【】（）。，、；！？]+/i)?.[0];
  if (url) return { kind: "link", link: url.replace(/[)\],.!;]+$/, "") };

  const schemeless = value.match(/(?<![\w.@/-])(?:(?:[my]\.)?music\.163\.com|163cn\.tv|(?:(?:i2?|c6?)\.)?y\.qq\.com|music\.apple\.com)\/[^\s<>"'“”‘’《》【】（）。，、；！？]+/i)?.[0];
  if (schemeless) return { kind: "link", link: `https://${schemeless.replace(/[)\],.!;]+$/, "")}` };

  return mode === "link" ? { kind: "empty" } : resolvePlaylistText(input);
}

function resolvePlaylistText(input: string): ResolvedPlaylistInput {
  const entries = parsePlaylistText(input);
  return entries.length ? { kind: "text", entries } : { kind: "empty" };
}

/** 仅根据域名提示来源，歌单路径、短链和访问权限由后端校验。 */
export function playlistSourceLabel(source: ResolvedPlaylistInput): string | null {
  if (source.kind === "text") return "粘贴的曲目列表";
  if (source.kind === "netease-id") return "网易云音乐";
  if (source.kind !== "link") return null;
  const host = URL.canParse(source.link) ? new URL(source.link).hostname : "";
  if (["music.163.com", "y.music.163.com", "m.music.163.com", "163cn.tv"].includes(host)) return "网易云音乐";
  if (["y.qq.com", "i.y.qq.com", "i2.y.qq.com", "c.y.qq.com", "c6.y.qq.com"].includes(host)) return "QQ 音乐";
  return host === "music.apple.com" ? "Apple Music" : null;
}

/** 歌单曲目转换为复核条目。行号即歌单里的顺序，并透传后端解析的曲名与歌手别名。 */
export function entriesFromTracks(
  tracks: Array<{
    title: string;
    artist: string;
    duration_ms?: number;
    title_aliases?: string[];
    artist_aliases?: string[];
  }>,
): PlaylistEntry[] {
  return tracks.map((track, index) => ({
    title: track.title,
    artist: track.artist,
    line: index + 1,
    durationMs: track.duration_ms && track.duration_ms > 0 ? track.duration_ms : undefined,
    titleAliases: track.title_aliases?.length ? track.title_aliases : undefined,
    artistAliases: track.artist_aliases?.length ? track.artist_aliases : undefined,
  }));
}

export function createRows(entries: PlaylistEntry[]): PlaylistRow[] {
  return entries.map((entry) => ({
    key: `entry-${entry.line}`,
    entry,
    status: "pending",
    candidates: [],
    selected: null,
    error: null,
    skipped: false,
    manual: false,
  }));
}

function replaceRow(
  rows: PlaylistRow[],
  key: string,
  update: (row: PlaylistRow) => PlaylistRow,
): PlaylistRow[] {
  return rows.map((row) => (row.key === key ? update(row) : row));
}

export function markRowSearching(rows: PlaylistRow[], key: string): PlaylistRow[] {
  return replaceRow(rows, key, (row) => ({ ...row, status: "searching", error: null }));
}

export function markRowFailed(
  rows: PlaylistRow[],
  key: string,
  message: string,
): PlaylistRow[] {
  return replaceRow(rows, key, (row) => ({
    ...row,
    status: "failed",
    candidates: [],
    selected: null,
    error: message,
  }));
}

/**
 * 把一次搜索结果写进对应行。
 *
 * 候选池入口先按 `beatmapset.id` 去重（消除多级降级返回同一谱面集时的重复项与 React duplicate key），
 * 再按有效 `statusScope` 过滤，确保换选列表与自动择优共用同一候选池。
 */
export function applySearchResult(
  rows: PlaylistRow[],
  key: string,
  beatmapsets: OnlineBeatmapset[],
  options: PickOptions = {},
): PlaylistRow[] {
  const statusScope = resolveStatusScope(options);
  return replaceRow(rows, key, (row) => {
    const pool = dedupeBeatmapsets(beatmapsets).filter((item) =>
      matchesStatusScope(item.status, statusScope),
    );
    const selected = pickBestCandidate(row.entry, pool, { ...options, statusScope });
    return {
      ...row,
      // 有候选但没选中 = 待定（多半是同名不同曲），与“一个候选都没有”分开统计。
      status: selected ? "matched" : pool.length ? "uncertain" : "unmatched",
      candidates: rankCandidates(row.entry, pool, ALTERNATIVE_LIMIT),
      selected,
      error: null,
      manual: false,
    };
  });
}

/**
 * 用户手动改选。`beatmapsetId` 为 null 表示清空选择。
 *
 * 只能从已经列出的候选里选：允许自由输入会让用户录进一个从未被搜索验证过的谱面集，
 * 那等于绕过了整条匹配链路。
 */
export function chooseRowCandidate(
  rows: PlaylistRow[],
  key: string,
  beatmapsetId: number | null,
): PlaylistRow[] {
  return replaceRow(rows, key, (row) => {
    if (beatmapsetId === null) {
      return {
        ...row,
        // 用户主动"不收录"：候选还在，所以是待定而不是未找到。
        status: row.candidates.length ? "uncertain" : row.status,
        selected: null,
        manual: false,
      };
    }
    const picked = row.candidates.find(
      (candidate) => candidate.beatmapset.id === beatmapsetId,
    );
    if (!picked) return row;
    return { ...row, status: "matched", selected: picked, manual: true };
  });
}

/** 排除 / 恢复一首歌。与搜索状态互不影响，用户可以反复切换。 */
export function toggleRowSkipped(rows: PlaylistRow[], key: string): PlaylistRow[] {
  return replaceRow(rows, key, (row) => ({ ...row, skipped: !row.skipped }));
}

export interface PlaylistImportSummary {
  total: number;
  /** 尚未开始搜索。 */
  pending: number;
  searching: number;
  matched: number;
  /** 有候选但分数不够自动收录，需要人工确认。 */
  uncertain: number;
  unmatched: number;
  failed: number;
  /** 用户主动排除的数量。 */
  skipped: number;
  /** 实际会写入收藏夹的曲目数（已排除跳过项）。 */
  selected: number;
}

export function summarizeRows(rows: PlaylistRow[]): PlaylistImportSummary {
  const summary: PlaylistImportSummary = {
    total: rows.length,
    pending: 0,
    searching: 0,
    matched: 0,
    uncertain: 0,
    unmatched: 0,
    failed: 0,
    skipped: 0,
    selected: 0,
  };
  for (const row of rows) {
    summary[row.status] += 1;
    if (row.skipped) summary.skipped += 1;
    else if (row.selected) summary.selected += 1;
  }
  return summary;
}

/** 搜索进度。`done` 只统计已经出结果（成功或失败）的行。 */
export function searchProgress(rows: PlaylistRow[]): { done: number; total: number } {
  const total = rows.length;
  const done = rows.filter(
    (row) => row.status !== "pending" && row.status !== "searching",
  ).length;
  return { done, total };
}

/** 未匹配与搜索失败的行，界面必须单独列出来，而不是让用户以为全导进去了。 */
export function attentionRows(rows: PlaylistRow[]): PlaylistRow[] {
  return rows.filter(
    (row) =>
      !row.skipped
      && (row.status === "uncertain" || row.status === "unmatched" || row.status === "failed"),
  );
}

/**
 * 复核列表的筛选视图。
 *
 * 「已选」与「未找到」必须能单独查看：用户要逐条确认某类结果时，混在长列表里
 * 靠眼睛找是不可行的。这里只提供视图，不改变行本身的任何状态。
 */
export type PlaylistRowFilter =
  | "all"
  | "selected"
  | "uncertain"
  | "unmatched"
  | "failed"
  | "skipped";

export function filterRows(
  rows: PlaylistRow[],
  filter: PlaylistRowFilter,
): PlaylistRow[] {
  switch (filter) {
    case "selected":
      return rows.filter((row) => !row.skipped && row.selected !== null);
    case "uncertain":
      return rows.filter((row) => !row.skipped && row.status === "uncertain");
    case "unmatched":
      return rows.filter((row) => !row.skipped && row.status === "unmatched");
    case "failed":
      return rows.filter((row) => !row.skipped && row.status === "failed");
    case "skipped":
      return rows.filter((row) => row.skipped);
    default:
      return rows;
  }
}

/**
 * 星级区间。
 *
 * 星级是**难度**的属性而不是谱面集的属性：同一张谱面集可能同时有 2★ 的 Easy
 * 和 7★ 的 Extra。所以这个区间筛的是"要写进收藏夹的难度"，不是"要收录的歌曲"。
 */
export interface StarRange {
  min: number;
  max: number;
}

/** 不筛选时的区间。osu! 的星级上限不会超过 10。 */
export const FULL_STAR_RANGE: StarRange = { min: 0, max: 10 };

export const STAR_PRESETS: Array<StarRange & { label: string }> = [
  { label: "全部", min: 0, max: 10 },
  { label: "4★以上", min: 4, max: 10 },
  { label: "4–6★", min: 4, max: 6 },
  { label: "5–7★", min: 5, max: 7 },
  { label: "6★以上", min: 6, max: 10 },
];

export function clampStar(value: number): number {
  const bounded = Math.min(FULL_STAR_RANGE.max, Math.max(FULL_STAR_RANGE.min, value));
  return Math.round(bounded * 100) / 100;
}

/**
 * 收录难度时给用户的两种方案。
 *
 * - `all`：这首歌的所有难度都收进来。歌单规模大时的默认选择。
 * - `range`：只收落在星级区间内的难度。想"只要能打的"时用它。
 */
export interface DifficultyScope {
  mode: "all" | "range";
  min: number;
  max: number;
}

/** 默认：全部难度。与历史行为一致，不筛任何东西。 */
export const ALL_DIFFICULTIES: DifficultyScope = { mode: "all", min: 0, max: 10 };

export function inStarRange(rating: number | undefined, range: StarRange): boolean {
  if (rating === undefined || !Number.isFinite(rating)) return false;
  return rating >= range.min && rating <= range.max;
}

/** 有候选、但当前没有被选中的行——「收下待定」会影响到的范围。 */
export function pendingCandidateRows(rows: PlaylistRow[]): PlaylistRow[] {
  return rows.filter((row) => !row.skipped && !row.selected && row.candidates.length > 0);
}

/**
 * 把「有候选但没选中」的行一次性选上第一候选。
 *
 * 给几百首的歌单用：逐条确认在这种规模下不现实。选中后仍标记 `manual`，
 * 界面会显示「手动」，用户能一眼看出哪些是自动收的、哪些是自己点过的。
 * 没有候选的行（真的没搜到）不会被这条影响，它们必须单独处理。
 */
export function acceptAllCandidates(rows: PlaylistRow[]): PlaylistRow[] {
  return rows.map((row) => {
    if (row.skipped || row.selected || !row.candidates.length) return row;
    return { ...row, status: "matched", selected: row.candidates[0], manual: true };
  });
}

/**
 * 生成交给收藏夹对话框的候选列表。
 *
 * 规则与在线谱面页的「加入收藏夹」保持一致：选中的谱面集贡献它要收录的难度。
 * 同一谱面集只取一次（两首歌可能匹配到同一张谱面），避免收藏夹里出现重复项。
 *
 * `scope` 决定难度取全部还是按星级筛：
 * - `all`：全部难度，一个不漏。
 * - `range`：只留区间内的难度；一张谱面集可能只贡献其中几档。
 *
 * 没有难度信息的谱面集（接口没返回 beatmaps）无法判断星级——
 * `all` 时保留成一条谱面集级条目，`range` 时排除，否则会绕过用户设的条件。
 */
export function toCollectionCandidates(
  rows: PlaylistRow[],
  ruleset: Ruleset,
  scope: DifficultyScope = ALL_DIFFICULTIES,
): CollectionCandidate[] {
  const seenSets = new Set<number>();
  const seenBeatmaps = new Set<number>();
  const filtering = scope.mode === "range";
  const result: CollectionCandidate[] = [];

  for (const row of rows) {
    if (row.skipped || !row.selected) continue;
    const set = row.selected.beatmapset;
    if (seenSets.has(set.id)) continue;

    const title = set.title_unicode ?? set.title;
    const artist = set.artist_unicode ?? set.artist;
    const beatmaps = set.beatmaps ?? [];
    if (!beatmaps.length) {
      if (filtering) continue;
      seenSets.add(set.id);
      result.push({
        beatmap_id: null,
        beatmapset_id: set.id,
        checksum: null,
        ruleset,
        difficulty_name: "（谱面集）",
        title,
        artist,
        creator: set.creator,
      });
      continue;
    }
    const kept = filtering
      ? beatmaps.filter((beatmap) => inStarRange(beatmap.difficulty_rating, scope))
      : beatmaps;
    if (!kept.length) continue;
    seenSets.add(set.id);
    for (const beatmap of kept) {
      if (seenBeatmaps.has(beatmap.id)) continue;
      seenBeatmaps.add(beatmap.id);
      result.push({
        beatmap_id: beatmap.id,
        beatmapset_id: set.id,
        checksum: beatmap.checksum ?? null,
        ruleset: beatmap.mode ?? ruleset,
        difficulty_name: beatmap.version,
        title,
        artist,
        creator: set.creator,
      });
    }
  }
  return result;
}
