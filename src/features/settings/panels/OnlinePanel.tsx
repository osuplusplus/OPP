import { FolderOpen, Volume2 } from "lucide-react";
import { Button, Card, SectionTitle } from "../../../shared/components/ui";
import { desktopApi } from "../../../shared/lib/tauri";
import type { AppSettings, BeatmapDownloadProvider } from "../../../shared/types/osu";
import { downloadProviders } from "../../beatmap-downloads/providers";
import { OnlineSourceCredit } from "./OnlineSourceCredit";
import { Toggle } from "./Toggle";

export function OnlinePanel({
  className,
  settings,
  save,
  busy,
}: {
  className?: string;
  settings: AppSettings;
  save: (next: AppSettings) => Promise<void>;
  busy: boolean;
}) {
  const chooseDownloadDirectory = async () => {
    const selected = await desktopApi.chooseBeatmapDownloadDirectory(
      settings.beatmap_download_directory,
    );
    if (selected) await save({ ...settings, beatmap_download_directory: selected });
  };

  return (
    <>
      <Card className={className}>
        <SectionTitle title="试听" description="适用于在线谱面和相似谱面结果的音频试听。" />
        <label className="mt-5 flex items-center gap-3 rounded-xl border border-white/[.1] bg-white/[.035] p-4">
          <Volume2 className="size-5 text-[var(--theme-primary)]" />
          <span className="flex-1 font-semibold text-slate-100">试听音量</span>
          <span className="w-10 text-right font-mono text-sm text-slate-300">{settings.preview_volume}%</span>
          <input
            aria-label="试听音量"
            className="w-36 accent-[var(--theme-primary)]"
            max="100"
            min="0"
            onChange={(event) => void save({ ...settings, preview_volume: Number(event.target.value) })}
            type="range"
            value={settings.preview_volume}
          />
        </label>
      </Card>

      <Card className={className}>
        <SectionTitle
          title="谱面下载"
          description="设置下载弹窗预填的镜像、保存位置和导入偏好。"
        />
        <label className="mt-5 block">
          <span className="mb-2 block text-sm font-medium text-slate-300">默认下载源</span>
          <select
            className="w-full rounded-xl border border-white/[.1] bg-[#0b101b] px-3 py-3 text-sm text-slate-200 outline-none focus:border-cyan-300/45"
            disabled={busy}
            onChange={(event) => void save({
              ...settings,
              default_beatmap_download_provider: event.target.value as BeatmapDownloadProvider,
            })}
            value={settings.default_beatmap_download_provider}
          >
            {downloadProviders.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
          </select>
          <span className="mt-2 block text-xs leading-5 text-slate-500">
            选中的镜像优先使用，失败时会自动回退。每次下载可在确认弹窗里调整。
          </span>
        </label>
        <OnlineSourceCredit />
        <div className="mt-4 rounded-xl border border-white/[.1] bg-white/[.035] p-4">
          <p className="text-xs text-slate-500">当前默认位置</p>
          <p className="mt-1 break-all text-sm text-slate-200">
            {settings.beatmap_download_directory ?? "系统下载目录"}
          </p>
          <div className="mt-3 flex flex-wrap gap-2">
            <Button onClick={() => void chooseDownloadDirectory()} size="sm" variant="secondary">
              <FolderOpen className="size-4" />
              {settings.beatmap_download_directory ? "修改位置" : "选择位置"}
            </Button>
            {settings.beatmap_download_directory ? (
              <Button onClick={() => void save({ ...settings, beatmap_download_directory: null })} size="sm" variant="ghost">
                清除默认位置
              </Button>
            ) : null}
          </div>
        </div>
        <div className="mt-3">
          <Toggle
            checked={settings.include_video_in_beatmap_downloads}
            description="预选下载含视频的曲包。可在每次确认时调整。"
            label="下载谱面时包含视频"
            onChange={(value) => void save({ ...settings, include_video_in_beatmap_downloads: value })}
          />
        </div>
        <div className="mt-3">
          <Toggle
            checked={settings.open_downloaded_beatmaps_after_download}
            description="普通下载默认选中当前客户端用于导入。关闭时默认仅保存曲包。"
            label="下载完成后自动打开谱面"
            onChange={(value) => void save({ ...settings, open_downloaded_beatmaps_after_download: value })}
          />
        </div>
      </Card>
    </>
  );
}
