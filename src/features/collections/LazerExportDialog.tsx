import { Share2 } from "lucide-react";
import { useState } from "react";

import { AppDialog } from "../../shared/components/AppDialog";
import { Button } from "../../shared/components/ui";
import type { CollectionFolderSummary, Ruleset } from "../../shared/types/osu";
import { ImportRulesetPicker } from "./ImportRulesetPicker";

export interface LazerExportOptions {
  /** 导出前自动下载所选收藏夹中本地缺失的谱面并解压进导出目录 `Songs/`。 */
  downloadMissing: boolean;
  /** 导出打包成功后自动删除本次下载的临时 `.osz` 曲包（避免残留桌面或下载目录）。 */
  deleteArchives: boolean;
}

/**
 * 导出给 lazer 对话框：基于上游标准 `AppDialog`，选择收藏夹、补齐模式范围与临时曲包清理选项。
 *
 * 由父组件按需挂载（`open ? <LazerExportDialog/> : null`），因此默认全选只需在
 * 初始化时算一次：每次打开都是一次全新选择，卸载即重置。
 */
export function LazerExportDialog({
  folders,
  busy,
  importRulesets,
  onImportRulesetsChange,
  onCancel,
  onConfirm,
}: {
  folders: CollectionFolderSummary[];
  busy: boolean;
  importRulesets: readonly Ruleset[];
  onImportRulesetsChange: (next: Ruleset[]) => void;
  onCancel: () => void;
  onConfirm: (folderIds: string[], options: LazerExportOptions) => void;
}) {
  // 默认预选非 lazer 来源的收藏夹（避免把本机 lazer 已有镜像重复导回）；
  // lazer 来源仍保留在列表中，有跨机打包迁移需求时可手动勾选。
  const [selected, setSelected] = useState<string[]>(() =>
    folders.filter((folder) => folder.source !== "lazer").map((folder) => folder.id),
  );
  const [downloadMissing, setDownloadMissing] = useState(true);
  const [deleteArchives, setDeleteArchives] = useState(true);
  const toggle = (id: string) => {
    setSelected((previous) =>
      previous.includes(id) ? previous.filter((item) => item !== id) : [...previous, id],
    );
  };
  const selectedMissingCount = folders
    .filter((folder) => selected.includes(folder.id))
    .reduce((sum, folder) => sum + folder.missing_count, 0);
  const rulesetInvalid = downloadMissing && importRulesets.length === 0;

  return (
    <AppDialog
      closeDisabled={busy}
      description="导出后，在 osu!lazer 设置中打开「首次设置向导」，进入「导入」，选择 OPP 新建的子目录，勾选「谱面」和「收藏夹」。lazer 会合并同名收藏夹。"
      footer={
        <>
          <Button disabled={busy} onClick={onCancel} variant="ghost">取消</Button>
          <Button
            disabled={busy || selected.length === 0 || rulesetInvalid}
            onClick={() => onConfirm(selected, { downloadMissing, deleteArchives })}
            title={rulesetInvalid ? "请至少选择一种模式" : undefined}
            variant="primary"
          >
            选择导出目录
          </Button>
        </>
      }
      icon={<Share2 className="size-5" />}
      onOpenChange={(next) => { if (!next && !busy) onCancel(); }}
      open
      size="md"
      title="选择要导出到 lazer 的收藏夹"
    >
      <div className="flex items-center gap-2 text-xs">
        <Button disabled={busy || folders.length === 0} onClick={() => setSelected(folders.map((folder) => folder.id))} size="sm" type="button" variant="ghost">全选</Button>
        <Button disabled={busy || selected.length === 0} onClick={() => setSelected([])} size="sm" type="button" variant="ghost">清空</Button>
        <span className="ml-auto text-[var(--text-muted)]">已选 {selected.length} / {folders.length}</span>
      </div>
      <div className="collection-lazer-list">
        {folders.length === 0 ? (
          <p className="p-3 text-sm text-[var(--text-muted)]">还没有收藏夹可导出。</p>
        ) : (
          folders.map((folder) => (
            <label className="collection-lazer-item" key={folder.id}>
              <input
                checked={selected.includes(folder.id)}
                onChange={() => toggle(folder.id)}
                type="checkbox"
              />
              <span className="collection-lazer-name" title={folder.name}>{folder.name}</span>
              <span className="collection-lazer-meta">
                {folder.source === "lazer" ? `lazer · ${folder.entry_count} 个难度` : `${folder.entry_count} 个难度`}
              </span>
            </label>
          ))
        )}
      </div>
      <label className="collection-lazer-option">
        <input
          checked={downloadMissing}
          disabled={busy}
          onChange={(event) => setDownloadMissing(event.target.checked)}
          type="checkbox"
        />
        <span>
          <strong>同时下载缺失谱面（无需安装 osu!stable）</strong>
          <small>
            {selectedMissingCount > 0
              ? `所选收藏夹含约 ${selectedMissingCount} 个本地缺失条目，将按下方所选模式下载曲包、回填精确 MD5 并直接打入导出包。`
              : "自动检查所选收藏夹的缺失曲包并按下方所选模式补齐进导出目录；本地已有的谱面直接复用。"}
          </small>
        </span>
      </label>
      {downloadMissing ? (
        <div className="collection-lazer-ruleset">
          <div className="collection-lazer-ruleset-head">
            <span>补齐模式范围</span>
            {rulesetInvalid ? <small className="collection-lazer-ruleset-warn">请至少选择一种模式</small> : null}
          </div>
          <ImportRulesetPicker value={importRulesets} onChange={onImportRulesetsChange} />
          <label className="collection-lazer-suboption">
            <input
              checked={deleteArchives}
              disabled={busy}
              onChange={(event) => setDeleteArchives(event.target.checked)}
              type="checkbox"
            />
            <span>导入打包成功后自动删除下载的 .osz 曲包（不留存在桌面或缓存目录）</span>
          </label>
        </div>
      ) : null}
    </AppDialog>
  );
}
