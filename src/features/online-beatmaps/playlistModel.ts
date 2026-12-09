import type {
  OnlineBeatmapSearchQuery,
  OnlineBeatmapset,
  Ruleset,
} from "../../shared/types/osu";
import { createDefaultSearchQuery } from "./filters";

/**
 * 网易云歌单与 osu! 谱面搜索之间的纯转换逻辑。
 *
 * 这里刻意不依赖 React、Tauri 与网络：歌单解析、标题清洗、查询构造与匹配打分
 * 都可以直接单元测试。读取歌单、发起搜索与下载编排由调用方负责。
 */

/** 歌单里的一首歌。 */
export interface PlaylistEntry {
  /** 歌名。歌单按“歌名 - 歌手”书写时取分隔符左侧。 */
  title: string;
  /** 歌手。歌单只写歌名时为空字符串。 */
  artist: string;
  /** 原始行号，从 1 开始，用于在界面上定位到具体某一行。 */
  line: number;
  /**
   * 歌单给出的时长（毫秒）。来自网易云接口，手动粘贴的列表没有这个值。
   *
   * 这是唯一无法伪造的身份特征：同名不同曲的名字可以完全一样，时长不会。
   */
  durationMs?: number;
  /** 曲目标题别名（来自网易云 `alia`/`tns` 或前后端提取的译名/原语副题）。 */
  titleAliases?: string[];
  /** 歌手别名（来自网易云 `ar[].alias`，用于消除中文/日文名与罗马字名差异）。 */
  artistAliases?: string[];
}

/** 一首歌与某个候选谱面集的匹配结果。 */
export interface PlaylistCandidate {
  entry: PlaylistEntry;
  beatmapset: OnlineBeatmapset;
  /** 0~1 的匹配度，越大越可能是同一首歌。 */
  score: number;
}

/**
 * 歌单搜索与择优的谱面收录状态范围：
 * - `ranked`：仅上架计分谱面（ranked / approved）
 * - `leaderboard`：拥有排行榜（ranked / approved / loved / qualified，默认）
 * - `any`：全部状态（含 pending / wip / graveyard）
 */
export type PlaylistStatusScope = "ranked" | "leaderboard" | "any";

export const DEFAULT_PLAYLIST_STATUS_SCOPE: PlaylistStatusScope = "leaderboard";

/** 多级搜索计划的硬上限，避免别名组合导致请求量失控。 */
export const MAX_SEARCH_PLANS = 5;

/** 行首的“1.”、“2、”、“3)”等序号，从歌单页面复制时很常见。 */
const LEADING_INDEX = /^\s*\d+\s*[.、)．:：]\s*/;

/** 歌名与歌手之间的分隔符，兼容全角横线与制表符。 */
const ENTRY_SEPARATOR = /\s*[-–—－]\s+|\t+|\s+[|｜]\s+/;

/** 括号内的附加信息，支持半角/全角圆括号与方括号。 */
const BRACKET_SEGMENT = /[([（【]([^)\]）】]*)[)\]）】]/g;

/** 是否包含 CJK（汉字 / 日文假名 / 韩文音节）。 */
const CJK_CHAR = /[\u3040-\u30ff\u3400-\u9fff\uf900-\ufaff\uac00-\ud7af]/;

/** 是否包含拉丁字母。 */
const LATIN_CHAR = /[a-z]/i;

/**
 * 尾部版本后缀白名单（必须整段匹配分隔符右侧，防止误删真正副标题）。
 * 覆盖网易云 / 流媒体曲库高频版本标注：TV Size、Short/Full/Cut Ver.、Remaster、Instrumental 等。
 */
