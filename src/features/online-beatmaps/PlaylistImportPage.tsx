import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, Check, ExternalLink, Headphones, ListMusic, Loader2, Pause, Play, RotateCcw, SearchX, SkipForward, Undo2, X } from "lucide-react";
import { useMode } from "../../app/ModeContext";
import { PageHeader } from "../../shared/components/PageHeader";
import { Button, Input } from "../../shared/components/ui";
import { ImportRulesetPicker } from "../collections/ImportRulesetPicker";
import { filterEntriesByRuleset, readImportRulesets, writeImportRulesets } from "../collections/importRuleset";
import { desktopApi } from "../../shared/lib/tauri";
import { usePlaylistImportSession, type PlaylistImportSession } from "./PlaylistImportContext";
import { errorMessage } from "../../shared/lib/format";
import type { OnlineBeatmapset, Ruleset } from "../../shared/types/osu";
import {
  collectionEntriesKey,
  collectionSummariesKey,
  collectionsQueryKey,
  useCollectionSummaries,
} from "../collections/api";
import { useSettings } from "../settings/api";
import { normalizePreviewUrl } from "./filters";
import { useAudioPreview } from "./useAudioPreview";
import { usePlaylistImport } from "./usePlaylistImport";
import type { PlaylistStatusScope } from "./playlistModel";
import {
  ALL_DIFFICULTIES,
  FULL_STAR_RANGE,
  OSU_RATE_LIMIT_PER_MINUTE,
  acceptAllCandidates,
  attentionRows,
  chooseRowCandidate,
  filterRows,
  pendingCandidateRows,
  searchProgress,
  summarizeRows,
  toggleRowSkipped,
  toCollectionCandidates,
  type DifficultyScope,
  type PlaylistRow,
  type PlaylistRowFilter,
} from "./playlistImportModel";
import "./playlistImport.css";

const STATUS_LABEL: Record<PlaylistRow["status"], string> = {
  pending: "待搜索",
  searching: "搜索中",
  matched: "已匹配",
  uncertain: "待定",
  unmatched: "未找到",
  failed: "搜索失败",
};

function setTitle(set: OnlineBeatmapset) {
  return set.title_unicode || set.title;
}

function setArtist(set: OnlineBeatmapset) {
  return set.artist_unicode || set.artist;
}

function scorePercent(score: number) {
  return `${Math.round(score * 100)}%`;
}

/** 星级取两位小数，与 osu! 的显示与接口精度一致。 */
function roundStar(value: number): number {
  return Math.round(value * 100) / 100;
}

function clampStar(value: number): number {
  return roundStar(Math.min(FULL_STAR_RANGE.max, Math.max(FULL_STAR_RANGE.min, value)));
}

const STAR_PRESETS: Array<{ label: string; min: number; max: number }> = [
  { label: "全部", min: 0, max: 10 },
  { label: "4★以上", min: 4, max: 10 },
  { label: "4–6★", min: 4, max: 6 },
  { label: "5–7★", min: 5, max: 7 },
  { label: "6★以上", min: 6, max: 10 },
];

/**
 * 精确值输入。
 *
 * 用 text + draft 而不是 `type="number"`：number 输入框在敲下 `5.` 的瞬间会把它规范化成
 * `5`，小数点被吃掉，输不进 `5.23`。draft 让输入过程保留原始文本，失焦后回显两位小数。
 *
 * 空值不作为 0 提交：清空输入框通常是"想重输"，此时立刻提交 0 会把另一端的边界也压下去。
 */
