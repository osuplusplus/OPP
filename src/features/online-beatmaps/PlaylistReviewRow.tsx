import { ExternalLink, Headphones, ListMusic, LoaderCircle, Pause, RotateCcw } from "lucide-react";
import { useState } from "react";
import { AppDialog } from "../../shared/components/AppDialog";
import { Button } from "../../shared/components/ui";
import type { OnlineBeatmapset } from "../../shared/types/osu";
import { normalizePreviewUrl } from "./filters";
import type { PlaylistRow } from "./playlistImportModel";
import type { useAudioPreview } from "./useAudioPreview";

type Preview = ReturnType<typeof useAudioPreview>;

const STATUS_LABEL: Record<PlaylistRow["status"], string> = {
  pending: "待搜索",
  searching: "搜索中",
  matched: "已匹配",
  uncertain: "待确认",
  unmatched: "未找到",
  failed: "搜索失败",
};

const MODE_NAMES = { osu: "osu!", taiko: "taiko", fruits: "catch", mania: "mania" };

function setTitle(set: OnlineBeatmapset) {
  return set.title_unicode || set.title;
}

function scorePercent(score: number) {
  return `${Math.round(score * 100)}%`;
}

function resolveBeatmapCover(set?: OnlineBeatmapset | null): string | null {
  if (!set) return null;
  return (
    set.covers?.card ??
    set.covers?.cover ??
    set.covers?.list ??
    set.covers?.slimcover ??
    (set.id > 0 ? `https://assets.ppy.sh/beatmaps/${set.id}/covers/card.jpg` : null)
  );
}

function BeatmapCover({
  set,
  status,
  compact = false,
}: {
  set?: OnlineBeatmapset | null;
  status?: PlaylistRow["status"];
  compact?: boolean;
}) {
  const cover = resolveBeatmapCover(set);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const showImage = Boolean(cover && failedSrc !== cover);

  return (
    <span className={compact ? "pl-cover pl-cover--compact" : "pl-cover"} aria-hidden="true">
      {showImage ? (
        <img
          src={cover!}
          alt=""
          loading="lazy"
          decoding="async"
          onError={() => setFailedSrc(cover)}
        />
      ) : status === "searching" ? (
        <LoaderCircle className="size-4 animate-spin" />
      ) : (
        <ListMusic className="size-4" />
      )}
    </span>
  );
}

function difficultySummary(set: OnlineBeatmapset) {
  const modes = [...new Set(set.beatmaps?.map((beatmap) => MODE_NAMES[beatmap.mode]))].join(" / ");
  const stars = set.beatmaps?.map((beatmap) => beatmap.difficulty_rating).filter(Number.isFinite) ?? [];
  if (!stars.length) return modes;
  const min = Math.min(...stars).toFixed(2);
  const max = Math.max(...stars).toFixed(2);
  return [modes, min === max ? `${min}★` : `${min}–${max}★`].filter(Boolean).join(" · ");
}

function PreviewButton({ set, preview }: { set: OnlineBeatmapset; preview: Preview }) {
  const playing = preview.playingId === set.id;
  const previewable = Boolean(normalizePreviewUrl(set.preview_url));
  const label = `${playing ? "暂停试听" : "试听"} ${setTitle(set)}`;
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon"
      aria-label={label}
      aria-pressed={playing}
      title={previewable ? label : "该谱面没有可用试听音频"}
      disabled={!previewable}
      onClick={() => preview.toggle(set.id, set.preview_url)}
    >
      {playing ? <Pause className="size-4" /> : <Headphones className="size-4" />}
    </Button>
  );
}