const VERSION_SUFFIX_WHITELIST = new RegExp(
  "^(?:"
    + "(?:tv|short|full|long|game|anime|movie|cut|radio|album|single|extended|original|standard|acoustic|piano|orchestra|orchestral|live|club|vip|vocal|instrumental|inst|karaoke|off[\\s-]?vocal)"
    + "(?:\\s+(?:size|ver\\.?|version|edit|mix|cut|arrangement|arrange|arr\\.?))?"
    + "|(?:\\d{4}\\s+)?remaster(?:ed)?(?:\\s+(?:ver\\.?|version|mix|edition))?"
    + "|(?:ver\\.?|version)\\s*[\\w.-]+"
    + "|off[\\s-]?vocal(?:\\s+ver\\.?)?"
    + "|inst\\.?"
    + "|tv[\\s-]?size"
    + "|cut[\\s-]?ver\\.?"
    + "|short[\\s-]?ver\\.?"
    + "|full[\\s-]?ver\\.?"
    + "|game[\\s-]?ver\\.?"
    + "|long[\\s-]?ver\\.?"
    + ")$",
  "i",
);

/** 括号内影视/功能性纯备注标记（命中则视为噪声，不作为标题别名回收）。 */
const BRACKET_NOTE_PATTERN =
  /动画《|游戏《|电影《|电视剧《|网络剧《|番剧《|广播剧《|片头曲|片尾曲|主题曲|插曲|印象曲|角色歌|纯音乐|伴奏|原版|remix|bootleg|flip|mashup|nightcore|sped\s*up|slowed/i;

/** 括号内或标题末尾的客串艺人标记（feat. / ft. / featuring）。 */
const FEATURED_INLINE = /^(?:feat\.?|ft\.?|featuring)\s+(.+)$/i;
const FEATURED_TRAILING = /\s+(?:feat\.?|ft\.?|featuring)\s+(.+)$/i;

/** 标题尾部带显式分隔符的后缀（`- ...` 或 `~ ... ~`）。 */
const TRAILING_SEPARATED_SUFFIX = /^(.*?)(?:\s*[-–—]\s+|\s*[~～]\s*)(.+?)\s*[~～]?$/;

/** 标题相同时歌手不同仍可能是同一首歌，所以歌手只作为辅助判据。 */
const TITLE_WEIGHT = 0.75;
const ARTIST_WEIGHT = 0.25;

/**
 * 标题下限。
 *
 * 标题是这首歌的主键，歌手只是辅助：标题只对上一半时，哪怕歌手完全一致也不该
 * 认为匹配。0.7 对应打分函数里的“受保护的包含关系”或高相似度 CJK 二元组匹配。
 */
const TITLE_FLOOR = 0.7;

/** 低于该匹配度视为“未达到自动收录置信度”（转入待定供人工确认）。 */
export const MATCH_CONFIDENCE_THRESHOLD = 0.6;

/**
 * 分数接近带。同一首歌常同时存在多个谱面集，它们的标题往往完全一致，
 * 分数差异极小；相差不超过该值的候选视为“同样像”，交由状态优先级与收藏量决定。
 */
export const MATCH_TOLERANCE = 0.15;

/**
 * 多歌手写法：`A / B`、`A & B`、`A feat. B`、`A vs B`、`A×B`。
 */
const ARTIST_SEPARATORS =
  /\s*(?:\/|&|、|，|,|;|；|\bfeat\.?(?=\s|$)|\bft\.?(?=\s|$)|\bfeaturing(?=\s|$)|\bvs\.?(?=\s|$)|×|\bx\b)\s*/gi;

/** osu! 里这两种状态都算“正式上架”，旧谱面可能仍标为 approved。 */
const RANKED_STATUSES: ReadonlySet<string> = new Set(["ranked", "approved"]);

/** osu! 里拥有排行榜的状态集合（与官方 API `leaderboard` 对齐）。 */
const LEADERBOARD_STATUSES: ReadonlySet<string> = new Set([
  "ranked",
  "approved",
  "loved",
  "qualified",
]);

/** 是否属于“已上架”（ranked / approved）。 */
export function isRankedStatus(status: string | undefined): boolean {
  return status ? RANKED_STATUSES.has(status) : false;
}

/** 判定谱面状态是否落在用户选择的收录状态范围内。 */
export function matchesStatusScope(
  status: string | undefined,
  scope: PlaylistStatusScope = DEFAULT_PLAYLIST_STATUS_SCOPE,
): boolean {
  if (scope === "any") return true;
  if (!status) return false;
  if (scope === "ranked") return RANKED_STATUSES.has(status);
  return LEADERBOARD_STATUSES.has(status);
}