function StarNumberInput({ label, value, disabled, onChange }: {
  label: string;
  value: number;
  disabled: boolean;
  onChange: (value: number) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  return <input
    className="pl-star-value"
    type="text"
    inputMode="decimal"
    aria-label={label}
    disabled={disabled}
    value={draft ?? value.toFixed(2)}
    onChange={(event) => {
      const raw = event.target.value;
      setDraft(raw);
      if (raw.trim() === "") return;
      const parsed = Number.parseFloat(raw);
      if (Number.isFinite(parsed)) onChange(parsed);
    }}
    onBlur={() => setDraft(null)}
  />;
}

/**
 * 一条星级轨道：步进按钮 + 滑块 + 精确值。
 *
 * 细节都来自原型：滚轮 ±0.01（Shift 加速到 0.1）、长按 ± 连续步进、滑块粗调。
 * 从 0 调到 10 若只靠 0.01 步进太慢，Shift 加速是必需品。
 */
function StarTrack({ label, value, disabled, onChange }: {
  label: string;
  value: number;
  disabled: boolean;
  onChange: (value: number) => void;
}) {
  const rangeRef = useRef<HTMLInputElement | null>(null);
  const holdRef = useRef<number | null>(null);
  // 用 ref 拿最新回调：wheel 监听只挂一次，避免每次数值变化都重挂。
  // 赋值必须放在 effect 里——渲染期间写 ref 会触发 react-hooks/refs。
  const onChangeRef = useRef(onChange);
  useEffect(() => {
    onChangeRef.current = onChange;
  }, [onChange]);

  useEffect(() => {
    const element = rangeRef.current;
    if (!element) return;
    const handleWheel = (event: WheelEvent) => {
      if (disabled) return;
      // React 的 onWheel 走 passive 监听，preventDefault 会被忽略，所以这里挂原生事件。
      event.preventDefault();
      const current = Number(element.value);
      onChangeRef.current(current + (event.deltaY < 0 ? 1 : -1) * (event.shiftKey ? 0.1 : 0.01));
    };
    element.addEventListener("wheel", handleWheel, { passive: false });
    return () => element.removeEventListener("wheel", handleWheel);
  }, [disabled]);

  const stopHold = () => {
    if (holdRef.current !== null) {
      window.clearInterval(holdRef.current);
      holdRef.current = null;
    }
  };
  useEffect(() => stopHold, []);

  const startHold = (direction: number) => (event: ReactPointerEvent<HTMLButtonElement>) => {
    event.preventDefault();
    if (disabled) return;
    const step = () => {
      const current = Number(rangeRef.current?.value ?? value);
      onChangeRef.current(current + direction * 0.01);
    };
    step();
    holdRef.current = window.setInterval(step, 110);
  };

  return <div className="pl-star-track">
    <span className="pl-star-caption">{label}</span>
    <button
      type="button" className="pl-star-step" disabled={disabled}
      aria-label={`${label}减 0.01`}
      onPointerDown={startHold(-1)} onPointerUp={stopHold}
      onPointerLeave={stopHold} onPointerCancel={stopHold}
    >−</button>
    <input
      ref={rangeRef} className="pl-star-slider" type="range"
      aria-label={`${label}滑块`}
      min={FULL_STAR_RANGE.min} max={FULL_STAR_RANGE.max} step={0.01}
      value={value} disabled={disabled}
      onChange={(event) => onChange(Number(event.target.value))}
    />
    <button
      type="button" className="pl-star-step" disabled={disabled}
      aria-label={`${label}加 0.01`}
      onPointerDown={startHold(1)} onPointerUp={stopHold}
      onPointerLeave={stopHold} onPointerCancel={stopHold}
    >+</button>
    <StarNumberInput label={label} value={value} disabled={disabled} onChange={onChange} />
  </div>;
}

/** 星级分布轴：每个难度一个点，落在当前区间内的会点亮。 */
function DifficultySpread({ stars, min, max }: { stars: number[]; min: number; max: number }) {
  const position = (star: number) => `${Math.min(100, Math.max(0, star * 10))}%`;
  return <div className="pl-spread" aria-hidden="true">
    <div className="pl-spread-track" />
    <div
      className="pl-spread-fill"
      style={{ left: position(min), width: `${Math.max(0, max - min) * 10}%` }}
    />
    <div className="pl-spread-dots">
      {stars.map((star, index) => <i
        key={`${star}-${index}`}
        data-in={(star >= min && star <= max) || undefined}
        style={{ left: position(star) }}
      />)}
    </div>
  </div>;
}

function RowStatus({ row }: { row: PlaylistRow }) {
  if (row.status === "matched" && row.selected) {
    return <span className="pl-status" data-status="matched">{STATUS_LABEL.matched} {scorePercent(row.selected.score)}{row.manual ? " · 手动" : ""}</span>;
  }
  return <span className="pl-status" data-status={row.status}>{row.status === "searching" ? <><Loader2 className="pl-spin" />{STATUS_LABEL.searching}</> : STATUS_LABEL[row.status]}</span>;
}

/** 一行：歌单原条目 → 匹配结果 → 换选 / 试听 / 排除。 */
function ReviewRow({ row, playing, onChange, onSkip, onRetry, onPreview, onOpenSite }: {
  row: PlaylistRow;
  playing: boolean;
  onChange: (beatmapsetId: number | null) => void;
  onSkip: () => void;
  onRetry: () => void;
  onPreview: () => void;
  onOpenSite: (beatmapsetId: number) => void;
}) {
  const selected = row.selected?.beatmapset ?? null;
  const cover = selected?.covers?.list ?? selected?.covers?.card ?? null;
  const previewable = !!normalizePreviewUrl(selected?.preview_url);
  return <li className="pl-row" data-status={row.status} data-skipped={row.skipped || undefined}>
    <span className="pl-index" aria-hidden="true">{row.entry.line}</span>
    <div className="pl-source">
      <strong title={row.entry.title}>{row.entry.title}</strong>
      <small title={row.entry.artist || undefined}>{row.entry.artist || "歌单未写歌手"}</small>
    </div>
    <div className="pl-match">
      <RowStatus row={row} />
      {row.status === "failed" && row.error ? <small className="pl-error" title={row.error}>{row.error}</small> : null}
      {row.status === "uncertain" ? <small className="pl-hint">有候选但分数不足，需手动确认</small> : null}
      {row.status === "unmatched" ? <small className="pl-hint">搜索没有返回上架谱面</small> : null}
      {selected ? <div className="pl-selected">
        {cover ? <img src={cover} alt="" loading="lazy" /> : null}
        <span>
          <strong title={setTitle(selected)}>{setTitle(selected)}</strong>
          <small>{setArtist(selected)} · {selected.creator} · ♥ {selected.favourite_count ?? 0}</small>
        </span>
      </div> : null}
    </div>
    <div className="pl-actions">
      {row.candidates.length ? <select
        aria-label={`为“${row.entry.title}”换选谱面`}
        value={selected?.id ?? ""}
        onChange={(event) => onChange(event.target.value ? Number(event.target.value) : null)}
      >
        <option value="">{row.status === "uncertain" ? "待确认（点击选择或收下待定）" : "不收录"}</option>
        {row.candidates.map((candidate) => <option key={candidate.beatmapset.id} value={candidate.beatmapset.id}>
          {setTitle(candidate.beatmapset)} — {candidate.beatmapset.creator}（{scorePercent(candidate.score)}）
        </option>)}
      </select> : null}
      {selected ? <button
        aria-label={playing ? `暂停试听 ${setTitle(selected)}` : `试听 ${setTitle(selected)}`}
        aria-pressed={playing}
        disabled={!previewable}
        title={previewable ? (playing ? "暂停试听" : "试听") : "该谱面没有可用试听音频"}
        onClick={onPreview}
      >
        {playing ? <Pause /> : <Headphones />}
      </button> : null}
      {selected ? <button aria-label="在浏览器中打开该谱面" title="在浏览器打开" onClick={() => onOpenSite(selected.id)}><ExternalLink /></button> : null}
      {row.status === "failed" ? <button onClick={onRetry} title="重新搜索这一首"><RotateCcw /></button> : null}
      <button aria-pressed={row.skipped} onClick={onSkip} title={row.skipped ? "恢复收录" : "本次不收录"}>
        {row.skipped ? <Undo2 /> : <SkipForward />}
      </button>
    </div>
  </li>;
}

type PlaylistImporter = ReturnType<typeof usePlaylistImport>;

/**
 * 面板内容。
 *
 * 状态（`importer` 与输入框文本）由路由外层的 `PlaylistImportProvider` 持有：
 * 页面随路由切换卸载时，匹配进度与已确认的结果都不丢（E2E 实测过的痛点）。
 */
const STATUS_SCOPE_OPTIONS: Array<{ value: PlaylistStatusScope; label: string; title: string }> = [
  { value: "ranked", label: "仅 Ranked", title: "仅搜索已上架计分谱面（Ranked / Approved）" },
  { value: "leaderboard", label: "Ranked + Loved", title: "搜索拥有排行榜的谱面（Ranked / Approved / Loved / Qualified）" },
  { value: "any", label: "全部状态", title: "包含 Pending、WIP、Graveyard 在内的全部状态谱面" },
];

const STATUS_SCOPE_LABEL: Record<PlaylistStatusScope, string> = {
  ranked: "仅 Ranked",
  leaderboard: "Ranked + Loved",
  any: "全部状态",
};

function PlaylistImportContents({ ruleset, importer, input, onInputChange, onDone }: {
  ruleset: Ruleset;
  importer: PlaylistImporter;
  input: string;
  onInputChange: (value: string) => void;
  onDone: (folderId: string, autoDownload: boolean) => void;
}) {
  const {
    rows,
    setRows,
    phase,
    playlistName,
    declaredTotal,
    unavailableCount,
    error,
    setError,
    requestCount,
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
  } = importer;
  const [filter, setFilter] = useState<PlaylistRowFilter>("all");
  const [scope, setScope] = useState<DifficultyScope>(ALL_DIFFICULTIES);
  // 写入范围的模式筛选：与全局浏览模式（ModeContext）无关，持久化在独立 key。
  // 搜索时联动：单选模式按该模式检索，多选或全选时不锁单模式，写入时再按所选模式筛选难度。
  const [importRulesets, setImportRulesets] = useState<Ruleset[]>(readImportRulesets);
  const toggleImportRulesets = (next: Ruleset[]) => { setImportRulesets(next); writeImportRulesets(next); };
  const searchRuleset: Ruleset | null = importRulesets.length === 1 ? importRulesets[0] : null;
  // 匹配出结果后把输入区折叠成一行摘要，垂直空间让给结果列表；「重新解析」可再展开。
  const [inputExpanded, setInputExpanded] = useState(false);
  const inputCollapsed = rows.length > 0 && !inputExpanded;
  const settings = useSettings();
  const preview = useAudioPreview(settings.data?.preview_volume ?? 65);
  const summary = summarizeRows(rows);
  const progress = searchProgress(rows);
  const busy = phase === "loading" || phase === "searching";
  const attention = attentionRows(rows);
  // 全部难度与按范围筛过的都要算：差值就是「被星级条件挡掉的难度数」，需要如实告诉用户。
  const allCandidates = toCollectionCandidates(rows, ruleset);
  const candidates = toCollectionCandidates(rows, ruleset, scope);
  // 模式范围再筛一道：只把所选模式（+无法判定的老数据）的难度写入收藏夹。
  const writableCandidates = filterEntriesByRuleset(candidates, importRulesets);
  const modeExcluded = candidates.length - writableCandidates.length;
  const pending = pendingCandidateRows(rows);
  const excluded = allCandidates.length - candidates.length;
  const visible = filterRows(rows, filter);

  const availableStars = useMemo(
    () => rows
      .filter((row) => !row.skipped && row.selected)
      .flatMap((row) => (row.selected?.beatmapset.beatmaps ?? []).map((beatmap) => beatmap.difficulty_rating))
      .filter((rating): rating is number => Number.isFinite(rating)),
    [rows],
  );

  /**
   * 「继续导入」只在还有未完成的行时出现。
   *
   * 被限流打断、断网打断、或用户自己按了「停止匹配」，剩下的行都会退回 `pending`；
   * 搜索出错的行是 `failed`。两者都该能接着搜，不必从头再来一遍。
   */
  const resumable = rows.filter((row) => row.status === "pending" || row.status === "failed").length;

  const setScopeMode = (mode: DifficultyScope["mode"]) =>
    setScope((current) => ({ ...current, mode }));

  /**
   * 改一端时推着另一端走，而不是交换。
   *
   * 交换会让正在拖的滑块突然跳到屏幕另一头；推挤则是"顶着走"，手指不会离开滑块。
   * 任何一次数值改动都隐含"我要按范围收"，所以顺带切到 range 模式。
   */
  const setStarBound = (source: "min" | "max", value: number) => {
    setScope((current) => {
      const next = clampStar(value);
      return source === "min"
        ? { mode: "range", min: next, max: Math.max(next, current.max) }
        : { mode: "range", min: Math.min(next, current.min), max: next };
    });
  };

  const applyPreset = (min: number, max: number) =>
    setScope(min === 0 && max === 10 ? { mode: "all", min, max } : { mode: "range", min, max });
  const filters: Array<{
    key: PlaylistRowFilter;
    label: string;
    count: number;
    tone?: "ok" | "warn";
  }> = [
    { key: "all", label: "全部", count: summary.total },
    { key: "selected", label: "已选", count: summary.selected, tone: "ok" },
    { key: "uncertain", label: "待定", count: summary.uncertain, tone: summary.uncertain ? "warn" : undefined },
    { key: "unmatched", label: "未找到", count: summary.unmatched },
    { key: "failed", label: "搜索失败", count: summary.failed, tone: summary.failed ? "warn" : undefined },
    { key: "skipped", label: "已排除", count: summary.skipped },
  ];

  const queryClient = useQueryClient();
  const foldersQuery = useCollectionSummaries(rows.length > 0);
  const writableFolders = useMemo(
    () => (foldersQuery.data?.folders ?? []).filter((folder) => !folder.read_only),
    [foldersQuery.data],
  );
  const [folderChoice, setFolderChoice] = useState<string | null>(null);
  // `null` 表示用户未手动改写过新收藏夹名，选择「新建收藏夹」时默认带入解析出的歌单名（零 effect 派生）。
  const [newFolderName, setNewFolderName] = useState<string | null>(null);
  const [autoDownloadAfterWrite, setAutoDownloadAfterWrite] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  // 默认落到第一个可写收藏夹，与「加入收藏夹」对话框的原行为一致。
  const targetFolderId = folderChoice ?? writableFolders[0]?.id ?? "";
  const effectiveNewFolderName = newFolderName ?? playlistName ?? "";

  /**
   * 直接写入收藏夹，不再弹「加入收藏夹」对话框。
   *
   * 那个对话框原本做三件事：勾选难度、选文件夹、新建文件夹。第一件已经在本面板里做完了
   * （星级范围 + 逐条换选），后两件压缩到 footer 的一行——几百首歌导完还要再过一道
   * 二次确认，等于让用户把刚确认过的东西再确认一遍。
   */
  const submit = async () => {
    if (!writableCandidates.length || submitting || busy) return;
    setSubmitting(true);
    setError(null);
    try {
      let target = targetFolderId;
      if (!target) {
        const name = effectiveNewFolderName.trim();
        if (!name) {
          setError("请选择目标收藏夹，或填写新收藏夹名称。");
          return;
        }
        target = (await desktopApi.createCollection(name, "")).id;
      }
      await desktopApi.addCollectionEntries(target, writableCandidates);
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: collectionSummariesKey }),
        queryClient.invalidateQueries({ queryKey: collectionEntriesKey(target) }),
        queryClient.invalidateQueries({ queryKey: collectionsQueryKey, exact: true }),
      ]);
      onDone(target, autoDownloadAfterWrite);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSubmitting(false);
    }
  };

  return <>
    <div className="pl-input" data-page-guide-pl-input="true" data-collapsed={inputCollapsed || undefined}>
      {inputCollapsed ? <div className="pl-input-collapsed">
        <span>{playlistName ?? "粘贴的曲目列表"} · {declaredTotal ?? rows.length} 首 · {STATUS_SCOPE_LABEL[statusScope]}</span>
        <Button onClick={() => setInputExpanded(true)} size="sm" type="button" variant="secondary">重新解析</Button>
      </div> : <>
        <label htmlFor="playlist-import-input">歌单链接或曲目列表</label>
        <textarea
          className="opp-input"
          id="playlist-import-input"
          value={input}
          disabled={busy}
          onChange={(event) => onInputChange(event.target.value)}
          placeholder={"粘贴网易云歌单链接，例如 https://music.163.com/playlist?id=8671635818\n或直接粘贴曲目列表，每行一首：\nOOPARTS - かめりあ\nDuplicity Shade - Sennzai / HyuN"}
          rows={4}
        />
        <div className="pl-search-options">
          <span className="pl-search-caption">收录状态</span>
          <div aria-label="收录状态范围" className="pl-status-scope" role="group">
            {STATUS_SCOPE_OPTIONS.map((option) => {
              const active = statusScope === option.value;
              return (
                <button
                  aria-pressed={active}
                  data-active={active || undefined}
                  disabled={busy}
                  key={option.value}
                  onClick={() => setStatusScope(option.value)}
                  title={option.title}
                  type="button"
                >
                  {active ? <Check aria-hidden="true" className="pl-status-check" strokeWidth={2.6} /> : null}
                  <span>{option.label}</span>
                </button>
              );
            })}
          </div>
          <label className="pl-fallback-toggle" title="仅当精准字段与别名搜索全部无结果时，再追加一次不带引号的宽松关键词搜索（默认关闭）">
            <input
              checked={allowFreeTextFallback}
              disabled={busy}
              onChange={(event) => setAllowFreeTextFallback(event.target.checked)}
              type="checkbox"
            />
            宽松关键词兜底
          </label>
        </div>
        <div className="pl-input-actions">
          <small>识别到歌单链接时自动读取整张歌单；否则按“歌名 - 歌手”逐行解析。歌单较长时中途可能触发接口限流，页面会暂停并保留已完成的匹配，点击“继续导入”即可接着搜索。</small>
          <Button
            disabled={busy || !input.trim()}
            loading={busy}
            onClick={() => {
              setInputExpanded(false);
              setNewFolderName(null);
              void start(input, { searchRuleset, statusScope, allowFreeTextFallback });
            }}
            size="sm"
            type="button"
            variant="primary"
          >
            {!busy ? <ListMusic className="size-4" /> : null}
            {busy ? "处理中…" : "解析并匹配"}
          </Button>
        </div>
      </>}
    </div>

    {error ? <p className="online-notice" role="alert">{error}<Button onClick={() => setError(null)} size="sm" type="button" variant="ghost">知道了</Button></p> : null}

    {/* 折叠态下顶部摘要已展示歌单名与总曲数，这里不再重复显示，只保留下架提示、请求计数与实时进度（修复 P3）。 */}
    {(() => {
      const showTitle = !inputCollapsed && (Boolean(playlistName) || rows.length > 0);
      const hasLeft = showTitle || unavailableCount > 0;
      const hasRight = requestCount > 0 || phase === "searching";
      if (!hasLeft && !hasRight) return null;
      return <div className="pl-meta">
        <span>
          {showTitle ? `${playlistName ?? "粘贴的曲目列表"} · 共 ${declaredTotal ?? rows.length} 首` : null}
          {unavailableCount ? `${showTitle ? " · " : ""}${unavailableCount} 首因下架等原因未能读取` : null}
        </span>
        <span className="pl-meta-right">
          {requestCount ? <span title={`osu! 接口限流约 ${OSU_RATE_LIMIT_PER_MINUTE} 次/分钟；触发限流时会自动暂停并保留已完成结果，稍后点击“继续导入”即可接着搜索。`}>已请求 {requestCount} 次</span> : null}
          {phase === "searching" ? <span role="status">搜索中 {progress.done}/{progress.total}<progress max={progress.total || 1} value={progress.done} /></span> : null}
        </span>
      </div>;
    })()}

    {/* 结果区常驻包裹层：页面引导的「逐行确认」步骤 target，空状态与列表态都在这里。 */}
    <section className="pl-results" data-page-guide-pl-results="true">
    {rows.length ? <>
      <div className="pl-summary" role="group" aria-label="按匹配状态筛选">
        {filters.map((item) => <button
          key={item.key}
          aria-pressed={filter === item.key}
          data-active={filter === item.key || undefined}
          data-tone={item.tone}
          onClick={() => setFilter(item.key)}
        >{item.label} <strong>{item.count}</strong></button>)}
      </div>

      <div className="pl-batch">
        <div className="pl-scope-modes" role="radiogroup" aria-label="收藏哪些难度">
          <label>
            <input
              type="radio" name="difficulty-scope"
              checked={scope.mode === "all"}
              onChange={() => setScopeMode("all")}
            />
            全部难度
          </label>
          <label>
            <input
              type="radio" name="difficulty-scope"
              checked={scope.mode === "range"}
              onChange={() => setScopeMode("range")}
            />
            仅星级范围
          </label>
        </div>
        <div className="pl-star-presets">
          {STAR_PRESETS.map((preset) => <button
            key={preset.label}
            aria-pressed={scope.min === preset.min && scope.max === preset.max}
            data-active={(scope.min === preset.min && scope.max === preset.max) || undefined}
            onClick={() => applyPreset(preset.min, preset.max)}
          >{preset.label}</button>)}
        </div>
        <Button
          disabled={!pending.length}
          onClick={() => setRows((current) => acceptAllCandidates(current))}
          size="sm"
          title="将“有候选但分数不足”的曲目按首个候选一键收下，之后仍可在列表中逐条修改"
          type="button"
          variant="secondary"
        >收下待定{pending.length ? ` · ${pending.length}` : ""}</Button>
      </div>

      {/* 「全部难度」时轨道本来就是禁用的，整块隐藏，把高度还给列表。 */}
      {scope.mode === "range" ? <div className="pl-tracks">
        <StarTrack
          label="最低星级" value={scope.min} disabled={scope.mode !== "range"}
          onChange={(value) => setStarBound("min", value)}
        />
        <StarTrack
          label="最高星级" value={scope.max} disabled={scope.mode !== "range"}
          onChange={(value) => setStarBound("max", value)}
        />
      </div> : null}

      {/* 分布轴压成一条细条：区间数字与排除数在 footer 主按钮上都有，不再为图例单开一行。 */}
      {availableStars.length ? <div className="pl-distribution">
        <DifficultySpread stars={availableStars} min={scope.min} max={scope.max} />
      </div> : null}

      {preview.error ? <p className="online-notice" role="status">{preview.error}<Button onClick={preview.clearError} size="sm" type="button" variant="ghost">知道了</Button></p> : null}

      {attention.length ? <p className="pl-attention" role="status">
        <AlertTriangle />
        有 {attention.length} 首需要确认（{[summary.uncertain ? `待定 ${summary.uncertain}` : null, summary.unmatched ? `未找到 ${summary.unmatched}` : null, summary.failed ? `失败 ${summary.failed}` : null].filter(Boolean).join(" · ")}），它们不会被自动写入收藏夹。{summary.uncertain ? "待定曲目可点击右侧“收下待定”批量加入。" : ""}
      </p> : null}

      {visible.length ? <ul className="pl-rows">
        {visible.map((row) => <ReviewRow
          key={row.key}
          row={row}
          playing={preview.playingId !== null && preview.playingId === row.selected?.beatmapset.id}
          onChange={(beatmapsetId) => setRows((current) => chooseRowCandidate(current, row.key, beatmapsetId))}
          onSkip={() => setRows((current) => toggleRowSkipped(current, row.key))}
          onRetry={() => void retryRow(row.key)}
          onPreview={() => { if (row.selected) preview.toggle(row.selected.beatmapset.id, row.selected.beatmapset.preview_url); }}
          onOpenSite={(id) => { void desktopApi.openExternal(`https://osu.ppy.sh/beatmapsets/${id}`).catch((caught) => setError(errorMessage(caught))); }}
        />)}
      </ul> : <div className="pl-empty">
        <SearchX aria-hidden="true" />
        <strong>{filter === "all" ? "暂时没有可查看的曲目" : "当前筛选下没有曲目"}</strong>
        <small>{filter === "all" ? "解析歌单后，这里会逐行显示匹配结果。" : "切换筛选条件，或点击“全部”查看所有条目。"}</small>
      </div>}
    </> : <div className="pl-empty">
      <ListMusic aria-hidden="true" />
      <strong>还没有解析任何曲目</strong>
      <small>粘贴链接或曲目列表后点击“解析并匹配”，这里会逐行显示匹配结果。</small>
    </div>}
    </section>

    {/* 写入范围的模式筛选：只影响「加入收藏夹」，不改变列表与匹配流程。 */}
    {rows.length ? <div className="pl-mode-scope">
      <span className="pl-mode-caption">写入模式</span>
      <ImportRulesetPicker value={importRulesets} onChange={toggleImportRulesets} />
      {!importRulesets.length ? <small className="pl-mode-hint">请至少选择一种模式</small>
        : writableCandidates.length ? null
        : <small className="pl-mode-hint">所选模式下没有可写入的难度</small>}
    </div> : null}

    <footer className="pl-footer">
      <div>
        {busy ? <Button onClick={cancel} size="sm" type="button" variant="secondary">停止匹配</Button> : null}
        {!busy && resumable > 0 ? <Button
          disabled={cooldownLeft > 0}
          onClick={() => void resume()}
          size="sm"
          title={cooldownLeft > 0
            ? `接口限流冷却中，还需等待 ${cooldownLeft} 秒`
            : `接着搜索剩下的 ${resumable} 首，已完成的匹配不会重做`}
          type="button"
          variant="secondary"
        ><Play className="size-3.5" />{cooldownLeft > 0 ? `限流等待 ${cooldownLeft}s` : "继续导入"}</Button> : null}
        {rows.length && !busy ? <Button onClick={() => { setNewFolderName(null); reset(); }} size="sm" type="button" variant="ghost"><X className="size-3.5" />清空</Button> : null}
      </div>
      {rows.length ? <div className="pl-target">
        {/*
          标签必须用 htmlFor 显式关联，不能把 select 包在 label 里：
          包起来时点文字只会让下拉获得焦点，不会展开列表，用户会以为"点不动"。
        */}
        <label htmlFor="pl-target-folder">目标收藏夹</label>
        <select
          id="pl-target-folder"
          value={targetFolderId}
          // 搜索与选目标文件夹互不影响，只在真正写入时锁住，避免用户以为控件坏了。
          disabled={submitting}
          onChange={(event) => { setFolderChoice(event.target.value); setNewFolderName(null); }}
        >
          {writableFolders.map((folder) => <option key={folder.id} value={folder.id}>{folder.name}</option>)}
          <option value="">＋ 新建收藏夹…</option>
        </select>
        {targetFolderId === "" ? <Input
          className="pl-target-name"
          aria-label="新收藏夹名称"
          value={effectiveNewFolderName}
          onChange={(event) => setNewFolderName(event.target.value)}
          placeholder="例如：想练的流图"
        /> : null}
        <label className="pl-auto-download">
          <input
            type="checkbox"
            checked={autoDownloadAfterWrite}
            disabled={submitting}
            onChange={(event) => setAutoDownloadAfterWrite(event.target.checked)}
          />
          写入后立即补齐谱面
        </label>
        {foldersQuery.isError ? <Button onClick={() => void foldersQuery.refetch()} size="sm" title="读取收藏夹失败，点击重试" type="button" variant="secondary">重试</Button> : null}
      </div> : null}
      <Button
        disabled={!writableCandidates.length || submitting || busy}
        loading={submitting}
        title={!importRulesets.length
          ? "请至少选择一种模式"
          : busy
            ? "全部曲目匹配完成（或点击左侧“停止匹配”主动截断）后才能写入收藏夹"
            : undefined}
        onClick={() => void submit()}
        size="sm"
        type="button"
        variant="primary"
      >
        {submitting
          ? "正在写入…"
          : busy
            ? "匹配中，完成后可写入"
            : `加入收藏夹 · ${summary.selected} 首（${writableCandidates.length} 个难度${excluded > 0 ? `，另 ${excluded} 个被星级条件排除` : ""}${modeExcluded > 0 ? `，另有 ${modeExcluded} 个不在所选模式` : ""}）`}
      </Button>
    </footer>
  </>;
}