export function PlaylistReviewRow({ row, preview, editingDisabled, retryDisabled, onChoose, onSkip, onRetry, onOpenSite }: {
  row: PlaylistRow;
  preview: Preview;
  editingDisabled: boolean;
  retryDisabled: boolean;
  onChoose: (trigger: HTMLButtonElement) => void;
  onSkip: () => void;
  onRetry: () => void;
  onOpenSite: (beatmapsetId: number) => void;
}) {
  const selected = row.selected?.beatmapset;
  const visualStatus = row.skipped ? "skipped" : row.status;
  const statusText = row.skipped ? "已排除" : STATUS_LABEL[row.status];
  const diffMeta = selected ? difficultySummary(selected) : "";
  const detailText = row.status === "failed" && row.error
    ? row.error
    : row.status === "uncertain"
      ? "有候选但分数不足，请确认。"
      : row.status === "unmatched"
        ? "当前搜索范围内没有匹配谱面。"
        : null;

  return (
    <li className="pl-row" data-skipped={row.skipped || undefined} data-status={visualStatus}>
      <BeatmapCover set={selected} status={row.status} />

      <div className="pl-row-content">
        <div className="pl-row-headline">
          <strong className="pl-row-title">{selected ? setTitle(selected) : row.entry.title}</strong>
          <span className="pl-row-status" data-status={visualStatus}>{statusText}</span>
          {row.selected ? (
            <span className="pl-row-score">
              {row.manual ? "手动选择" : `相似度 ${scorePercent(row.selected.score)}`}
            </span>
          ) : null}
        </div>

        {selected ? (
          <>
            <div className="pl-row-sub">
              <span>{selected.artist_unicode || selected.artist}</span>
              <span> · 谱师 {selected.creator}</span>
              {diffMeta ? <span> · {diffMeta}</span> : null}
            </div>
            <div className="pl-row-origin">
              <span className="pl-index">#{row.entry.line}</span>
              <span>原曲：{row.entry.title}{row.entry.artist ? ` - ${row.entry.artist}` : ""}</span>
            </div>
          </>
        ) : (
          <div className="pl-row-sub">
            <span className="pl-index">#{row.entry.line}</span>
            <span> · {row.entry.artist || "歌单未写歌手"}</span>
            {detailText ? <span className="pl-row-detail"> · {detailText}</span> : null}
          </div>
        )}
      </div>

      <div className="pl-row-actions">
        {row.status === "failed" ? (
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={retryDisabled}
            onClick={onRetry}
            aria-label={`重试 ${row.entry.title}`}
          >
            <RotateCcw className="size-3.5" />重试
          </Button>
        ) : null}
        {row.candidates.length ? (
          <Button
            type="button"
            variant={selected ? "ghost" : "secondary"}
            size="sm"
            disabled={editingDisabled}
            onClick={(event) => onChoose(event.currentTarget)}
            aria-label={`${selected ? "更换" : "选择"}谱面 · ${row.entry.title}`}
          >
            {selected ? "更换谱面" : "选择谱面"}
          </Button>
        ) : null}
        {selected ? <PreviewButton set={selected} preview={preview} /> : null}
        {selected ? (
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={`在浏览器中打开 ${setTitle(selected)}`}
            title="在浏览器中打开该谱面"
            onClick={() => onOpenSite(selected.id)}
          >
            <ExternalLink className="size-4" />
          </Button>
        ) : null}
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={editingDisabled}
          onClick={onSkip}
          aria-label={`${row.skipped ? "恢复收录" : "跳过"} · ${row.entry.title}`}
        >
          {row.skipped ? "恢复" : "跳过"}
        </Button>
      </div>
    </li>
  );
}

export function PlaylistCandidateDialog({ row, preview, onChange, onClose, onRestoreFocus }: {
  row: PlaylistRow;
  preview: Preview;
  onChange: (beatmapsetId: number | null) => void;
  onClose: () => void;
  onRestoreFocus: () => void;
}) {
  const [choice, setChoice] = useState(row.selected?.beatmapset.id ?? null);
  return (
    <AppDialog
      open
      onOpenChange={(open) => { if (!open) onClose(); }}
      title="选择谱面"
      description={`${row.entry.title}${row.entry.artist ? ` · ${row.entry.artist}` : ""}`}
      onCloseAutoFocus={(event) => { event.preventDefault(); onRestoreFocus(); }}
      footer={
        <>
          {row.selected ? <Button type="button" variant="ghost" onClick={() => onChange(null)}>清除匹配</Button> : null}
          <Button type="button" variant="primary" disabled={choice === null} onClick={() => onChange(choice)}>应用选择</Button>
        </>
      }
    >
      <fieldset className="pl-candidates">
        <legend className="sr-only">候选谱面</legend>
        {row.candidates.map(({ beatmapset, score }) => {
          const meta = difficultySummary(beatmapset);
          return (
            <div className="pl-candidate" key={beatmapset.id} data-selected={choice === beatmapset.id || undefined}>
              <label className="pl-candidate-choice">
                <input
                  type="radio"
                  name="playlist-candidate"
                  checked={choice === beatmapset.id}
                  onChange={() => setChoice(beatmapset.id)}
                />
                <BeatmapCover set={beatmapset} compact />
                <span className="pl-candidate-copy">
                  <strong>{setTitle(beatmapset)}</strong>
                  <small>{beatmapset.artist_unicode || beatmapset.artist} · 谱师 {beatmapset.creator}</small>
                  <small className="pl-candidate-meta">相似度 {scorePercent(score)}{meta ? ` · ${meta}` : ""}</small>
                </span>
              </label>
              <PreviewButton set={beatmapset} preview={preview} />
            </div>
          );
        })}
      </fieldset>
      {preview.error ? <p className="pl-inline-error" role="status">{preview.error}</p> : null}
    </AppDialog>
  );
}