/** 状态优先级：同分带内优先选 Ranked/Approved，其次 Loved/Qualified，最后其他未上架状态。 */
export function statusRankPriority(status: string | undefined): number {
  if (!status) return 0;
  if (RANKED_STATUSES.has(status)) return 3;
  if (LEADERBOARD_STATUSES.has(status)) return 2;
  return 1;
}

/**
 * 轻度全角规范化（规则 5）：将全角空格与全角 ASCII（英数/连字符/斜杠/波浪号）转为半角，
 * 保留中文标点与日文假名/汉字不改写。
 */
function normalizeFullWidthAscii(input: string): string {
  let out = "";
  for (const ch of input) {
    const code = ch.charCodeAt(0);
    if (code === 0x3000) {
      out += " ";
    } else if (code >= 0xff01 && code <= 0xff5e) {
      // 保留全角圆括号 （） 与全角斜杠不冲突；实际转换为对应半角 ASCII（! 到 ~）。
      out += String.fromCharCode(code - 0xfee0);
    } else {
      out += ch;
    }
  }
  return out;
}

/** 判定两段文本是否属于不同文字体系（一侧含 CJK，另一侧不含 CJK 且含拉丁字母）。 */
function isCrossScriptPair(left: string, right: string): boolean {
  const leftCjk = CJK_CHAR.test(left);
  const rightCjk = CJK_CHAR.test(right);
  if (leftCjk === rightCjk) return false;
  const latinSide = leftCjk ? right : left;
  return LATIN_CHAR.test(latinSide) && latinSide.replace(/[^a-z]/gi, "").length >= 2;
}

function dedupeStrings(values: string[], excludeNormalized?: string): string[] {
  const seen = new Set<string>();
  if (excludeNormalized) seen.add(excludeNormalized);
  const out: string[] = [];
  for (const raw of values) {
    const trimmed = raw.replace(/\s+/g, " ").trim();
    if (!trimmed) continue;
    const key = trimmed.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(trimmed);
  }
  return out;
}

export interface ExtractedTitleParts {
  /** 清洗后用于服务端检索的主标题。 */
  primary: string;
  /** 从括号跨语种译名或双语斜杠拆分回收的候选标题别名。 */
  aliases: string[];
  /** 从标题中（含括号内/末尾）抽出的客串艺人，用于辅助打分与检索。 */
  featuredArtists: string[];
}

/**
 * 确定性标题清洗与信息回收（5 条规则 + 防误伤护栏）：
 * 1. 全角空格与全角 ASCII 转半角；
 * 2. 扫描括号内容：回收客串艺人 `(feat. XXX)` 与跨文字体系译名 `(Senbonzakura)`，剥离版本/备注噪声，若删空则去壳回退正文；
 * 3. 剥离标题末尾无括号 `feat. / ft. / featuring XXX` 并回收客串艺人；
 * 4. 仅当尾部显式分隔符右侧完全命中版本词白名单且主干 ≥ 2 字时剥离；
 * 5. 仅当 `/` 两侧属于跨文字体系（CJK vs 拉丁）时拆分双语副题为候选别名（`AC/DC`、`50/50` 绝不拆）。
 */