function PlaylistImportShell({ session }: { session: PlaylistImportSession }) {
  const { ruleset } = useMode();
  const navigate = useNavigate();
  // 写入成功后直接带用户去收藏夹页确认结果，闭环有出口。
  return <div
    className="playlist-import-page space-y-5"
    onMouseDown={(event) => {
      // 屏蔽中键自动滚动：长列表页里误按中键会进入 autoscroll 模式滚动整页，
      // 逐行确认的阅读流会被打断；页面滚动与引导定位也无需它。
      if (event.button === 1) event.preventDefault();
    }}
  >
    <PageHeader title="歌单导入" />
    <PlaylistImportContents
      ruleset={ruleset}
      importer={session.importer}
      input={session.input}
      onInputChange={session.setInput}
      onDone={(folderId, autoDownload) =>
        navigate("/collections", autoDownload ? { state: { autoDownloadFolderId: folderId } } : undefined)
      }
    />
  </div>;
}

/** 无 Provider 时的本地会话（单元测试、独立使用）：离开页面仍是全新会话。 */
function LocalPlaylistImportPage() {
  const { ruleset } = useMode();
  const [input, setInput] = useState("");
  const importer = usePlaylistImport(ruleset);
  return <PlaylistImportShell session={{ input, setInput, importer }} />;
}

/**
 * 歌单导入页（侧边栏普通路由）。
 *
 * 与其他功能页同一形态：PageHeader 标题 + 内容区随 AppShell 内容框滚动。
 * 首次进入的页面引导由 pageTourContent.ts 的 /playlist-import 条目提供。
 *
 * 生产环境一定有 `PlaylistImportProvider`（挂在路由外层），
 * 中途切页不会丢失匹配进度与已确认结果。
 */
export default function PlaylistImportPage() {
  const session = usePlaylistImportSession();
  if (session) return <PlaylistImportShell session={session} />;
  return <LocalPlaylistImportPage />;
}
