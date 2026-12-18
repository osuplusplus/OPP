import { useState } from "react";
import { Download, RefreshCw } from "lucide-react";
import { desktopApi } from "../../shared/lib/tauri";
import { errorMessage } from "../../shared/lib/format";
import type { CollectionEntry, CollectionFolderSummary, CollectionPoolSnapshot } from "../../shared/types/osu";
import { downloadItems, requestBeatmapDownload } from "../beatmap-downloads/api";
import { useSyncTournamentPool } from "./api";
import { PoolMetadataRepair } from "./PoolMetadataRepair";
import { savedPoolDownloads } from "./model";

export function CollectionPoolActions({ folder, pool, onImportStable }: {
  folder: CollectionFolderSummary; pool: CollectionPoolSnapshot; onImportStable: () => Promise<void>;
}) {
  const sync = useSyncTournamentPool(pool.reference);
  const [preparing, setPreparing] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const start = async () => {
    setPreparing(true); setNotice(null);
    try {
      const items = (async () => {
        // Keep all pages on the same collection revision.
        const entries: CollectionEntry[] = [];
        for (let offset = 0; offset < folder.entry_count; offset += 100) {
          const page = await desktopApi.queryCollectionEntries(folder.id, offset, 100, folder.revision);
          entries.push(...page.items);
        }
        const { items, unavailable } = savedPoolDownloads(entries, pool);
        return {
          items: downloadItems(items),
          warning: unavailable.length ? `有 ${unavailable.length} 个图位缺少资料或禁止下载：${unavailable.map((id) => `BID ${id}`).join("、")}` : undefined,
        };
      })();
      await requestBeatmapDownload({ title: folder.name, items, defaultClient: null });
    } finally {
      setPreparing(false);
    }
  };
  const busy = preparing || sync.isPending;
  return <section className="collection-pool-info" aria-label="比赛图池信息">
    <div className="collection-pool-actions"><small>{folder.stable_sync === false ? "仅保存在 OPP" : "已加入 Stable 同步"} · osu!standard</small>
      <button disabled={busy} onClick={() => void start()}><Download size={15} />下载图池</button>
      <button disabled={busy} onClick={() => { setPreparing(true); void onImportStable().catch((e) => setNotice(errorMessage(e))).finally(() => setPreparing(false)); }}>导入 Stable</button>
    </div>
    <details className="collection-pool-settings"><summary>图池设置</summary>
      <p>{[pool.tournament, pool.season, pool.category].filter(Boolean).join(" · ")}</p>
      <p className="collection-muted">同步会替换来源图池，移除旧图及手动添加的图；你的笔记、标签和成绩会保留。</p>
      <div className="collection-pool-actions">
      <button disabled={busy} onClick={() => sync.mutate()}><RefreshCw size={15} />{sync.isPending ? "正在同步…" : "同步图池"}</button>
    </div></details>
    {notice && <p role="status">{notice}</p>}
    {sync.error && <p role="alert">{errorMessage(sync.error)}</p>}

    <PoolMetadataRepair folderId={folder.id} pool={pool} />
  </section>;
}