export function extractTitleSearchParts(rawTitle: string): ExtractedTitleParts {
  const normalized = normalizeFullWidthAscii(rawTitle).replace(/\s+/g, " ").trim();
  if (!normalized) return { primary: "", aliases: [], featuredArtists: [] };

  const rawBracketContents: string[] = [];
  const featuredArtists: string[] = [];

  // 先扫描括号，分类收集客串艺人或潜在跨语种译名。
  let working = normalized
    .replace(BRACKET_SEGMENT, (_full, inner: string) => {
      const trimmed = inner.trim();
      if (!trimmed) return " ";
      const featMatch = trimmed.match(FEATURED_INLINE);
      if (featMatch) {
        featuredArtists.push(...splitArtists(featMatch[1]));
        return " ";
      }
      if (!VERSION_SUFFIX_WHITELIST.test(trimmed) && !BRACKET_NOTE_PATTERN.test(trimmed)) {
        rawBracketContents.push(trimmed);
      }
      return " ";
    })
    .replace(/\s+/g, " ")
    .trim();

  // 护栏：整首歌名都被包在括号里导致删空时，去掉外层括号符号保留正文。
  if (!working) {
    working = normalized.replace(/[([（【\]）】]/g, " ").replace(/\s+/g, " ").trim();
    rawBracketContents.length = 0;
  }

  // 剥离末尾无括号客串艺人（主干至少保留 2 字符）。
  const trailingFeat = working.match(FEATURED_TRAILING);
  if (trailingFeat) {
    const candidateBase = working.slice(0, trailingFeat.index).trim();
    if (candidateBase.length >= 2) {
      featuredArtists.push(...splitArtists(trailingFeat[1]));
      working = candidateBase;
    }
  }

  // 剥离尾部显式分隔符后的白名单版本后缀（主干至少保留 2 字符）。
  for (let pass = 0; pass < 2; pass += 1) {
    const suffixMatch = working.match(TRAILING_SEPARATED_SUFFIX);
    if (!suffixMatch) break;
    const base = suffixMatch[1].trim();
    const suffix = suffixMatch[2].trim();
    if (base.length >= 2 && VERSION_SUFFIX_WHITELIST.test(suffix)) {
      working = base;
    } else {
      break;
    }
  }

  const candidateAliases: string[] = [];

  // 仅当括号内容与剩余主干跨文字体系时才回收为候选标题别名（如 `千本桜 (Senbonzakura)`）。
  for (const item of rawBracketContents) {
    if (isCrossScriptPair(working, item)) {
      candidateAliases.push(item);
    }
  }

  // 跨文字体系双语斜杠拆分（如 `打上花火 / Uchiage Hanabi`）；同文字体系（`AC/DC`）绝不拆。
  if (working.includes("/")) {
    const slashParts = working
      .split(/\s*\/\s*/)
      .map((part) => part.trim())
      .filter(Boolean);
    if (slashParts.length === 2 && isCrossScriptPair(slashParts[0], slashParts[1])) {
      working = slashParts[0];
      candidateAliases.push(slashParts[1]);
    }
  }

  return {
    primary: working,
    aliases: dedupeStrings(candidateAliases, working.toLowerCase()),
    featuredArtists: dedupeStrings(featuredArtists),
  };
}

/** 把歌单文本按行解析成条目，忽略空行。 */
export function parsePlaylistText(text: string): PlaylistEntry[] {
  const entries: PlaylistEntry[] = [];
  text.split(/\r?\n/).forEach((raw, index) => {
    const line = raw.replace(LEADING_INDEX, "").trim();
    if (!line) return;
    const parts = line
      .split(ENTRY_SEPARATOR)
      .map((part) => part.trim())
      .filter(Boolean);
    if (!parts.length) return;
    entries.push({
      title: parts[0],
      artist: parts.slice(1).join(" "),
      line: index + 1,
    });
  });
  return entries;
}

/**
 * 从网易云歌单链接、分享文案或纯数字中提取歌单 ID。
 *
 * 无法识别时返回 null，调用方应把输入当作歌单文本处理。
 */
export function parsePlaylistId(input: string): string | null {
  const value = input.trim();
  if (!value) return null;
  if (/^\d{4,}$/.test(value)) return value;

  const patterns = [
    /playlist\?[^\s#]*?\bid=(\d{4,})/i,
    /playlist\/(\d{4,})/i,
    /[?&]id=(\d{4,})/i,
  ];
  for (const pattern of patterns) {
    const matched = value.match(pattern)?.[1];
    if (matched) return matched;
  }
  if (!/^https?:\/\//i.test(value)) return null;
  return value.match(/(\d{4,})/)?.[1] ?? null;
}

/** 把歌手字段拆成多个艺人名，去重并保持原顺序。 */
export function splitArtists(artist: string): string[] {
  const parts = artist
    .split(ARTIST_SEPARATORS)
    .map((part) => part.trim())
    .filter(Boolean);
  return [...new Set(parts)];
}

/**
 * 归一化用于比较的曲名文本：忽略大小写、括号内的版本标记、尾部白名单版本后缀与所有标点。
 */
export function normalizeSongText(value: string): string {
  const cleaned = extractTitleSearchParts(value).primary;
  return cleaned
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .replace(/\s+/g, " ")
    .trim();
}

/** 检查短词是否在长句中按独立词边界命中（避免 `go` 误命中 `dragonforce`）。 */
function hasWordBoundaryMatch(longer: string, shorter: string): boolean {
  const escaped = shorter.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?:^|\\s)${escaped}(?:$|\\s)`).test(longer);
}

/** 计算去空格后的字符二元组（bigram）Dice 系数，用于 CJK 无空格标题容错比对。 */
function bigramDiceSimilarity(left: string, right: string): number {
  const compactLeft = left.replace(/\s+/g, "");
  const compactRight = right.replace(/\s+/g, "");
  if (compactLeft.length < 2 || compactRight.length < 2) return 0;

  const counts = new Map<string, number>();
  const leftTotal = compactLeft.length - 1;
  const rightTotal = compactRight.length - 1;
  for (let i = 0; i < leftTotal; i += 1) {
    const gram = compactLeft.slice(i, i + 2);
    counts.set(gram, (counts.get(gram) ?? 0) + 1);
  }
  let shared = 0;
  for (let i = 0; i < rightTotal; i += 1) {
    const gram = compactRight.slice(i, i + 2);
    const remaining = counts.get(gram) ?? 0;
    if (remaining > 0) {
      shared += 1;
      counts.set(gram, remaining - 1);
    }
  }
  return shared === 0 ? 0 : (2 * shared) / (leftTotal + rightTotal);
}

function textSimilarity(left: string, right: string): number {
  if (!left || !right) return 0;
  if (left === right) return 1;
  // 去空格相等（如 `blue zenith` vs `bluezenith`）同样视为完全命中。
  const compactLeft = left.replace(/\s+/g, "");
  const compactRight = right.replace(/\s+/g, "");
  if (compactLeft && compactLeft === compactRight) return 1;

  if (left.includes(right) || right.includes(left)) {
    const shorter = left.length <= right.length ? left : right;
    const longer = left.length <= right.length ? right : left;
    const ratio = shorter.length / longer.length;
    const containsCjk = CJK_CHAR.test(shorter) || CJK_CHAR.test(longer);
    // 比例与词边界保护：
    // - 1~2 字符拉丁短词（如 `Go`、`AI`）绝不靠包含拿 0.7；
    // - 3+ 字符拉丁词需按独立词边界命中（句首独立词或占比 ≥ 0.35），非词边界子串需 ≥ 4 字符且占比 ≥ 0.45。
    if (containsCjk) {
      if (shorter.length >= 2 && ratio >= 0.45) return 0.7;
    } else if (
      (shorter.length >= 4 && ratio >= 0.45)
      || (shorter.length >= 3
        && hasWordBoundaryMatch(longer, shorter)
        && (longer.startsWith(`${shorter} `) || ratio >= 0.35))
    ) {
      return 0.7;
    }
  }

  if (CJK_CHAR.test(left) || CJK_CHAR.test(right)) {
    return bigramDiceSimilarity(left, right);
  }

  const leftWords = new Set(left.split(" "));
  const rightWords = new Set(right.split(" "));
  const shared = [...leftWords].filter((word) => rightWords.has(word)).length;
  return shared === 0 ? 0 : shared / Math.max(leftWords.size, rightWords.size);
}

/** 两组字符串两两比对，取最高分。任一侧为空时返回 0。 */
function bestCrossSimilarity(left: string[], right: string[]): number {
  let best = 0;
  for (const a of left) {
    for (const b of right) {
      best = Math.max(best, textSimilarity(a, b));
    }
  }
  return best;
}

/**
 * 歌手完全不沾边时的衰减系数。
 *
 * 标题相同、艺人对不上，大概率是同名不同曲：0.75 × 0.6 = 0.45，
 * 落到自动收录阈值以下，进入“待定”由人工确认。
 */
export const ARTIST_MISMATCH_FACTOR = 0.6;

/**
 * 非对称时长差惩罚系数：
 * - `entrySeconds > mapSeconds`（歌单原曲比谱面长）：TV Size / Cut Ver. 非常常见，温和衰减；
 * - `mapSeconds > entrySeconds`（谱面反比歌单原曲长）：大概率是串烧或错曲，陡峭衰减。
 */
function asymmetricDurationFactor(entrySeconds: number, mapSeconds: number): number {
  const diff = entrySeconds - mapSeconds;
  if (Math.abs(diff) <= 15) return 1;
  if (diff > 0) {
    if (diff <= 75) return 0.88;
    if (diff <= 160) return 0.65;
    return 0.3;
  }
  const longerBy = -diff;
  if (longerBy <= 45) return 0.75;
  if (longerBy <= 90) return 0.45;
  return 0.2;
}

/**
 * 按时长差给出的衰减系数；没有时长信息时不做任何衰减。
 *
 * 谱面集可能同时包含 TV Size 与完整版，取**衰减最小（最贴合）的那个难度**作为比较基准。
 */
export function durationPenalty(
  durationMs: number | undefined,
  beatmapset: OnlineBeatmapset,
): number {
  if (!durationMs || durationMs <= 0) return 1;
  const lengths = (beatmapset.beatmaps ?? [])
    .map((beatmap) => beatmap.total_length)
    .filter((value): value is number => typeof value === "number" && Number.isFinite(value) && value > 0);
  if (!lengths.length) return 1;
  const seconds = durationMs / 1000;
  return Math.max(...lengths.map((length) => asymmetricDurationFactor(seconds, length)));
}

/** 计算一首歌与一个候选谱面集的匹配度（交叉比对主标题、标题别名、歌手与歌手别名）。 */
export function matchScore(
  entry: PlaylistEntry,
  beatmapset: OnlineBeatmapset,
): number {
  const extracted = extractTitleSearchParts(entry.title);
  const myTitles = dedupeStrings([
    normalizeSongText(extracted.primary),
    normalizeSongText(entry.title),
    ...extracted.aliases.map(normalizeSongText),
    ...(entry.titleAliases ?? []).map(normalizeSongText),
  ]);
  const theirTitles = dedupeStrings(
    [beatmapset.title, beatmapset.title_unicode]
      .filter((value): value is string => Boolean(value))
      .map(normalizeSongText),
  );
  const titleScore = bestCrossSimilarity(myTitles, theirTitles);
  if (titleScore < TITLE_FLOOR) return 0;

  const mine = dedupeStrings([
    ...splitArtists(entry.artist),
    ...extracted.featuredArtists,
    ...(entry.artistAliases ?? []),
  ].map(normalizeSongText));
  const theirs = dedupeStrings(
    [beatmapset.artist, beatmapset.artist_unicode]
      .flatMap((value) => (value ? splitArtists(value) : []))
      .map(normalizeSongText),
  );

  let score = titleScore;
  if (mine.length && theirs.length) {
    const artistScore = bestCrossSimilarity(mine, theirs);
    score = titleScore * TITLE_WEIGHT + artistScore * ARTIST_WEIGHT;
    if (artistScore === 0) score *= ARTIST_MISMATCH_FACTOR;
  }
  return score * durationPenalty(entry.durationMs, beatmapset);
}

/** 按 `beatmapset.id` 去重，保留首次出现顺序。 */
export function dedupeBeatmapsets(beatmapsets: OnlineBeatmapset[]): OnlineBeatmapset[] {
  const seen = new Set<number>();
  const result: OnlineBeatmapset[] = [];
  for (const item of beatmapsets) {
    if (seen.has(item.id)) continue;
    seen.add(item.id);
    result.push(item);
  }
  return result;
}

/** 按匹配度降序排列候选；同分时按状态优先级与 id 保证顺序稳定。 */
export function rankCandidates(
  entry: PlaylistEntry,
  beatmapsets: OnlineBeatmapset[],
  limit = 3,
): PlaylistCandidate[] {
  return dedupeBeatmapsets(beatmapsets)
    .map((beatmapset) => ({
      entry,
      beatmapset,
      score: matchScore(entry, beatmapset),
    }))
    .sort(
      (left, right) =>
        right.score - left.score
        || statusRankPriority(right.beatmapset.status) - statusRankPriority(left.beatmapset.status)
        || left.beatmapset.id - right.beatmapset.id,
    )
    .slice(0, Math.max(0, limit));
}

export interface PickOptions {
  /** 低于该分数视为没有匹配，返回 null。 */
  threshold?: number;
  /** 分数接近带，带内的候选交由状态优先级与收藏量决定。 */
  tolerance?: number;
  /** 收录状态范围；优先级高于旧 `rankedOnly` 字段。 */
  statusScope?: PlaylistStatusScope;
  /** 兼容旧调用方：`true` 等价 `"ranked"`，`false` 等价 `"any"`。 */
  rankedOnly?: boolean;
}

/** 统一解析有效的收录状态范围。 */
export function resolveStatusScope(options: PickOptions = {}): PlaylistStatusScope {
  if (options.statusScope) return options.statusScope;
  if (options.rankedOnly === true) return "ranked";
  if (options.rankedOnly === false) return "any";
  return DEFAULT_PLAYLIST_STATUS_SCOPE;
}

/**
 * 为一首歌挑选唯一的谱面集，没有合格候选时返回 null。
 *
 * 1. 先按收录状态过滤并保证分数达到阈值（匹配度定对错）；
 * 2. 在接近带（`best - tolerance`）内，先按状态优先级（Ranked > Loved > 其他），
 *    再按收藏量降序、id 升序选出唯一首选。
 */
export function pickBestCandidate(
  entry: PlaylistEntry,
  beatmapsets: OnlineBeatmapset[],
  options: PickOptions = {},
): PlaylistCandidate | null {
  const threshold = options.threshold ?? MATCH_CONFIDENCE_THRESHOLD;
  const tolerance = options.tolerance ?? MATCH_TOLERANCE;
  const statusScope = resolveStatusScope(options);

  const pool = dedupeBeatmapsets(beatmapsets).filter((item) =>
    matchesStatusScope(item.status, statusScope),
  );
  const scored = pool.map((beatmapset) => ({
    entry,
    beatmapset,
    score: matchScore(entry, beatmapset),
  }));
  if (!scored.length) return null;

  const best = Math.max(...scored.map((item) => item.score));
  if (best < threshold) return null;

  const finalists = scored.filter((item) => item.score >= best - tolerance);
  finalists.sort(
    (left, right) =>
      statusRankPriority(right.beatmapset.status) - statusRankPriority(left.beatmapset.status)
      || (right.beatmapset.favourite_count ?? 0) - (left.beatmapset.favourite_count ?? 0)
      || left.beatmapset.id - right.beatmapset.id,
  );
  return finalists[0];
}

/** 用于服务端检索的清洗后主标题。 */
export function playlistSearchTitle(entry: PlaylistEntry): string {
  return extractTitleSearchParts(entry.title).primary;
}

export type PlaylistSearchPlanLabel =
  | "title+artist"
  | "title-unicode"
  | "title+artist-alias"
  | "title-alias+artist"
  | "title-only"
  | "title-alias-only"
  | "free-text";

/** 一次搜索尝试。按顺序尝试，前一步拿到可信结果就不再继续。 */
export interface PlaylistSearchPlan {
  /** 这一步在试什么，用于日志与测试断言。 */
  label: PlaylistSearchPlanLabel;
  query: OnlineBeatmapSearchQuery;
}

export interface PlaylistSearchPlanOptions {
  /** 收录状态范围：默认 `"leaderboard"`（Ranked + Loved）。 */
  statusScope?: PlaylistStatusScope;
  /** 第 5 级无引号宽松关键词兜底：默认 `false`（关闭）。 */
  allowFreeTextFallback?: boolean;
}

function isNonAscii(value: string): boolean {
  return /[^\x20-\x7e]/.test(value);
}

/**
 * 为一首歌构造按精确度递减的搜索计划（硬上限 5 步，单变量别名替换防请求爆炸）。
 *
 * - `ruleset` 为单个模式时传 `m=<mode>`；传 `null` 时跨模式召回，由写入模式筛选难度。
 * - `statusScope` 默认为 `"leaderboard"`（Ranked + Loved），可切换 `"ranked"` 或 `"any"`。
 * - 宽松自由文本兜底默认关闭，避免低信噪比噪声。
 */
export function buildPlaylistSearchPlans(
  entry: PlaylistEntry,
  ruleset: Ruleset | null,
  options: PlaylistSearchPlanOptions = {},
): PlaylistSearchPlan[] {
  const extracted = extractTitleSearchParts(entry.title);
  const title = extracted.primary;
  if (!title) return [];

  const primaryArtist = splitArtists(entry.artist)[0] ?? "";
  const artistAliases = dedupeStrings(
    [...(entry.artistAliases ?? []), ...extracted.featuredArtists],
    primaryArtist.toLowerCase(),
  );
  const titleAliases = dedupeStrings(
    [...(entry.titleAliases ?? []), ...extracted.aliases].map((item) => extractTitleSearchParts(item).primary),
    title.toLowerCase(),
  );

  const statusScope = options.statusScope ?? DEFAULT_PLAYLIST_STATUS_SCOPE;
  const base: OnlineBeatmapSearchQuery = {
    ...createDefaultSearchQuery(ruleset ?? "osu"),
    ruleset,
    query: "",
    status: statusScope,
    sort: "relevance_desc",
  };

  const plans: PlaylistSearchPlan[] = [];
  const seenKeys = new Set<string>();
  const pushPlan = (label: PlaylistSearchPlanLabel, patch: Partial<OnlineBeatmapSearchQuery>) => {
    if (plans.length >= MAX_SEARCH_PLANS) return;
    const query: OnlineBeatmapSearchQuery = { ...base, ...patch };
    const signature = [
      query.ruleset ?? "all",
      query.status,
      query.query.toLowerCase(),
      query.title.toLowerCase(),
      query.title_unicode.toLowerCase(),
      query.artist.toLowerCase(),
    ].join("|");
    if (seenKeys.has(signature)) return;
    seenKeys.add(signature);
    plans.push({ label, query });
  };

  // 1. 最精确：主标题 + 主艺人
  if (primaryArtist) {
    pushPlan("title+artist", { title, artist: primaryArtist });
  }

  // 2. 非 ASCII 主标题：尝试 title_unicode 字段
  if (isNonAscii(title)) {
    pushPlan("title-unicode", { title: "", title_unicode: title });
  }

  // 3. 单变量别名替换：先换歌手别名（中日文艺人 → 罗马字艺人），再换标题别名
  if (artistAliases.length > 0) {
    pushPlan("title+artist-alias", { title, artist: artistAliases[0] });
  }
  if (titleAliases.length > 0) {
    const alias = titleAliases[0];
    if (primaryArtist) {
      pushPlan(
        "title-alias+artist",
        isNonAscii(alias)
          ? { title: "", title_unicode: alias, artist: primaryArtist }
          : { title: alias, artist: primaryArtist },
      );
    } else {
      pushPlan(
        "title-alias-only",
        isNonAscii(alias) ? { title: "", title_unicode: alias } : { title: alias },
      );
    }
  }

  // 4. 仅主标题（放开歌手约束）
  pushPlan("title-only", { title });

  // 若仍有额度且存在标题别名未单搜过，补一步仅标题别名
  if (titleAliases.length > 0) {
    const alias = titleAliases[0];
    pushPlan(
      "title-alias-only",
      isNonAscii(alias) ? { title: "", title_unicode: alias } : { title: alias },
    );
  }

  // 5. 可选宽松自由文本兜底（默认关闭）
  if (options.allowFreeTextFallback) {
    const freeQuery = primaryArtist ? `${title} ${primaryArtist}` : title;
    pushPlan("free-text", { query: freeQuery, title: "", title_unicode: "", artist: "" });
  }

  return plans;
}
