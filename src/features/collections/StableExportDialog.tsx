import { Save } from "lucide-react";
import { useState } from "react";

import { AppDialog } from "../../shared/components/AppDialog";
import { Button } from "../../shared/components/ui";
import type { CollectionFolderSummary, Ruleset } from "../../shared/types/osu";
import { ImportRulesetPicker } from "./ImportRulesetPicker";

export interface StableExportOptions {
  /** 解压进 Songs 成功后自动删除本次下载的临时 `.osz` 曲包。 */
  deleteArchives: boolean;
  /** 导出完成后自动启动 osu!stable（若有新曲包解压，会先自动备份并重建 `osu!.db` 保证谱面与收藏夹全部入库）。 */
  autoLaunch: boolean;
}

/**
 * 补齐并写回 osu!stable 对话框：基于上游标准 `AppDialog`，选完收藏夹与模式后全流程一键自动化执行
 * （下载缺失曲包 → 解压进真实 Songs → 删除临时 .osz → 备份重建 osu!.db → 写回 collection.db → 启动游戏）。
 */
export function StableExportDialog({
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
  onConfirm: (folderIds: string[], options: StableExportOptions) => void;
}) {
  // 默认勾选所有参与 Stable 同步的非只读收藏夹（避免把只读 lazer 镜像误勾选进来）。
  const exportableFolders = folders.filter((folder) => folder.source !== "lazer");
  const excludedLazerCount = folders.length - exportableFolders.length;
  const [selected, setSelected] = useState<string[]>(() =>
    exportableFolders.filter((folder) => folder.stable_sync !== false).map((folder) => folder.id),
  );
  const [deleteArchives, setDeleteArchives] = useState(true);
  const [autoLaunch, setAutoLaunch] = useState(true);
  const toggle = (id: string) => {
    setSelected((previous) =>
      previous.includes(id) ? previous.filter((item) => item !== id) : [...previous, id],
    );
  };
  const rulesetInvalid = importRulesets.length === 0;

  return (
    <AppDialog
      closeDisabled={busy}
      description="确认后将自动下载缺失谱面、解压进 Songs、安全写回 collection.db（保留游戏已有收藏夹）。如本次有新谱面入库，将自动备份并重建 osu!.db，避免启动后收藏夹变空。"
      footer={
        <>
          <Button disabled={busy} onClick={onCancel} variant="ghost">取消</Button>
          <Button
            disabled={busy || selected.length === 0 || rulesetInvalid}
            onClick={() => onConfirm(selected, { deleteArchives, autoLaunch })}
            title={rulesetInvalid ? "请至少选择一种模式" : undefined}
            variant="primary"
          >
            开始补齐并写回
          </Button>
        </>
      }
      icon={<Save className="size-5" />}
      onOpenChange={(next) => { if (!next && !busy) onCancel(); }}
      open
      size="md"
      title="选择要补齐并写回 osu!stable 的收藏夹"
    >
      <div className="flex items-center gap-2 text-xs">
        <Button disabled={busy || exportableFolders.length === 0} onClick={() => setSelected(exportableFolders.map((folder) => folder.id))} size="sm" type="button" variant="ghost">全选</Button>
        <Button disabled={busy || selected.length === 0} onClick={() => setSelected([])} size="sm" type="button" variant="ghost">清空</Button>
        <span className="ml-auto text-[var(--text-muted)]">已选 {selected.length} / {exportableFolders.length}</span>
      </div>
      <div className="collection-lazer-list">
        {exportableFolders.length === 0 ? (
          <p className="p-3 text-sm text-[var(--text-muted)]">还没有可写回 Stable 的收藏夹。</p>
        ) : (
          exportableFolders.map((folder) => (
            <label className="collection-lazer-item" key={folder.id}>
              <input
                checked={selected.includes(folder.id)}
                onChange={() => toggle(folder.id)}
                type="checkbox"
              />
              <span className="collection-lazer-name" title={folder.name}>{folder.name}</span>
              <span className="collection-lazer-meta">{folder.entry_count} 个难度</span>
            </label>
          ))
        )}
      </div>
      {excludedLazerCount > 0 ? (
        <p className="mt-2 text-xs text-[var(--text-muted)]">
          另有 {excludedLazerCount} 个 osu!lazer 只读收藏夹不直接参与 Stable 同步，如需迁移可在详情页导出分享码后再导入。
        </p>
      ) : null}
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
          <span>导入成功后自动删除下载的 .osz 曲包（不留存在桌面或缓存目录）</span>
        </label>
        <label className="collection-lazer-suboption">
          <input
            checked={autoLaunch}
            disabled={busy}
            onChange={(event) => setAutoLaunch(event.target.checked)}
            type="checkbox"
          />
          <span>写回完成后自动启动 osu!stable 完成全量入库与加载</span>
        </label>
      </div>
    </AppDialog>
  );
}
