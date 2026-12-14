import { invalidateLocalClient } from "./indexCache";
import { useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { explicitLocalTarget } from "./navigation";
import * as Dialog from "@radix-ui/react-dialog";
import { useQueryClient } from "@tanstack/react-query";
import { formatBytes } from "../../shared/lib/format";
import {
  ArrowLeft,
  Ban,
  X,
  ChevronDown,
  ChevronUp,
  Database,
  FileMusic,
  FolderOpen,
  HardDrive,
  Palette,
  RefreshCw,
  RotateCcw,
} from "lucide-react";
import { useMode } from "../../app/ModeContext";
import { musicApi, useMusicResourceId } from "../music-player/api";
import type { MusicLocation } from "../../shared/types/music";
import { ErrorPanel } from "../../shared/components/ErrorPanel";
import { ClientSwitch } from "../../shared/components/ClientSwitch";
import { PageHeader } from "../../shared/components/PageHeader";
import {
  Badge,
  Button,
  Card,
  EmptyState,
  Skeleton,
} from "../../shared/components/ui";
import { dateTime, errorMessage, fixedNumber, fullNumber } from "../../shared/lib/format";
import { desktopApi } from "../../shared/lib/tauri";
import type {
  CommandError,
  LocalLibrarySummary,
  LocalIndexClientStatus,
  LocalScanProgress,
  LocalSourceStatus,
} from "../../shared/types/osu";
import {
  useLocalSources,
  useLocalLibrarySummary,
} from "./api";
import { BeatmapSetPanel } from "./BeatmapSetPanel";
import { BeatmapDetailDrawer } from "./LocalDetailDrawers";
import { SkinPanel } from "./SkinPanel";

export type LocalSection = "maps" | "skins";

const phaseLabels: Record<LocalScanProgress["phase"], string> = {
  discovery: "发现文件",
  indexing: "比对索引",
  beatmaps: "解析谱面",
  difficulty: "计算难度",
  skins: "分析 Skin",
  finalizing: "保存索引",
};

function SourceBar({
  action,
  onCancel,
  onChoose,
  onReset,
  onScan,
  progress,
  scanning,
  section,
  source,
  summary,
  indexStatus,
}: {
  action: string | null;
  onCancel: () => void;
  onChoose: () => void;
  onReset: () => void;
  onScan: (force: boolean) => void;
  progress: LocalScanProgress | null;
  scanning: boolean;
  section: LocalSection;
  source: LocalSourceStatus | undefined;
  summary: LocalLibrarySummary | null | undefined;
  indexStatus: LocalIndexClientStatus | undefined;
}) {
  const [expanded, setExpanded] = useState(false);
  if (!source) return <Skeleton className="mb-4 h-20" />;

  const clientLabel = source.client === "stable" ? "Stable" : "Lazer";
  const Icon = section === "maps" ? FileMusic : Palette;
  const primaryCount =
    section === "maps" ? summary?.beatmap_set_count : summary?.skin_count;
  const secondaryCount =
    section === "maps" ? summary?.beatmap_count : summary?.source_file_count;
  const progressPercent = fixedNumber(progress?.percent, 1);
  const indexLabel = indexStatus?.phase === "scanning"
    ? "后台更新中"
    : indexStatus?.phase === "pending"
      ? "检测到变更"
      : indexStatus?.phase === "error"
        ? "监听异常"
        : indexStatus?.phase === "watching"
          ? "自动监听"
          : null;

  return (
    <Card className="mb-4 overflow-hidden">
      <div className="flex min-h-16 items-center gap-4 px-4 py-3">
        <div
          className={`grid size-9 shrink-0 place-items-center rounded-xl border ${
            source.valid
              ? "border-cyan-300/15 bg-cyan-300/10 text-cyan-100"
              : "border-amber-300/15 bg-amber-300/10 text-amber-100"
          }`}
        >
          <Icon className="size-4" />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <p className="text-sm font-semibold text-white">{clientLabel}</p>
            <Badge tone={source.valid ? "success" : "warning"}>
              {source.valid ? "已连接" : "需配置"}
            </Badge>
            {source.client === "lazer" ? <Badge tone="success">Realm 索引</Badge> : null}
            {section === "maps" && summary ? (
              <Badge>
                {summary.calculation.engine} {summary.calculation.engine_version}
              </Badge>
            ) : null}
            {indexLabel ? <Badge tone={indexStatus?.phase === "error" ? "warning" : indexStatus?.phase === "pending" ? "cyan" : "success"}>{indexLabel}{indexStatus?.phase === "pending" && indexStatus.pending_changes > 1 ? ` · ${indexStatus.pending_changes}` : ""}</Badge> : null}
          </div>
          <p className="mt-1 truncate font-mono text-[10px] text-slate-600">
            {source.data_root ?? "尚未解析数据目录"}
          </p>
        </div>

        {summary ? (
          <div className="flex shrink-0 items-center gap-6 border-l border-white/[0.06] pl-5">
            <div>
              <p className="font-mono text-base font-semibold text-white">
                {fullNumber(primaryCount ?? 0)}
              </p>
              <p className="text-[9px] uppercase tracking-wider text-slate-600">
                {section === "maps" ? "Sets" : "Skins"}
              </p>
            </div>
            <div>
              <p className="font-mono text-base font-semibold text-slate-300">
                {fullNumber(secondaryCount ?? 0)}
              </p>
              <p className="text-[9px] uppercase tracking-wider text-slate-600">
                {section === "maps" ? "Maps" : "Files"}
              </p>
            </div>
          </div>
        ) : null}

        {scanning || indexStatus?.phase === "scanning" ? (
          <Button onClick={onCancel} size="sm" variant="danger">
            <Ban className="size-3.5" />
            取消
          </Button>
        ) : (
          <Button
            disabled={!source.valid}
            onClick={() => onScan(false)}
            size="sm"
            variant="primary"
          >
            <RefreshCw className="size-3.5" />
            {summary ? "增量刷新" : "扫描"}
          </Button>
        )}
        <Button
          aria-expanded={expanded}
          aria-label="数据源设置"
          onClick={() => setExpanded((value) => !value)}
          size="icon"
          variant="ghost"
        >
          {expanded ? <ChevronUp className="size-4" /> : <ChevronDown className="size-4" />}
        </Button>
      </div>

      {(scanning || indexStatus?.phase === "scanning") && progress ? (
        <div className="border-t border-white/[0.055] bg-black/10 px-4 py-3">
          <div className="mb-2 flex items-center justify-between text-[10px]">
            <span className="text-slate-400">
              {phaseLabels[progress.phase]}
              {progress.total
                ? ` · ${fullNumber(progress.processed)} / ${fullNumber(progress.total)}`
                : ""}
            </span>
            <span className="font-mono text-cyan-200">
              {progressPercent === "—" ? progressPercent : `${progressPercent}%`}
            </span>
          </div>
          <div className="h-1 overflow-hidden rounded-full bg-white/[0.06]">
            <div
                className="h-full rounded-full bg-[var(--theme-primary)] transition-[width] duration-150"
              style={{ width: `${Number.isFinite(progress.percent) ? progress.percent : 0}%` }}
            />
          </div>
        </div>
      ) : null}

      {expanded ? (
        <div className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-5 border-t border-white/[0.055] bg-black/10 px-4 py-3">
          <div className="grid min-w-0 grid-cols-4 gap-5 text-[10px]">
            <div className="min-w-0">
              <p className="uppercase tracking-wider text-slate-700">数据目录</p>
              <p className="mt-1 truncate font-mono text-slate-400">
                {source.data_root ?? "—"}
              </p>
            </div>
            <div className="min-w-0">
              <p className="uppercase tracking-wider text-slate-700">安装与检测</p>
              <p className="mt-1 truncate text-slate-400">
                {source.mode === "auto" ? "自动检测" : "手动目录"}
                {source.version ? ` · ${source.version}` : ""}
              </p>
            </div>
            <div className="min-w-0">
              <p className="uppercase tracking-wider text-slate-700">最近索引</p>
              <p className="mt-1 truncate text-slate-400">
                {summary ? `${dateTime(summary.scanned_at)} · ${formatBytes(summary.source_bytes)}` : summary === null ? "尚未扫描" : "—"}
              </p>
            </div>
            <div className="min-w-0">
              <p className="uppercase tracking-wider text-slate-700">难度与 PP 算法</p>
              <p
                className="mt-1 truncate text-slate-400"
                title={
                  summary
                    ? `${summary.calculation.upstream_repository}@${summary.calculation.upstream_revision}`
                    : undefined
                }
              >
                {summary
                  ? `${summary.calculation.engine} ${summary.calculation.engine_version} · ${summary.calculation.upstream_date}`
                  : "随首次扫描记录"}
              </p>
            </div>
          </div>
          <div className="flex gap-2">
            <Button onClick={onChoose} size="sm">
              <FolderOpen className="size-3.5" />
              选择目录
            </Button>
            {source.mode === "override" ? (
              <Button onClick={onReset} size="sm">
                <RotateCcw className="size-3.5" />
                自动检测
              </Button>
            ) : null}
            {summary ? (
              <Button disabled={scanning || !source.valid} onClick={() => onScan(true)} size="sm">
                强制重建
              </Button>
            ) : null}
          </div>
        </div>
      ) : null}

      {source.validation_errors.length || action ? (
        <div className="border-t border-rose-300/10 bg-rose-300/[0.05] px-4 py-2 text-xs text-rose-200">
          {action ?? source.validation_errors[0]}
        </div>
      ) : null}
      {indexStatus && (indexStatus.added || indexStatus.modified || indexStatus.removed) ? (
        <p className="border-t border-white/[0.055] px-4 py-2 text-[10px] text-slate-500">
          上次增量更新：新增 {indexStatus.added} · 修改 {indexStatus.modified} · 删除 {indexStatus.removed} · 复用 {indexStatus.reused}
        </p>
      ) : null}
    </Card>
  );
}

function LocalAnalysisClientPage({ section, followTarget, libraryOpen, setLibraryOpen, returnControl }: { section: LocalSection; followTarget: MusicLocation | null; libraryOpen: boolean; setLibraryOpen: (open: boolean) => void; returnControl?: React.ReactNode }) {
  const { client, ruleset, setClient } = useMode();
  const queryClient = useQueryClient();
  const sourcesQuery = useLocalSources();
  const index = useLocalLibrarySummary(client);
  const { statusQuery: indexStatusQuery, summaryQuery, clientStatus: clientIndexStatus } = index;
  const source = sourcesQuery.data?.find((item) => item.client === client);
  const summary = index.canRead ? summaryQuery.data : undefined;
  const [scanning, setScanning] = useState(false);
  const [progress, setProgress] = useState<LocalScanProgress | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [selectedBeatmap, setSelectedBeatmap] = useState<string | null>(null);



  useEffect(() => {
    let unlisten: () => void = () => undefined;
    let active = true;
    desktopApi
      .onLocalScanProgress((event) => {
        if (event.client === client) setProgress(event);
      })
      .then((dispose) => {
        if (active) unlisten = dispose;
        else dispose();
      }).catch((error) => { if (active) setActionError(errorMessage(error)); });
    return () => { active = false; unlisten(); };
  }, [client]);

  const invalidateLocal = () => invalidateLocalClient(queryClient, client);

  const chooseDirectory = async () => {
    setActionError(null);
    try {
      const selected = await desktopApi.chooseLocalDirectory(
        source?.data_root ?? source?.install_root,
      );
      if (!selected) return;
      await desktopApi.setLocalSource(client, selected);
      await invalidateLocal();
    } catch (error) {
      setActionError((error as CommandError).message ?? String(error));
    }
  };

  const resetDirectory = async () => {
    setActionError(null);
    try {
      await desktopApi.resetLocalSource(client);
      await invalidateLocal();
    } catch (error) {
      setActionError((error as CommandError).message ?? String(error));
    }
  };

  const scan = async (force: boolean) => {
    setScanning(true);
    setProgress({
      client,
      phase: "discovery",
      processed: 0,
      total: 0,
      percent: 0,
    });
    setActionError(null);
    try {
      await desktopApi.scanLocalSource(client, force);
      await Promise.all([invalidateLocal(), queryClient.invalidateQueries({ queryKey: ["local-index-status"] })]);
    } catch (error) {
      const commandError = error as CommandError;
      if (commandError.code !== "SCAN_CANCELLED") {
        setActionError(commandError.message ?? String(error));
      }
    } finally {
      setScanning(false);
    }
  };

  const cancel = async () => {
    try {
      await desktopApi.cancelLocalScan(client);
    } catch (error) {
      setActionError((error as CommandError).message ?? String(error));
    }
  };

  const sourceControl = (sourcesQuery.error ? (
        <ErrorPanel error={sourcesQuery.error} onRetry={() => sourcesQuery.refetch()} />
      ) : (
        <SourceBar
          action={actionError}
          onCancel={cancel}
          onChoose={chooseDirectory}
          onReset={resetDirectory}
          onScan={(force) => scan(force || Boolean(index.restoreError || index.taskError))}
          progress={progress}
          scanning={scanning}
          section={section}
          source={source}
          summary={summary}
          indexStatus={clientIndexStatus}
        />
      ));
  const libraryMessage = actionError
    ?? (sourcesQuery.error ? errorMessage(sourcesQuery.error) : null)
    ?? (index.loading ? "正在后台加载本地索引…" : null)
    ?? (clientIndexStatus?.phase === "error" ? "索引监听异常，请打开谱库管理检查" : null)
    ?? (scanning || clientIndexStatus?.phase === "scanning" ? progress ? `${phaseLabels[progress.phase]} · ${fixedNumber(progress.percent, 1)}%` : "正在更新谱库…" : null);
  const libraryControl = <><ClientSwitch value={client} onChange={setClient} />
    <Dialog.Trigger asChild><button type="button" className="local-stage-button local-library-trigger"><Database className="size-4" /><span>谱库管理<small>{client === "stable" ? "Stable" : "Lazer"}{summary ? ` · ${fullNumber(summary.beatmap_set_count)} sets` : ""}</small></span></button></Dialog.Trigger>
  </>;

  return (
    <Dialog.Root open={libraryOpen} onOpenChange={setLibraryOpen}>
      {section !== "maps" || !summary ? <div className="mb-4 flex items-center gap-3">{returnControl}{libraryControl}</div> : null}
      {section !== "maps" ? <PageHeader
        description="浏览 Skin 配置、图像与音效资源"
        eyebrow="Local library"
        title="本地皮肤"
      /> : null}

      {index.loading ? (
        <div role="status" className="mb-4 flex items-center gap-2 rounded-xl border border-cyan-300/10 bg-cyan-300/[0.05] px-4 py-3 text-sm text-cyan-100">
          <RefreshCw className="size-4 animate-spin" />正在后台加载本地索引，窗口可继续使用…
        </div>
      ) : null}
      {index.taskError || index.restoreError ? (
        <div role="alert" className="mb-4 rounded-xl border border-amber-300/10 bg-amber-300/[0.05] px-4 py-3 text-sm text-amber-100">
          <p>{index.restoreError ? `${client === "stable" ? "Stable" : "lazer"} 索引恢复失败` : "本地索引恢复任务失败"}：{index.restoreError ?? index.taskError}</p>
          <p>{source?.valid ? "可重新扫描当前客户端以重建索引。" : "配置数据源后可重新扫描以重建索引。"}</p>
          {source?.valid ? <Button disabled={scanning || clientIndexStatus?.phase === "scanning"} onClick={() => void scan(true)}>重新扫描当前客户端</Button> : null}
        </div>
      ) : null}
      {indexStatusQuery.error && !index.canRead ? <ErrorPanel error={indexStatusQuery.error} onRetry={() => indexStatusQuery.refetch()} /> : null}

      {section !== "maps" || !summary ? <div className={section === "maps" ? "local-library-empty" : undefined}>{sourceControl}</div> : null}

      {!index.canRead ? null : summaryQuery.isPending ? (
        <Skeleton className="h-96" />
      ) : summaryQuery.error ? (
        <ErrorPanel error={summaryQuery.error} onRetry={() => summaryQuery.refetch()} />
      ) : !summary && (index.taskError || index.restoreError) ? null : !summary ? (
        <EmptyState
          action={
            <Button disabled={!source?.valid} onClick={() => scan(false)} variant="primary">
              <RefreshCw className="size-4" />
              开始扫描
            </Button>
          }
          icon={
            section === "maps" ? (
              <HardDrive className="size-5" />
            ) : (
              <Database className="size-5" />
            )
          }
          title={source?.valid ? "还没有本地索引" : "请先配置数据源"}
          description="完成首次扫描后即可浏览本地资源。"
        />
      ) : section === "maps" ? (
        <BeatmapSetPanel
          client={client}
          followTarget={followTarget?.client === client && followTarget.ruleset === ruleset ? followTarget : null}
          returnControl={returnControl}
          libraryControl={libraryControl}
          libraryRevision={summary.scanned_at}
          onOpen={setSelectedBeatmap}
          ruleset={ruleset}
        />
      ) : (
        <SkinPanel client={client} />
      )}

      {section === "maps" && summary && libraryMessage ? <div className="local-library-progress" role="status">
        <span>{libraryMessage}</span>
        {scanning || clientIndexStatus?.phase === "scanning" ? <button type="button" onClick={() => void cancel()}>取消扫描</button> : null}
      </div> : null}

      {section === "maps" ? (
        <BeatmapDetailDrawer
          client={client}
          onClose={() => setSelectedBeatmap(null)}
          resourceId={selectedBeatmap}
        />
      ) : null}
      <Dialog.Portal><Dialog.Overlay className="local-library-overlay" /><Dialog.Content className="local-library-dialog">
        <Dialog.Title>谱库管理</Dialog.Title><Dialog.Description>管理本地目录、扫描进度与索引状态。</Dialog.Description>
        <Dialog.Close aria-label="关闭谱库管理" className="local-library-dialog-close"><X className="size-4" /></Dialog.Close>
        <div className="mb-4"><ClientSwitch value={client} onChange={setClient} /></div>
        {sourceControl}
      </Dialog.Content></Dialog.Portal>
    </Dialog.Root>
  );
}

export function LocalAnalysisPage({
  section = "maps",
}: {
  section?: LocalSection;
}) {
  const { client, ruleset, setClient, setRuleset } = useMode();
  const musicResourceId = useMusicResourceId();
  const [params] = useSearchParams();
  const explicitTarget = useMemo(() => section === "maps" ? explicitLocalTarget(params) : null, [params, section]);
  const location = useLocation();
  const navigate = useNavigate();
  const collectionReturn = (location.state as { collectionReturn?: string } | null)?.collectionReturn;
  const [followTarget, setFollowTarget] = useState<MusicLocation | null>(null);
  const [libraryOpen, setLibraryOpen] = useState(false);
  const mode = useRef({ client, ruleset });
  useEffect(() => { mode.current = { client, ruleset }; }, [client, ruleset]);
  useEffect(() => {
    if (!explicitTarget) return;
    if (client !== explicitTarget.client) setClient(explicitTarget.client);
    if (ruleset !== explicitTarget.ruleset) setRuleset(explicitTarget.ruleset);
  }, [explicitTarget, client, ruleset, setClient, setRuleset]);
  useEffect(() => {
    const resourceId = musicResourceId;
    if (explicitTarget || section !== "maps" || !resourceId || !musicApi.available()) return;
    let active = true;
    let retry: number | undefined;
    let attempts = 0;
    const initialMode = mode.current;
    const locate = () => {
      void musicApi.location(resourceId).then((location) => {
        if (!active || mode.current.client !== initialMode.client || mode.current.ruleset !== initialMode.ruleset) return;
        if (!location) {
          if (++attempts < 5) retry = window.setTimeout(locate, 600);
          return;
        }
        setFollowTarget(location);
        if (mode.current.client !== location.client) setClient(location.client);
        if (mode.current.ruleset !== location.ruleset) setRuleset(location.ruleset);
      }).catch(() => { if (active && ++attempts < 5) retry = window.setTimeout(locate, 600); });
    };
    locate();
    return () => { active = false; window.clearTimeout(retry); };
  }, [musicResourceId, section, setClient, setRuleset, explicitTarget]);
  return (
    <LocalAnalysisClientPage
      key={`${client}:${ruleset}:${section}`}
      followTarget={explicitTarget ?? (followTarget?.resource_id === musicResourceId ? followTarget : null)}
      section={section}
      libraryOpen={libraryOpen}
      setLibraryOpen={setLibraryOpen}
      returnControl={collectionReturn?.startsWith("/collections") ? <button className="local-stage-button local-stage-back" onClick={() => navigate(collectionReturn)} type="button"><ArrowLeft />返回收藏夹</button> : undefined}
    />
  );
}
