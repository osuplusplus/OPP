import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { BeatmapHubImportResult, OnlineBeatmapset } from "../../shared/types/osu";
import { requestBeatmapDownload } from "../beatmap-downloads/api";
import { hubApi, hubPackKey } from "./api";
import { hubError } from "./model";

export interface HubImportTask {
  id: string;
  title: string;
  phase: "importing" | "complete" | "error";
  imported?: BeatmapHubImportResult;
  message: string;
  error?: string;
}

export function useHubImport() {
  const client = useQueryClient();
  const [tasks, setTasks] = useState<Record<string, HubImportTask>>({});
  const tasksRef = useRef<Record<string, HubImportTask>>({});
  const activeId = useRef<string | null>(null);
  const patch = (id: string, value: Partial<HubImportTask>) => {
    tasksRef.current = { ...tasksRef.current, [id]: { ...tasksRef.current[id], ...value } };
    setTasks(tasksRef.current);
  };

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void hubApi.onCollectorProgress((progress) => {
      const id = `oc-${progress.collection_id}`;
      if (!disposed && activeId.current === id && tasksRef.current[id]?.phase === "importing") {
        patch(id, { message: `正在从 osu!Collector 拉取难度 ${progress.beatmaps}/${progress.total_beatmaps}…` });
      }
    }).then((stop) => { if (disposed) stop(); else unlisten = stop; }).catch(() => undefined);
    return () => { disposed = true; unlisten?.(); };
  }, []);

  const runImport = async (id: string, title: string, download: boolean, create: () => Promise<BeatmapHubImportResult>) => {
    if (activeId.current) return;
    activeId.current = id;
    const previous = tasksRef.current[id]?.imported;
    if (!previous) patch(id, { id, title, phase: "importing", message: "正在创建收藏夹…", error: undefined });
    const imported = previous ? Promise.resolve(previous) : create().then((result) => {
      patch(id, { phase: "complete", imported: result, message: `已导入 ${result.imported_sets} 个谱面集${result.unresolved_sets ? `（${result.unresolved_sets} 个以占位条目导入）` : ""}` });
      void client.invalidateQueries({ queryKey: ["collections"] });
      return result;
    });
    try {
      if (download) {
        await Promise.all([imported, requestBeatmapDownload({
          title, folderIds: imported.then((folder) => [folder.folder_id]), writeBack: false, chooseCollectionLimit: true,
        })]);
      } else {
        await imported;
      }
    } catch (error) {
      patch(id, { phase: "error", error: hubError(error), message: "导入未完成" });
    } finally {
      activeId.current = null;
      void client.invalidateQueries({ queryKey: hubPackKey });
    }
  };

  return {
    tasks,
    busy: Object.values(tasks).some((task) => task.phase === "importing"),
    run: (id: string, title: string, resolved: OnlineBeatmapset[], download: boolean) =>
      runImport(id, title, download, () => hubApi.importPack(id, resolved)),
    runCollector: (id: number, title: string, download: boolean) =>
      runImport(`oc-${id}`, title, download, () => hubApi.importCollector(id)),
  };
}
