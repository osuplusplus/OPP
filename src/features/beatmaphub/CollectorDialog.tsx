import { Download } from "lucide-react";
import { AppDialog } from "../../shared/components/AppDialog";
import { Button } from "../../shared/components/ui";
import { useCollectorDetail } from "./api";
import { hubError } from "./model";
import type { HubImportTask, useHubImport } from "./useHubImport";

/** osu!Collector 收藏集合详情：本地已有/缺失统计、难度样本与导入入口。 */
export function CollectorDialog({ id, open, onClose, task, importBusy, onImport }: {
  id: number; open: boolean; onClose: () => void;
  task?: HubImportTask; importBusy: boolean;
  onImport: ReturnType<typeof useHubImport>["runCollector"];
}) {
  const detail = useCollectorDetail(open ? id : null);
  const data = detail.data;
  const hasMissing = (data?.missing_sets ?? 0) > 0;
  const footer = <div className="hub-import-footer">
    {task ? <div role={task.error ? "alert" : "status"} className={task.error ? "hub-error" : "hub-feedback"}><p>{task.message}</p>{task.error ? <p>{task.error}</p> : null}</div> : null}
    <div className="hub-inline-actions">
      {!task?.imported && <Button loading={task?.phase === "importing"} disabled={importBusy || !data} onClick={() => data && void onImport(data.collection.id, data.collection.name, false)}>仅导入收藏夹</Button>}
      {hasMissing && data && <Button variant="primary" disabled={importBusy} onClick={() => void onImport(data.collection.id, data.collection.name, true)}><Download size={16} />{task?.imported ? "补齐缺失谱面" : "导入并补齐"}</Button>}
    </div>
  </div>;
  return <AppDialog open={open} onOpenChange={(value) => { if (!value) onClose(); }} overlayProps={{ className: "hub-overlay" }} title={data?.collection.name ?? "osu!Collector 收藏集合"} description={`osu!Collector · ${data?.collection.uploader ?? "…"}`} size="lg" contentClassName="hub-dialog hub-detail" bodyClassName="hub-detail-body" closeLabel="关闭收藏集合详情" footer={footer}>
    <div className="hub-detail-content">
      {detail.isPending ? <p role="status">正在读取收藏集合…</p> : detail.error ? <div className="hub-error" role="alert"><p>{hubError(detail.error)}</p><Button size="sm" onClick={() => void detail.refetch()}>重试</Button></div> : data ? <>
        <p className="hub-description"><span className="hub-source-badge">osu!Collector</span>{data.collection.description || "来自 osu!Collector 的社区收藏集合，导入后以 [OC] 前缀保存为本地收藏夹。"}</p>
        <div className="hub-preview-counts"><div><strong>{data.total_sets}</strong><span>谱面集</span></div><div><strong>{data.local_sets}</strong><span>本地已有</span></div><div><strong>{data.missing_sets}</strong><span>需要下载</span></div></div>
        {data.unsubmitted_beatmaps ? <p className="hub-muted">{data.unsubmitted_beatmaps} 张未上架难度没有在线 ID，不会导入或补齐。</p> : null}
        <section aria-label="难度样本"><div className="hub-section-heading"><h3>难度样本</h3><span className="hub-muted">共 {data.collection.beatmap_count} 张难度，导入时拉取全部</span></div>
          <ol className="hub-track-list">{data.preview.map((beatmap) => <li key={beatmap.beatmap_id}><span className="hub-track-index">{beatmap.difficulty_rating != null ? `${beatmap.difficulty_rating.toFixed(2)}★` : "—"}</span><div><strong>{beatmap.difficulty_name}</strong><p>{beatmap.title} · {beatmap.artist} · {beatmap.creator}</p></div><span className="hub-track-status">{beatmap.local ? "本地已有" : "待下载"}</span></li>)}</ol>
        </section>
      </> : null}
    </div>
  </AppDialog>;
}
