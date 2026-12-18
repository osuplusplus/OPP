import { ChevronDown } from "lucide-react";
import { useState } from "react";
import { Button, Input } from "../../shared/components/ui";
import type { PlaylistImportSession } from "./PlaylistImportContext";
import { playlistSourceLabel, resolvePlaylistInput } from "./playlistImportModel";
import type { PlaylistStatusScope } from "./playlistModel";

const STATUS_SCOPE_OPTIONS: Array<{ value: PlaylistStatusScope; label: string; title: string }> = [
  { value: "ranked", label: "仅 Ranked", title: "Ranked / Approved" },
  { value: "leaderboard", label: "Ranked + Loved", title: "Ranked / Approved / Loved / Qualified" },
  { value: "any", label: "全部状态", title: "包含 Pending、WIP、Graveyard" },
];

export function PlaylistSourceForm({ session, collapsed, busy, onEdit, onStart }: {
  session: PlaylistImportSession;
  collapsed: boolean;
  busy: boolean;
  onEdit: () => void;
  onStart: () => void;
}) {
  const { inputMode, setInputMode, inputs, setInputs, importer, writeDraft } = session;
  const { rows, playlistName, sourceLabel, declaredTotal, unavailableCount, statusScope, setStatusScope,
    allowFreeTextFallback, setAllowFreeTextFallback, error, setError, phase } = importer;
  const input = inputs[inputMode];
  const [validationError, setValidationError] = useState<string | null>(null);
  const recognized = resolvePlaylistInput(input, inputMode);
  const hint = inputMode === "link" ? playlistSourceLabel(recognized) : null;
  const loadError = rows.length === 0 && phase === "idle" ? error : null;
  const sourceError = validationError ?? loadError;
  const locked = busy || writeDraft.submitting;

  function editInput(value: string) {
    setInputs((current) => ({ ...current, [inputMode]: value }));
    setValidationError(null);
    if (loadError) setError(null);
  }

  if (collapsed) {
    const countText = unavailableCount > 0
      ? `读到 ${rows.length} / ${declaredTotal ?? rows.length + unavailableCount} 首 · ${unavailableCount} 首无法读取`
      : `${declaredTotal ?? rows.length} 首`;
    return (
      <section className="pl-source pl-source--collapsed" aria-labelledby="pl-source-title" data-page-guide-pl-input="true">
        <div className="pl-source-bar">
          <div className="pl-source-bar-copy">
            <h2 id="pl-source-title" className="text-balance">{playlistName ?? sourceLabel ?? "歌单来源"}</h2>
            <span className="pl-source-meta">
              {playlistName && sourceLabel ? `${sourceLabel} · ` : ""}
              {countText}
            </span>
          </div>
          <Button type="button" variant="ghost" size="sm" disabled={locked} onClick={onEdit}>更换来源</Button>
        </div>
      </section>
    );
  }

  return (
    <section className="pl-source" aria-labelledby="pl-source-title" data-page-guide-pl-input="true">
      <h2 id="pl-source-title" className="sr-only">歌单来源</h2>
      <form
        className="pl-source-form"
        onSubmit={(event) => {
          event.preventDefault();
          if (!input.trim() || locked) return;
          if (recognized.kind === "empty") {
            setValidationError(inputMode === "link"
              ? "没有找到歌单链接。请粘贴公开歌单的分享链接，或切换到曲目列表。"
              : "没解析出任何曲目。请每行填写一首「歌名 - 歌手」。");
            return;
          }
          onStart();
        }}
      >
        <div className="pl-source-top">
          <div className="pl-input-modes" role="group" aria-label="导入方式">
            {(["link", "text"] as const).map((mode) => (
              <Button
                key={mode}
                type="button"
                size="sm"
                variant="ghost"
                aria-pressed={inputMode === mode}
                disabled={locked}
                onClick={() => {
                  setInputMode(mode);
                  setValidationError(null);
                  if (loadError) setError(null);
                }}
              >
                {mode === "link" ? "歌单链接" : "曲目列表"}
              </Button>
            ))}
          </div>
          <details className="pl-search-settings">
            <summary>
              <ChevronDown size={15} />
              匹配设置
              <small>{STATUS_SCOPE_OPTIONS.find((option) => option.value === statusScope)?.label}</small>
            </summary>
            <div className="pl-search-options">
              <div className="pl-field">
                <label htmlFor="pl-status-scope">谱面状态</label>
                <select
                  id="pl-status-scope"
                  className="opp-input"
                  value={statusScope}
                  disabled={locked}
                  onChange={(event) => setStatusScope(event.target.value as PlaylistStatusScope)}
                >
                  {STATUS_SCOPE_OPTIONS.map((option) => (
                    <option key={option.value} value={option.value} title={option.title}>{option.label}</option>
                  ))}
                </select>
              </div>
              <label className="pl-check">
                <input
                  type="checkbox"
                  checked={allowFreeTextFallback}
                  disabled={locked}
                  onChange={(event) => setAllowFreeTextFallback(event.target.checked)}
                />
                宽松关键词兜底
              </label>
            </div>
          </details>
        </div>

        <div className="pl-source-fields">
          <div className="pl-field">
            <label htmlFor="playlist-import-input" className="sr-only">
              {inputMode === "link" ? "公开歌单链接" : "曲目列表"}
            </label>
            {inputMode === "link" ? (
              <Input
                id="playlist-import-input"
                value={input}
                onChange={(event) => editInput(event.target.value)}
                onPaste={(event) => {
                  const pasted = event.clipboardData.getData("text");
                  if (!/[\r\n]/.test(pasted)) return;
                  event.preventDefault();
                  const { selectionStart, selectionEnd } = event.currentTarget;
                  editInput(input.slice(0, selectionStart ?? 0) + pasted.replace(/[\r\n]+/g, " ") + input.slice(selectionEnd ?? input.length));
                }}
                placeholder="粘贴网易云、QQ 音乐或 Apple Music 歌单链接或分享文案"
                autoComplete="off"
                spellCheck={false}
                disabled={locked}
                aria-invalid={Boolean(sourceError)}
                aria-describedby={sourceError ? "pl-source-help pl-source-error" : "pl-source-help"}
              />
            ) : (
              <textarea
                id="playlist-import-input"
                className="opp-input"
                value={input}
                onChange={(event) => editInput(event.target.value)}
                placeholder="每行一首：歌名 - 歌手（例如 Duplicity Shade - Sennzai / HyuN）"
                rows={4}
                disabled={locked}
                aria-invalid={Boolean(sourceError)}
                aria-describedby={sourceError ? "pl-source-help pl-source-error" : "pl-source-help"}
              />
            )}
          </div>
          <Button type="submit" variant="primary" disabled={locked || !input.trim()} data-page-guide-pl-start="true">
            {phase === "loading" ? "正在读取…" : "解析并匹配"}
          </Button>
        </div>

        <div id="pl-source-help" className="pl-source-help">
          {inputMode === "link" ? (
            <>
              {hint ? <span className="pl-source-detected">链接来源 · {hint}</span> : null}
              {recognized.kind === "link" && !hint
                ? <span>尚未识别来源，解析时会检查链接。</span>
                : <span>支持网易云音乐、QQ 音乐和 Apple Music 公开歌单。</span>}
            </>
          ) : <span>每行一首，格式为「歌名 - 歌手」。</span>}
        </div>
        {sourceError ? <p id="pl-source-error" className="pl-inline-error" role="alert">{sourceError}</p> : null}
      </form>
    </section>
  );
}
