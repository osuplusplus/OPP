import { useSyncExternalStore } from "react";
import { desktopApi } from "../../shared/lib/tauri";
import type { BeatmapDownloadItem, BeatmapDownloadJob, BeatmapDownloadJobRequest, BeatmapDownloadTarget, OnlineBeatmapset, OsuClient, Ruleset } from "../../shared/types/osu";

export type BeatmapDownloadSelection = Pick<OnlineBeatmapset, "id" | "title" | "artist" | "creator" | "status" | "availability"> & {
  beatmaps?: { id: number }[];
  allow_extra_difficulties?: boolean;
};

export function downloadItems(items: BeatmapDownloadSelection[]): BeatmapDownloadItem[] {
  return items.filter((item) => !item.availability?.download_disabled).map((item) => ({
    beatmapset_id: item.id, artist: item.artist, title: item.title,
    expected_beatmap_ids: item.beatmaps?.map((map) => map.id),
    allow_extra_difficulties: item.allow_extra_difficulties,
  }));
}

type PreparedItems = { items: BeatmapDownloadItem[]; warning?: string };

type DownloadDraft = { title: string } & (
  | { items: BeatmapDownloadItem[] | Promise<PreparedItems>; defaultClient?: OsuClient | null; warning?: string }
  | {
    folderIds: string[] | Promise<string[]>;
    writeBack: boolean;
    chooseCollectionLimit?: boolean;
    rulesets?: Ruleset[];
    deleteArchives?: boolean;
    rebuildOsuDb?: boolean;
    launchStable?: boolean;
  }
  | { retry: { id: number; collection: boolean } }
);

type PreparedDownload = {
  target: BeatmapDownloadTarget;
  warning?: string;
  options?: BeatmapDownloadJobRequest;
};

async function prepareDownload(draft: DownloadDraft): Promise<PreparedDownload> {
  if ("retry" in draft) {
    const options = await desktopApi.prepareBeatmapDownloadRetry(draft.retry.id);
    return { target: options.target, options };
  }
  if ("folderIds" in draft) {
    return {
      target: {
        kind: "collection",
        folder_ids: await draft.folderIds,
        write_back: draft.writeBack,
        rulesets: draft.rulesets,
        delete_archives: draft.deleteArchives,
        rebuild_osu_db: draft.rebuildOsuDb,
        launch_stable: draft.launchStable,
      },
    };
  }
  const { items, warning } = Array.isArray(draft.items)
    ? { items: draft.items, warning: draft.warning }
    : await draft.items;
  return { target: { kind: "beatmapsets", items, client: null }, warning };
}

function createStore<T>(initial: T) {
  let value = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => value,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    set(next: T) {
      value = next;
      listeners.forEach((listener) => listener());
    },
  };
}

type Confirmation = {
  id: number;
  draft: DownloadDraft;
  prepared: Promise<PreparedDownload>;
  opener: HTMLElement | null;
  resolve: (job: BeatmapDownloadJob | null) => void;
};
const confirmations = createStore<Confirmation[]>([]);
let nextConfirmationId = 0;

export function requestBeatmapDownload(draft: DownloadDraft): Promise<BeatmapDownloadJob | null> {
  const prepared = prepareDownload(draft);
  // Metadata import may finish after the user closes the confirmation.
  void prepared.catch(() => undefined);
  return new Promise((resolve) => {
    confirmations.set([...confirmations.get(), { id: ++nextConfirmationId, draft, prepared, opener: document.activeElement instanceof HTMLElement ? document.activeElement : null, resolve }]);
  });
}

export const useDownloadConfirmation = () => useSyncExternalStore(confirmations.subscribe, confirmations.get)[0];

export function settleConfirmation(id: number, job: BeatmapDownloadJob | null) {
  const current = confirmations.get();
  current.find((entry) => entry.id === id)?.resolve(job);
  confirmations.set(current.filter((entry) => entry.id !== id));
}

export function dismissDownloadConfirmations() {
  const current = confirmations.get();
  confirmations.set([]);
  current.forEach((entry) => entry.resolve(null));
}

const jobs = createStore<BeatmapDownloadJob[]>([]);
export const getDownloadJobs = jobs.get;
export const useDownloadJobs = () => useSyncExternalStore(jobs.subscribe, jobs.get);

export function recordDownloadJob(job: BeatmapDownloadJob) {
  const current = jobs.get();
  const previous = current.find((entry) => entry.id === job.id);
  if (previous && previous.sequence >= job.sequence) return;
  jobs.set(previous
    ? current.map((entry) => entry.id === job.id ? job : entry)
    : [...current, job].sort((left, right) => left.id - right.id));
}

export function isDownloadDone(job: BeatmapDownloadJob) {
  return job.phase === "completed" || job.phase === "failed" || job.phase === "cancelled";
}

export function waitForDownloadJob(job: BeatmapDownloadJob): Promise<BeatmapDownloadJob> {
  return new Promise((resolve) => {
    const settle = () => {
      const latest = jobs.get().find((entry) => entry.id === job.id);
      if (latest && isDownloadDone(latest)) {
        unsubscribe();
        resolve(latest);
      }
    };
    const unsubscribe = jobs.subscribe(settle);
    settle();
  });
}

export async function listenToDownloadJobs() {
  const dispose = await desktopApi.onBeatmapDownloadJob(recordDownloadJob);
  try {
    (await desktopApi.getBeatmapDownloadJobs()).forEach(recordDownloadJob);
    return dispose;
  } catch (error) {
    dispose();
    throw error;
  }
}

const selection = createStore<BeatmapDownloadSelection[]>([]);
export const useDownloadSelection = () => useSyncExternalStore(selection.subscribe, selection.get);

export function addDownloadSelection(items: BeatmapDownloadSelection[]) {
  const selected = new Map(selection.get().map((item) => [item.id, item]));
  const previousCount = selected.size;
  let blocked = 0;
  for (const item of items) {
    if (item.availability?.download_disabled) blocked++;
    else if (!selected.has(item.id)) selected.set(item.id, item);
  }
  selection.set([...selected.values()]);
  const added = selected.size - previousCount;
  return { added, blocked, duplicates: items.length - added - blocked };
}

export function removeDownloadSelection(items: BeatmapDownloadSelection[]) {
  const removed = new Set(items.map((item) => item.id));
  selection.set(selection.get().filter((item) => !removed.has(item.id)));
}


export function toggleDownloadSelection(item: BeatmapDownloadSelection) {
  if (selection.get().some((selected) => selected.id === item.id)) removeDownloadSelection([item]);
  else addDownloadSelection([item]);
}

export async function downloadSelectionItems(items: BeatmapDownloadSelection[]) {
  const job = await requestBeatmapDownload({ title: "在线谱面清单", items: downloadItems(items) });
  if (job) removeDownloadSelection(items);
}
