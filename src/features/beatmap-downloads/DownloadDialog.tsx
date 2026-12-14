import { useEffect, useRef, useState } from "react";
import { Download, ExternalLink, FolderOpen, Gamepad2, Layers, Server } from "lucide-react";
import { AppDialog } from "../../shared/components/AppDialog";
import { Button } from "../../shared/components/ui";
import { desktopApi } from "../../shared/lib/tauri";
import { errorMessage } from "../../shared/lib/format";
import { osuBeatmapsetUrl } from "../../shared/lib/osuUrl";
import type { AppSettings, BeatmapDownloadItem, BeatmapDownloadProvider, OsuClient } from "../../shared/types/osu";
import { recordDownloadJob, settleConfirmation, useDownloadConfirmation } from "./api";
import { downloadProviders, resolveDefaultDownloadProvider } from "./providers";
import "./downloadUi.css";

export function DownloadDialogHost({ settings, defaultClient }: { settings?: AppSettings | null; defaultClient: OsuClient }) {
  const confirmation = useDownloadConfirmation();
  return confirmation ? <DownloadDialog key={confirmation.id} confirmation={confirmation} settings={settings} defaultClient={defaultClient} /> : null;
}

const inputClass = "rounded-md border border-[var(--line-strong)] bg-[var(--surface-panel)] px-3 py-2 text-sm text-[var(--text)]";
type DownloadSource = BeatmapDownloadProvider | "official";

