import { useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { ArrowRight, ListMusic, Pause, Play, SearchX } from "lucide-react";
import { useMode } from "../../app/ModeContext";
import { AppDialog } from "../../shared/components/AppDialog";
import { PageHeader } from "../../shared/components/PageHeader";
import { Button, Input } from "../../shared/components/ui";
import { errorMessage } from "../../shared/lib/format";
import { desktopApi } from "../../shared/lib/tauri";
import type { Ruleset } from "../../shared/types/osu";
import {
  collectionEntriesKey,
  collectionSummariesKey,
  collectionsQueryKey,
  useCollectionSummaries,
} from "../collections/api";
import { ImportRulesetPicker } from "../collections/ImportRulesetPicker";
import { filterEntriesByRuleset, readImportRulesets, writeImportRulesets } from "../collections/importRuleset";
import { useSettings } from "../settings/api";
import { usePlaylistImportSession, usePlaylistImportSessionState, type PlaylistImportSession } from "./PlaylistImportContext";
import { PlaylistCandidateDialog, PlaylistReviewRow } from "./PlaylistReviewRow";
import { PlaylistSourceForm } from "./PlaylistSourceForm";
import { DifficultySpread, StarTrack } from "./PlaylistStarControls";
import {
  ALL_DIFFICULTIES,
  STAR_PRESETS,
  acceptAllCandidates,
  attentionRows,
  clampStar,
  chooseRowCandidate,
  filterRows,
  pendingCandidateRows,
  searchProgress,
  summarizeRows,
  toggleRowSkipped,
  toCollectionCandidates,
  type PlaylistRow,
  type PlaylistRowFilter,
} from "./playlistImportModel";
import { useAudioPreview } from "./useAudioPreview";
import "./playlistImport.css";

type ReviewFilter = PlaylistRowFilter | "attention";

function PlaylistImportContents({ ruleset, session, onDone }: {
  ruleset: Ruleset;
  session: PlaylistImportSession;
  onDone: (folderId: string, autoDownload: boolean) => void;
}) {
  const { importer, inputMode, inputs, scope, setScope, writeDraft, setWriteDraft, writeLockRef } = session;
  const {
    rows, setRows, phase, playlistName, error, stopReason, cooldownLeft, statusScope,
    allowFreeTextFallback, start, retryRow, resume, cancel, reset,
  } = importer;
  const { folderChoice, newFolderName, autoDownload, createdFolder, submitting, error: writeError } = writeDraft;
  const [filter, setFilter] = useState<ReviewFilter>("all");
  const [importRulesets, setImportRulesets] = useState<Ruleset[]>(readImportRulesets);
  const [editingSource, setEditingSource] = useState(false);
  const [confirmSource, setConfirmSource] = useState<"replace" | "clear" | null>(null);
  const [candidateKey, setCandidateKey] = useState<string | null>(null);
  const [undoBatch, setUndoBatch] = useState<Map<PlaylistRow, PlaylistRow> | null>(null);
  const [reviewError, setReviewError] = useState<string | null>(null);
  const reviewHeading = useRef<HTMLHeadingElement>(null);
  const candidateTrigger = useRef<HTMLButtonElement>(null);
  const sourceTrigger = useRef<HTMLElement>(null);
  const settings = useSettings();
  const preview = useAudioPreview(settings.data?.preview_volume ?? 65);
  const queryClient = useQueryClient();
  const foldersQuery = useCollectionSummaries(rows.length > 0);

  const summary = summarizeRows(rows);
  const progress = searchProgress(rows);
  const reading = phase === "loading";
  const matching = phase === "searching" || summary.searching > 0;
  const busy = reading || matching;
  const attention = attentionRows(rows);
  const pending = pendingCandidateRows(rows);
  const resumable = summary.pending + summary.failed;
  const activeRow = rows.find((row) => row.key === candidateKey);
  const visible = filter === "attention" ? attention : filterRows(rows, filter);
  const filters: Array<{ key: ReviewFilter; label: string; count: number }> = [
    { key: "all", label: "全部", count: summary.total },
    { key: "attention", label: "需处理", count: attention.length },
    { key: "selected", label: "已选", count: summary.selected },
    { key: "uncertain", label: "待确认", count: filterRows(rows, "uncertain").length },
    { key: "unmatched", label: "未找到", count: filterRows(rows, "unmatched").length },
    { key: "failed", label: "搜索失败", count: filterRows(rows, "failed").length },
    { key: "skipped", label: "已排除", count: summary.skipped },
  ];

  const allCandidates = toCollectionCandidates(rows, ruleset);
  const candidates = scope.mode === "all" ? allCandidates : toCollectionCandidates(rows, ruleset, scope);
  const writableCandidates = filterEntriesByRuleset(candidates, importRulesets);
  const excluded = allCandidates.length - candidates.length;
  const modeExcluded = candidates.length - writableCandidates.length;
  const availableStars = scope.mode === "range"
    ? [...new Set(rows.filter((row) => !row.skipped).flatMap((row) => (
      row.selected?.beatmapset.beatmaps?.map((beatmap) => beatmap.difficulty_rating) ?? []
    )).filter(Number.isFinite))]
    : [];

  const writableFolders = (foldersQuery.data?.folders ?? []).filter((folder) => !folder.read_only);
  const options = createdFolder && !writableFolders.some((folder) => folder.id === createdFolder.id)
    ? [createdFolder, ...writableFolders]
    : writableFolders;
  const targetFolderId = folderChoice ?? options[0]?.id ?? "";
  const targetFolder = options.find((folder) => folder.id === targetFolderId);
  const targetMissing = targetFolderId !== "" && !targetFolder;
  const foldersWaiting = !foldersQuery.data && !targetFolder;
  const effectiveNewFolderName = newFolderName ?? playlistName ?? "";
  const canWrite = !busy && !submitting && !foldersWaiting && !targetMissing
    && writableCandidates.length > 0 && Boolean(targetFolder || effectiveNewFolderName.trim());

  function setStarBound(bound: "min" | "max", value: number) {
    const next = clampStar(value);
    setScope((current) => bound === "min"
      ? { mode: "range", min: next, max: Math.max(next, current.max) }
      : { mode: "range", min: Math.min(next, current.min), max: next });
  }

  function startImport() {
    setEditingSource(false);
    setFilter("all");
    setUndoBatch(null);
    setReviewError(null);
    setWriteDraft((current) => ({ ...current, newFolderName: null, error: null }));
    preview.stop();
    void start(inputs[inputMode], {
      inputMode, searchRuleset: importRulesets.length === 1 ? importRulesets[0] : null,
      statusScope, allowFreeTextFallback,
    });
    reviewHeading.current?.focus();
  }

  function requestStart() {
    if (rows.length) {
      sourceTrigger.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      setConfirmSource("replace");
    } else {
      startImport();
    }
  }

  function applyBatch() {
    const accepted = acceptAllCandidates(rows);
    const previous = new Map<PlaylistRow, PlaylistRow>();
    accepted.forEach((row, index) => { if (row !== rows[index]) previous.set(row, rows[index]); });
    setRows(accepted);
    setUndoBatch(previous);
  }

  async function submit() {
    if (!canWrite || writeLockRef.current) return;
    writeLockRef.current = true;
    setWriteDraft((current) => ({ ...current, submitting: true, error: null }));
    let created = false;
    try {
      let target = targetFolderId;
      if (!target) {
        const name = effectiveNewFolderName.trim();
        target = (await desktopApi.createCollection(name, "")).id;
        created = true;
        setWriteDraft((current) => ({ ...current, folderChoice: target, createdFolder: { id: target, name } }));
      }
      await desktopApi.addCollectionEntries(target, writableCandidates);
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: collectionSummariesKey }),
        queryClient.invalidateQueries({ queryKey: collectionEntriesKey(target) }),
        queryClient.invalidateQueries({ queryKey: collectionsQueryKey, exact: true }),
      ]);
      onDone(target, autoDownload);
    } catch (caught) {
      const message = errorMessage(caught);
      setWriteDraft((current) => ({ ...current, error: created
        ? `收藏夹已创建，添加条目失败。重试会使用同一个收藏夹。 ${message}`
        : message }));
      if (created) void queryClient.invalidateQueries({ queryKey: collectionSummariesKey });
    } finally {
      writeLockRef.current = false;
      setWriteDraft((current) => ({ ...current, submitting: false }));
    }
  }

  const paused = stopReason === "rate-limit" ? "请求受限，匹配已暂停"
    : stopReason === "network" ? "连接失败，匹配已暂停"
    : stopReason === "manual" ? rows.length === 0 ? "读取已取消" : "匹配已停止"
    : null;
  const reviewStatus = reading ? "正在读取歌单"
    : matching ? "正在匹配谱面"
    : paused ?? (rows.length ? "匹配结束" : "");

  return <>
    <PlaylistSourceForm session={session} collapsed={rows.length > 0 && !editingSource} busy={busy}
      onEdit={() => setEditingSource(true)} onStart={requestStart} />

    <section className="pl-review" data-empty={rows.length === 0 && !reading ? "true" : undefined} aria-labelledby="pl-review-title" data-page-guide-pl-results="true">
      <div className="pl-section-head">
        <div>
          <h2 id="pl-review-title" className="text-balance" ref={reviewHeading} tabIndex={-1}>匹配与复核</h2>
          {reviewStatus ? <p className="text-pretty"><strong>{reviewStatus}</strong>{rows.length ? ` · 已处理 ${progress.done} / ${progress.total} 首` : ""}</p> : null}
          <span className="sr-only" role="status">{reviewStatus}</span>
        </div>
        <div className="pl-toolbar">
          {busy ? <Button type="button" size="sm" onClick={cancel}>
            <Pause className="size-3.5" />{reading ? "取消读取" : "停止匹配"}
          </Button> : null}
          {!busy && resumable > 0 ? <Button type="button" size="sm" disabled={submitting || cooldownLeft > 0} onClick={() => void resume()}>
            <Play className="size-3.5" />{cooldownLeft > 0 ? `限流等待 ${cooldownLeft}s` : `继续匹配 · ${resumable} 首`}
          </Button> : null}
          {rows.length > 0 && !busy ? <Button type="button" variant="ghost" size="sm" disabled={submitting}
            onClick={(event) => { sourceTrigger.current = event.currentTarget; setConfirmSource("clear"); }}>清空结果</Button> : null}
        </div>
      </div>
      {reading || matching ? <progress className="pl-progress" aria-label={reading ? "读取歌单" : "谱面匹配进度"}
        max={reading ? undefined : progress.total || 1} value={reading ? undefined : progress.done} /> : null}
      {error && rows.length > 0 ? <p className="pl-inline-error" role="alert">{error}</p> : null}
      {reviewError || preview.error ? <p className="pl-inline-error" role="status">{reviewError ?? preview.error}
        <Button type="button" variant="ghost" size="sm" onClick={() => { setReviewError(null); preview.clearError(); }}>关闭提示</Button>
      </p> : null}
      {rows.length ? <>
        <div className="pl-review-tools">
          <div className="pl-filters" role="group" aria-label="按匹配状态筛选">
            {filters.map(({ key, label, count }) => <Button key={key} type="button" variant="ghost" size="sm"
              data-attention={key === "attention" && count > 0 || undefined}
              aria-pressed={filter === key} onClick={() => setFilter(key)}>{label} <span>{count}</span></Button>)}
          </div>
          {undoBatch ? <Button type="button" size="sm" disabled={submitting} onClick={() => {
            setRows((current) => current.map((row) => undoBatch.get(row) ?? row));
            setUndoBatch(null);
          }}>撤销批量选择</Button> : null}
          {pending.length ? <Button type="button" size="sm" disabled={busy || submitting} onClick={applyBatch}>
            采用 {pending.length} 首的首选候选
          </Button> : null}
        </div>
        {attention.length ? <p className="pl-attention">{attention.length} 首需要确认，暂不计入写入数量。</p> : null}
        {visible.length ? (
          <ul className="pl-rows">
            {visible.map((row) => <PlaylistReviewRow key={row.key} row={row} preview={preview} editingDisabled={submitting}
              retryDisabled={busy || submitting || stopReason === "network" || stopReason === "rate-limit"}
              onChoose={(trigger) => { candidateTrigger.current = trigger; setCandidateKey(row.key); }}
              onSkip={() => setRows((current) => toggleRowSkipped(current, row.key))}
              onRetry={() => void retryRow(row.key)}
              onOpenSite={(id) => { void desktopApi.openExternal(`https://osu.ppy.sh/beatmapsets/${id}`).catch((caught) => setReviewError(errorMessage(caught))); }}
            />)}
          </ul>
        ) : <div className="pl-empty"><SearchX className="size-4" aria-hidden="true" /><span>当前筛选下没有曲目</span>
          <Button type="button" size="sm" variant="ghost" onClick={() => setFilter("all")}>查看全部</Button>
        </div>}
      </> : !reading ? <div className="pl-empty pl-empty--idle"><ListMusic className="size-4" aria-hidden="true" />
        <span>在上方粘贴歌单链接或曲目列表，解析后可在这里逐首核对封面、试听并写入收藏夹。</span>
        <Button type="button" size="sm" variant="ghost" onClick={() => document.getElementById("playlist-import-input")?.focus()}>去输入</Button>
      </div> : null}
    </section>

    {rows.length ? <>
      <section className="pl-write" aria-labelledby="pl-write-title" data-page-guide-pl-write="true">
        <div className="pl-section-head"><h2 id="pl-write-title">写入收藏夹</h2></div>
        <fieldset className="pl-write-controls" disabled={submitting}>
          <legend className="sr-only">写入选项</legend>
          <div className="pl-write-grid">
            <div className="pl-field">
              <label htmlFor="pl-target-folder">目标收藏夹</label>
              <select id="pl-target-folder" className="opp-input" value={targetFolderId}
                disabled={foldersWaiting} aria-describedby={foldersWaiting || targetMissing ? "pl-folder-hint" : undefined}
                onChange={(event) => setWriteDraft((current) => ({ ...current, folderChoice: event.target.value, newFolderName: null, error: null }))}>
                {targetMissing ? <option value={targetFolderId} disabled>目标已不可用，请重新选择</option> : null}
                {options.map((folder) => <option key={folder.id} value={folder.id}>{folder.name}</option>)}
                <option value="">{foldersWaiting ? "等待收藏夹列表" : "＋ 新建收藏夹…"}</option>
              </select>
              {foldersWaiting || targetMissing ? <small id="pl-folder-hint">
                {foldersQuery.isError ? "读取收藏夹失败，重试后选择目标。" : targetMissing ? "目标已不可用。" : "正在读取收藏夹…"}
              </small> : null}
              {foldersQuery.isError ? <Button onClick={() => void foldersQuery.refetch()} size="sm" type="button">重试读取收藏夹</Button> : null}
              {!foldersWaiting && !targetFolderId ? <Input aria-label="新收藏夹名称" value={effectiveNewFolderName}
                onChange={(event) => setWriteDraft((current) => ({ ...current, newFolderName: event.target.value, error: null }))}
                placeholder="输入新收藏夹名称" /> : null}
              <label className="pl-check"><input type="checkbox" checked={autoDownload}
                onChange={(event) => setWriteDraft((current) => ({ ...current, autoDownload: event.target.checked }))} />
                写入后立即补齐谱面
              </label>
            </div>
            <div className="pl-field">
              <span className="pl-field-label">写入模式</span>
              <ImportRulesetPicker value={importRulesets} onChange={(next) => { setImportRulesets(next); writeImportRulesets(next); }} />
              {!importRulesets.length ? <small>请至少选择一种模式</small> : null}
            </div>
          </div>
          <div className="pl-difficulties">
            <div className="pl-scope-modes" role="radiogroup" aria-label="收藏哪些难度">
              <label><input type="radio" name="difficulty-scope" checked={scope.mode === "all"}
                onChange={() => setScope(ALL_DIFFICULTIES)} />全部难度</label>
              <label><input type="radio" name="difficulty-scope" checked={scope.mode === "range"}
                onChange={() => setScope((current) => ({ ...current, mode: "range" }))} />仅星级范围</label>
            </div>
            <div className="pl-star-presets" role="group" aria-label="星级预设">
              {STAR_PRESETS.map(({ label, min, max }) => <Button type="button" variant="ghost" size="sm" key={label}
                aria-pressed={scope.min === min && scope.max === max && (scope.mode === "all") === (label === "全部")}
                onClick={() => setScope(min === 0 && max === 10 ? ALL_DIFFICULTIES : { mode: "range", min, max })}>{label}</Button>)}
            </div>
          </div>
          {scope.mode === "range" ? <>
            <div className="pl-tracks">
              <StarTrack label="最低星级" value={scope.min} disabled={submitting} onChange={(value) => setStarBound("min", value)} />
              <StarTrack label="最高星级" value={scope.max} disabled={submitting} onChange={(value) => setStarBound("max", value)} />
            </div>
            {availableStars.length ? <DifficultySpread stars={availableStars} min={scope.min} max={scope.max} /> : null}
          </> : null}
        </fieldset>
        {writeError ? <p className="pl-inline-error" role="alert">{writeError}</p> : null}
      </section>
      <footer className="pl-write-bar">
        <div id="pl-write-summary">
          <strong>{writableCandidates.length} 条可写入收藏夹</strong>
          <span>{targetFolder?.name ?? (effectiveNewFolderName.trim() ? `新建 · ${effectiveNewFolderName.trim()}` : "请选择目标收藏夹")}</span>
          <small>{[
            busy ? "匹配结束后可写入" : !writableCandidates.length && !attention.length ? "所选范围内没有可写入条目" : null,
            attention.length ? `${attention.length} 首待处理` : null,
            summary.pending ? `${summary.pending} 首尚未匹配` : null,
            summary.skipped ? `${summary.skipped} 首已排除` : null,
            excluded ? `${excluded} 个被星级条件排除` : null,
            modeExcluded ? `${modeExcluded} 个不在所选模式` : null,
          ].filter(Boolean).join(" · ")}</small>
          {writeError ? <small className="pl-write-failure">写入失败，可重试。</small> : null}
        </div>
        <Button type="button" variant="primary" loading={submitting} disabled={!canWrite} aria-describedby="pl-write-summary"
          onClick={() => void submit()}>{submitting ? "正在写入…" : writeError ? "重试写入" : "写入收藏夹"}<ArrowRight className="size-4" /></Button>
      </footer>
    </> : null}

    {activeRow ? <PlaylistCandidateDialog key={activeRow.key} row={activeRow} preview={preview} onClose={() => {
      preview.stop();
      preview.clearError();
      setCandidateKey(null);
    }}
      onRestoreFocus={() => {
        if (candidateTrigger.current?.isConnected) candidateTrigger.current.focus();
        else reviewHeading.current?.focus();
      }}
      onChange={(id) => {
        setRows((current) => chooseRowCandidate(current, activeRow.key, id));
        preview.stop();
        preview.clearError();
        setCandidateKey(null);
      }} /> : null}

    {confirmSource ? <AppDialog open size="sm" title={confirmSource === "clear" ? "清空匹配结果？" : "重新匹配歌单？"}
      description="当前匹配与手动校正会被清空。"
      onOpenChange={(open) => { if (!open) setConfirmSource(null); }}
      onCloseAutoFocus={(event) => {
        event.preventDefault();
        if (sourceTrigger.current?.isConnected) sourceTrigger.current.focus();
        else reviewHeading.current?.focus();
      }}
      footer={<>
        <Button type="button" variant="ghost" onClick={() => setConfirmSource(null)}>返回</Button>
        <Button type="button" variant="danger" onClick={() => {
          setConfirmSource(null);
          if (confirmSource === "replace") startImport();
          else {
            reset();
            preview.stop();
            setUndoBatch(null);
            setReviewError(null);
            setEditingSource(true);
            setWriteDraft((current) => ({ ...current, newFolderName: null, error: null }));
          }
        }}>{confirmSource === "clear" ? "清空结果" : "重新匹配"}</Button>
      </>}><p className="pl-dialog-note">已写入收藏夹的条目会保留。</p></AppDialog> : null}
  </>;
}

function PlaylistImportShell({ session }: { session: PlaylistImportSession }) {
  const { ruleset } = useMode();
  const navigate = useNavigate();
  return <div className="playlist-import-page" onMouseDown={(event) => { if (event.button === 1) event.preventDefault(); }}>
    <PageHeader title="歌单导入" />
    <div className="pl-workspace">
      <PlaylistImportContents ruleset={ruleset} session={session} onDone={(folderId, autoDownload) =>
        navigate("/collections", autoDownload ? { state: { autoDownloadFolderId: folderId } } : undefined)} />
    </div>
  </div>;
}

function LocalPlaylistImportPage() {
  return <PlaylistImportShell session={usePlaylistImportSessionState()} />;
}

export default function PlaylistImportPage() {
  const session = usePlaylistImportSession();
  return session ? <PlaylistImportShell session={session} /> : <LocalPlaylistImportPage />;
}
