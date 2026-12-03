import * as Dialog from "@radix-ui/react-dialog";
import { useQueryClient } from "@tanstack/react-query";
import { AlertCircle, Check, Clock3, Download, FolderOpen, ListChecks, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { RemoveScroll } from "react-remove-scroll";
import { PaginatedList } from "../../shared/components/PaginatedList";
import { Button } from "../../shared/components/ui";
import { errorMessage, formatBytes } from "../../shared/lib/format";
import { desktopApi } from "../../shared/lib/tauri";
import type { BeatmapDownloadJob, OsuClient } from "../../shared/types/osu";
import { downloadSelectionItems, isDownloadDone, listenToDownloadJobs, removeDownloadSelection, requestBeatmapDownload, useDownloadJobs, useDownloadSelection } from "./api";
import "./downloadUi.css";

const phaseLabels: Record<BeatmapDownloadJob["phase"], string> = {
  queued: "排队中", checking: "准备中", downloading: "下载中", installing: "导入中",
  writing: "写回收藏夹", completed: "已完成", failed: "未全部完成", cancelled: "已取消",
};

function speed(rate: number | null) {
  return rate && rate > 0 ? `${formatBytes(Math.round(rate))}/s` : null;
}

export function DownloadCenter() {
  const [open, setOpen] = useState(false);
  const [retried, setRetried] = useState<number[]>([]);
  const [viewed, setViewed] = useState<Set<number>>(() => new Set());
  const [syncError, setSyncError] = useState<string | null>(null);
  const jobs = useDownloadJobs();
  const selection = useDownloadSelection();
  const queryClient = useQueryClient();
  const seen = useRef(new Set<number>());

  useEffect(() => {
    let closed = false;
    let stop: (() => void) | undefined;
    let retry: number | undefined;
    const connect = () => {
      void listenToDownloadJobs().then((dispose) => {
        if (closed) dispose();
        else { stop = dispose; setSyncError(null); }
      }).catch((error) => {
        if (closed) return;
        setSyncError(errorMessage(error));
        retry = window.setTimeout(connect, 3_000);
      });
    };
    connect();
    return () => { closed = true; window.clearTimeout(retry); stop?.(); };
  }, []);

  useEffect(() => {
    for (const job of jobs) {
      if (!isDownloadDone(job) || seen.current.has(job.id)) continue;
      seen.current.add(job.id);
      if (job.collection) {
        void queryClient.invalidateQueries({ queryKey: ["collections"] });
        void queryClient.invalidateQueries({ queryKey: ["collection-entries"] });
      }
      if (job.imported) void queryClient.invalidateQueries({ queryKey: ["local-beatmap-presence"] });
    }
  }, [jobs, queryClient]);

  const live = jobs.filter((job) => !isDownloadDone(job));
  const current = live[0];
  const history = jobs.filter(isDownloadDone).reverse();
  const unread = history.filter((job) => !viewed.has(job.id)).length;
  const rate = current?.phase === "downloading" ? speed(current.rate) : null;
  const beginSelection = async () => {
    setOpen(false);
    await downloadSelectionItems(selection);
  };
  const retry = async (job: BeatmapDownloadJob) => {
    setOpen(false);
    if (await requestBeatmapDownload({ title: job.title, retry: { id: job.id, collection: job.collection } })) {
      setRetried((all) => [...all, job.id]);
    }
  };
  const renderJob = (job: BeatmapDownloadJob) => <DownloadJobCard key={job.id} job={job} retried={retried.includes(job.id)} onRetry={() => void retry(job)} />;
  return <Dialog.Root open={open} onOpenChange={(next) => {
    setOpen(next);
    setViewed(new Set(jobs.filter(isDownloadDone).map((job) => job.id)));
  }}>
    <Dialog.Trigger asChild>
      <button aria-label="下载中心" className="mr-2 flex h-full min-w-11 items-center justify-center gap-2 px-2 text-xs tabular-nums text-[var(--text-muted)] hover:bg-[var(--surface-interactive-hover)] hover:text-[var(--text)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--theme-primary)]" data-page-guide-online-download="true" type="button">
        <Download size={17} className={current ? "text-[var(--theme-primary)]" : ""} />
        {current ? <span title={current.title}>{current.progress.total ? `${current.progress.processed}/${current.progress.total}` : phaseLabels[current.phase]}{rate ? ` · ${rate}` : ""}</span> : unread ? <span title="未查看的下载结果" className="text-[var(--theme-primary)]">{unread}</span> : selection.length ? <span>{selection.length}</span> : null}
      </button>
    </Dialog.Trigger>
    <Dialog.Portal>
      <div aria-hidden="true" data-state={open ? "open" : "closed"} data-opp-motion="scrim" className="pointer-events-auto fixed inset-0 z-[250] bg-black/25" />
      <RemoveScroll
        allowPinchZoom
        as={Dialog.Content}
        removeScrollBar={false}
        data-dialog-layout="popover"
        data-opp-motion="anchored"
        className="download-center fixed right-3 top-[calc(var(--titlebar-height)+8px)] z-[255] flex max-h-[calc(100dvh-var(--titlebar-height)-20px)] w-[min(485px,calc(100vw-24px))] flex-col overflow-hidden rounded-2xl border text-[var(--text)] outline-none"
      >
        <header className="flex items-center gap-3 border-b border-[var(--line-subtle)] px-4 py-3">
          <span className="download-center-icon" aria-hidden="true"><Download size={19} /></span>
          <div className="min-w-0 flex-1">
            <Dialog.Title className="text-base font-semibold">下载中心</Dialog.Title>
            <Dialog.Description className="sr-only">查看谱面下载任务和待下载清单</Dialog.Description>
            {!!live.length && <p className="text-xs text-[var(--text-muted)]">{live.length} 个任务进行中或排队</p>}
          </div>
          <Dialog.Close asChild><Button aria-label="关闭下载中心" size="icon" variant="ghost"><X size={17} /></Button></Dialog.Close>
        </header>
        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
          {syncError && <p role="alert" data-tone="error" className="download-notice text-sm">{syncError}</p>}
          {selection.length > 0 && <section className="download-selection-card p-3" aria-label="待下载清单">
            <div className="flex items-center justify-between gap-3">
              <h3 className="flex items-center gap-2 text-sm font-semibold"><ListChecks size={17} className="download-speed" />已选 {selection.length.toLocaleString()} 首</h3>
              <Button onClick={() => void beginSelection()} size="sm" variant="primary"><Download size={15} />开始下载</Button>
            </div>
            <PaginatedList items={selection} pageSize={6} label="待下载清单">{(items) => <ul className="mt-2 divide-y divide-[var(--line-subtle)]">
              {items.map((item) => <li key={item.id} className="flex items-center gap-2 py-1 text-xs">
                <span className="min-w-0 flex-1 truncate">{item.artist} — {item.title}</span>
                <Button aria-label={`移除 ${item.title}`} size="icon" variant="ghost" onClick={() => removeDownloadSelection([item])}><X size={14} /></Button>
              </li>)}
            </ul>}</PaginatedList>
            <Button onClick={() => removeDownloadSelection(selection)} size="sm" variant="ghost">清空清单</Button>
          </section>}
          {!jobs.length && !selection.length && !syncError && <div className="flex flex-col items-center gap-3 py-8 text-[var(--text-muted)]">
            <span className="download-center-icon" aria-hidden="true"><Download size={21} /></span>
            <p className="text-sm">暂无谱面下载任务</p>
          </div>}
          {!!live.length && <section className="space-y-2" aria-label="下载队列">
            <h3 className="download-section-title">下载队列</h3>
            {live.map(renderJob)}
          </section>}
          {!!history.length && <section className="space-y-2" aria-label="下载记录">
            <h3 className="download-section-title">下载记录</h3>
            {history.map(renderJob)}
          </section>}
        </div>
      </RemoveScroll>
    </Dialog.Portal>
  </Dialog.Root>;
}

function DownloadJobCard({ job, retried, onRetry }: { job: BeatmapDownloadJob; retried: boolean; onRetry: () => void }) {
  const [action, setAction] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<{ message: string; error?: boolean } | null>(null);
  const run = async (name: string, work: () => Promise<void>) => {
    setAction(name);
    setFeedback(null);
    try { await work(); }
    catch (error) { setFeedback({ message: errorMessage(error), error: true }); }
    finally { setAction(null); }
  };
  const result = job.result;
  const progress = job.progress;
  const done = isDownloadDone(job);
  const failures = result?.failures ?? [];
  const paths = result?.completed_paths ?? [];
  const rate = job.phase === "downloading" ? speed(job.rate) : null;
  const canRetry = !retried && (job.phase === "failed" || job.phase === "cancelled") &&
    (job.collection || !result || result.completed + result.skipped < result.total || !result.total);
  const openWith = (client: OsuClient) => run(client, async () => {
    const outcome = await desktopApi.openBeatmapFiles(client, paths);
    setFeedback({
      message: `已导入 ${outcome.opened} 个曲包${client === "stable" && outcome.opened ? "。Stable 运行中时可按 F5 刷新歌曲列表" : ""}${outcome.failures.length ? `。 ${outcome.failures.join("；")}` : ""}。`,
      error: outcome.failed > 0,
    });
  });
  const Icon = job.phase === "failed" ? AlertCircle : job.phase === "completed" ? Check : job.phase === "queued" ? Clock3 : job.phase === "cancelled" ? X : Download;
  return <article className="download-task-card space-y-2.5 p-3 text-sm" data-phase={job.phase}>
    <div className="flex items-center gap-2.5">
      <span className="download-task-icon" aria-hidden="true"><Icon size={16} /></span>
      <h4 className="min-w-0 flex-1 truncate font-medium" title={job.title}>{job.title}</h4>
      <span className="download-task-status shrink-0 text-[11px]">{job.cancelling ? "取消中" : phaseLabels[job.phase]}</span>
    </div>
    {!done && job.phase !== "queued" && <div className="space-y-1">
      {progress.total > 0 && <progress aria-label={`${job.title} 下载进度`} className="download-meter" max={progress.total} value={Math.min(progress.total, progress.processed + (progress.total_bytes && progress.phase === "downloading" ? Math.min(1, (progress.downloaded_bytes ?? 0) / progress.total_bytes) : 0))} />}
      <div className="flex justify-between gap-2 text-xs text-[var(--text-muted)]">
        <span className="min-w-0 truncate" title={job.message ?? progress.current_title ?? undefined}>{job.message ?? progress.current_title ?? progress.message}</span>
        <span className="download-speed shrink-0 font-semibold tabular-nums">{rate ?? (job.phase === "downloading" ? "—" : "")}</span>
      </div>
      {progress.total > 0 && <div className="flex justify-between gap-2 text-xs tabular-nums text-[var(--text-muted)]">
        <span>{progress.processed}/{progress.total} 个谱面集</span>
        {progress.downloaded_bytes ? <span>{formatBytes(progress.downloaded_bytes)}{progress.total_bytes ? ` / ${formatBytes(progress.total_bytes)}` : ""}</span> : null}
      </div>}
    </div>}
    {done && result && <p className="text-xs text-[var(--text-muted)]">
      {result.total ? `已保存 ${result.completed} · 跳过 ${result.skipped} · 失败 ${result.failed}` : job.phase === "completed" ? "无需下载谱面" : null}
      {job.imported ? ` · 已导入 ${job.imported}` : ""}
      {job.written_folders !== null ? ` · 已写回 ${job.written_folders} 个收藏夹` : ""}
      {job.write_deferred ? " · 待游戏退出后写回" : ""}
      {job.remaining_items ? ` · 另有 ${job.remaining_items.toLocaleString()} 首未纳入本批` : ""}
    </p>}
    {job.error && <p className="download-notice text-xs" data-tone="error">{job.error.message}</p>}
    {(failures.length > 0 || job.import_errors.length > 0) && <details className="download-notice text-xs" data-tone="warning">
      <summary className="cursor-pointer">失败明细</summary>
      <ul className="mt-1 max-h-32 space-y-1 overflow-y-auto">
        {failures.map((failure) => <li key={failure.beatmapset_id}>{failure.title} · {failure.message}</li>)}
        {job.import_errors.map((message, index) => <li key={index}>{message}</li>)}
      </ul>
    </details>}
    <div className="flex flex-wrap gap-1">
      {!done && job.phase !== "writing" && <Button disabled={job.cancelling || action !== null} onClick={() => void run("cancel", () => desktopApi.cancelBeatmapDownloadJob(job.id))} size="sm" variant="ghost">取消任务</Button>}
      {canRetry && <Button disabled={action !== null} onClick={onRetry} size="sm" variant="secondary">重试未完成项</Button>}
      {done && result?.destination && <Button disabled={action !== null} onClick={() => void run("folder", () => desktopApi.openDownloadedPath(result.destination))} size="sm" variant="ghost"><FolderOpen size={15} />打开目录</Button>}
      {!job.collection && paths.length > 0 && <>
        <Button disabled={action !== null} onClick={() => void openWith("stable")} size="sm" variant="ghost">导入 Stable</Button>
        <Button disabled={action !== null} onClick={() => void openWith("lazer")} size="sm" variant="ghost">导入 lazer</Button>
      </>}
    </div>
    {feedback && <p className={`text-xs ${feedback.error ? "text-rose-300" : "text-[var(--text-muted)]"}`} role={feedback.error ? "alert" : "status"}>{feedback.message}</p>}
  </article>;
}