function DownloadDialog({ confirmation, settings, defaultClient }: {
  confirmation: NonNullable<ReturnType<typeof useDownloadConfirmation>>;
  settings?: AppSettings | null;
  defaultClient: OsuClient;
}) {
  const { id, draft } = confirmation;
  const collection = "folderIds" in draft || ("retry" in draft && draft.retry.collection);
  const [destination, setDestination] = useState<string>();
  const [defaultDirectory, setDefaultDirectory] = useState<string | null>(null);
  const [provider, setProvider] = useState<DownloadSource>();
  const [client, setClient] = useState<OsuClient | null>();
  const [includeVideo, setIncludeVideo] = useState<boolean>();
  const [overwrite, setOverwrite] = useState(false);
  const [collectionLimit, setCollectionLimit] = useState<number>();
  const chooseCollectionLimit = "folderIds" in draft && draft.chooseCollectionLimit;
  const [prepared, setPrepared] = useState<Awaited<typeof confirmation.prepared>>();
  const [preparationError, setPreparationError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [choosing, setChoosing] = useState(false);
  const [busy, setBusy] = useState(false);
  const submitting = useRef(false);

  useEffect(() => {
    let live = true;
    void confirmation.prepared.then((value) => { if (live) setPrepared(value); }, (caught) => {
      if (live) setPreparationError(errorMessage(caught));
    });
    void desktopApi.getBeatmapDownloadDefaultDirectory().then((path) => {
      if (live) setDefaultDirectory(path);
    }).catch(() => undefined);
    return () => { live = false; };
  }, [confirmation]);

  const target = prepared?.target;
  const previous = prepared?.options;
  const path = destination ?? (previous?.destination || settings?.beatmap_download_directory || defaultDirectory || "");
  const selectedProvider = provider ?? previous?.provider ?? resolveDefaultDownloadProvider(settings);
  const official = selectedProvider === "official";
  const items = target?.kind === "beatmapsets" ? target.items : [];
  const singleOfficialItem = official && items.length === 1 ? items[0] : null;
  const autoClient = settings?.open_downloaded_beatmaps_after_download ? defaultClient : null;
  const draftClient = "items" in draft && draft.defaultClient !== undefined ? draft.defaultClient : autoClient;
  const initialClient = previous?.target.kind === "beatmapsets" ? previous.target.client : draftClient;
  const selectedClient = collection ? "stable" : client !== undefined ? client : initialClient;
  const withVideo = includeVideo ?? previous?.include_video ?? settings?.include_video_in_beatmap_downloads ?? true;
  const choose = async () => {
    setChoosing(true);
    setError(null);
    try {
      const selected = await desktopApi.chooseBeatmapDownloadDirectory(path || null);
      if (selected) setDestination(selected);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setChoosing(false);
    }
  };
  const submit = async () => {
    if (selectedProvider === "official" || submitting.current || !target || choosing || (!path && target.kind !== "collection")) return;
    submitting.current = true;
    setBusy(true);
    setError(null);
    try {
      const job = await desktopApi.submitBeatmapDownload({
        title: draft.title, provider: selectedProvider, destination: path, include_video: withVideo, overwrite,
        target: target.kind === "beatmapsets" ? { ...target, client: selectedClient }
          : chooseCollectionLimit && collectionLimit ? { ...target, limit: collectionLimit } : target,
      });
      recordDownloadJob(job);
      settleConfirmation(id, job);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  };
  const openOfficial = async (item: BeatmapDownloadItem) => {
    setError(null);
    try {
      await desktopApi.openExternal(osuBeatmapsetUrl(item.beatmapset_id));
    } catch (caught) {
      setError(errorMessage(caught));
    }
  };
  const empty = target?.kind === "beatmapsets" && !target.items.length;
  const count = target?.kind === "beatmapsets" ? target.items.length : null;
  return <AppDialog open title="下载谱面" description={count === null ? draft.title : `${draft.title} · ${count} 个谱面集`} icon={<Download size={20} />}
    size="md" overlayProps={{ className: "z-[290]" }} contentClassName="download-confirmation z-[295] w-[min(500px,calc(100vw-2rem))]" closeDisabled={busy}
    onOpenChange={(open) => { if (!open && !submitting.current) settleConfirmation(id, null); }}
    onCloseAutoFocus={(event) => {
      event.preventDefault();
      if (confirmation.opener?.isConnected) confirmation.opener.focus();
      else document.querySelector<HTMLElement>('[aria-label="下载中心"]')?.focus();
    }}
    footer={<>
      <Button disabled={busy} variant="ghost" onClick={() => settleConfirmation(id, null)}>{official ? "完成" : "取消"}</Button>
      {singleOfficialItem && <Button variant="primary" onClick={() => void openOfficial(singleOfficialItem)}><ExternalLink size={16} />前往官网下载</Button>}
      {!official && <Button loading={busy} disabled={!target || empty || choosing || (!path && !collection)} variant="primary" onClick={() => void submit()}><Download size={16} />确认下载</Button>}
    </>}>
    <div className="grid gap-3 text-sm">
      <div className="grid gap-2 min-[420px]:grid-cols-2">
        <label className="download-option">
          <span className="download-field-label"><Server size={15} />首选下载源</span>
          <select className={inputClass} disabled={busy} value={selectedProvider} onChange={(event) => { setProvider(event.target.value as DownloadSource); setError(null); }}>
            {downloadProviders.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
            {items.length > 0 && <option value="official">osu! 官网（浏览器）</option>}
          </select>
        </label>
        {!official && <label className="download-option">
          <span className="download-field-label"><Gamepad2 size={15} />下载后</span>
          <select className={inputClass} disabled={busy || collection} value={selectedClient ?? ""} onChange={(event) => setClient(event.target.value as OsuClient || null)}>
            {!collection && <option value="">仅保存曲包</option>}
            <option value="stable">导入 osu!stable</option>
            {!collection && <option value="lazer">导入 osu!lazer</option>}
          </select>
        </label>}
      </div>
      {official ? <>
        <p className="download-notice text-xs">在浏览器登录 osu! 官网后下载曲包。保存位置由浏览器决定，下载后可打开 .osz 文件导入游戏。</p>
        {items.length > 1 && <ul className="grid gap-2">
          {items.map((item) => <li key={item.beatmapset_id}>
            <Button className="h-auto w-full justify-between text-left whitespace-normal" size="sm" variant="secondary" onClick={() => void openOfficial(item)}>
              <span>{item.artist} – {item.title}</span><ExternalLink size={15} />
            </Button>
          </li>)}
        </ul>}
      </> : <>
        <div className="download-path">
          <span className="download-path-icon" aria-hidden="true"><FolderOpen size={19} /></span>
          <div className="min-w-0 flex-1">
            <span className="font-medium">保存位置</span>
            <p className="mt-1 truncate text-xs text-[var(--text-muted)]" title={path}>{path || "请选择保存目录"}</p>
          </div>
          <Button disabled={busy} loading={choosing} size="sm" variant="secondary" onClick={() => void choose()}>选择目录</Button>
        </div>
        {chooseCollectionLimit && <label className="download-option">
          <span className="download-field-label"><Layers size={15} />本次补齐数量</span>
          <select className={inputClass} disabled={busy} value={collectionLimit ?? ""} onChange={(event) => setCollectionLimit(Number(event.target.value) || undefined)}>
            <option value="">全部缺失谱面</option>
            {[500, 1_000, 2_000].map((limit) => <option value={limit} key={limit}>最多 {limit.toLocaleString()} 个谱面集</option>)}
          </select>
        </label>}
        {collection && <p className="download-notice text-xs">任务会检查缺失谱面并导入 Stable{(target?.kind === "collection" && target.write_back) ? "，随后写回游戏收藏夹。" : "。"}</p>}
        <div className="download-file-options flex flex-wrap gap-2 text-xs">
          <label><input type="checkbox" disabled={busy} checked={withVideo} onChange={(event) => setIncludeVideo(event.target.checked)} />包含视频</label>
          <label><input type="checkbox" disabled={busy} checked={overwrite} onChange={(event) => setOverwrite(event.target.checked)} />覆盖已有曲包</label>
        </div>
      </>}
      {!target && !preparationError && <p className="download-notice text-xs" role="status">正在准备下载清单…</p>}
      {prepared?.warning && <p className="download-notice text-xs" data-tone="warning">{prepared.warning}</p>}
      {empty && <p className="download-notice text-xs" role="status">没有可下载的谱面。</p>}
      {(preparationError || error) && <p className="download-notice text-xs" data-tone="error" role="alert">{preparationError || error}</p>}
    </div>
  </AppDialog>;
}
