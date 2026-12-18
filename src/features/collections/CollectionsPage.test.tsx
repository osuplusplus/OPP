import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, expect, it, vi } from "vitest";
import { desktopApi } from "../../shared/lib/tauri";
import type { BeatmapDownloadJob, CollectionFolderSummary, CollectionRefreshPreview } from "../../shared/types/osu";
import { CollectionsPage } from "./CollectionsPage";

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
}));

vi.mock("../../shared/lib/tauri", async (original) => {
  const real = await original<typeof import("../../shared/lib/tauri")>();
  return { ...real, desktopApi: { ...real.desktopApi,
    listCollectionSummaries: vi.fn().mockResolvedValue({ folders: [], sources: [] }),
    previewCollectionRefresh: vi.fn().mockRejectedValue({ code: "COLLECTION_SOURCE_UNAVAILABLE", message: "未配置 osu!lazer 数据目录" }),
    refreshCollectionSummaries: vi.fn().mockResolvedValue({ folders: [], sources: [] }),
    exportLazerBundle: vi.fn().mockResolvedValue({
      written_folders: 1,
      skipped_entries: 0,
      copied_sets: 1,
      missing_maps: 0,
      download_failures: [],
      archive_failures: [],
      directory: "D:\\lazer-export\\OPP-lazer-import-fixture",
    }),
    getSettings: vi.fn().mockResolvedValue({
      beatmap_download_directory: "C:\\Users\\Player\\Desktop",
      default_beatmap_download_provider: "sayobot",
      include_video_in_beatmap_downloads: false,
    }),
    submitBeatmapDownload: vi.fn().mockResolvedValue({
      id: 1,
      sequence: 1,
      title: "补齐并写回 osu!stable",
      phase: "completed",
      cancelling: false,
      destination: "C:\\osu!\\.opp-stable-cache",
      provider: "sayobot",
      client: "stable",
      collection: true,
      progress: {
        phase: "finished",
        total: 1,
        processed: 1,
        completed: 1,
        skipped: 0,
        failed: 0,
        current_beatmapset_id: null,
        current_title: null,
        message: null,
      },
      rate: null,
      message: null,
      result: null,
      imported: 1,
      import_errors: [],
      written_folders: 1,
      write_deferred: false,
      error: null,
    } satisfies BeatmapDownloadJob),
    onBeatmapDownloadProgress: vi.fn().mockResolvedValue(() => undefined),
  } };
});

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
});

it("reads the explicitly selected lazer source and exposes source errors", async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><CollectionsPage /></MemoryRouter></QueryClientProvider>);
  await screen.findByText("还没有收藏夹");
  await userEvent.click(screen.getByRole("button", { name: "读取 lazer" }));
  expect(desktopApi.previewCollectionRefresh).toHaveBeenCalledWith("lazer");
  expect(await screen.findByText("未配置 osu!lazer 数据目录")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "导出给 lazer" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "补齐并写回 Stable" })).toBeInTheDocument();
  // 模式选择收进导入/导出弹窗，绝不直接平铺在收藏夹主工具栏。
  expect(screen.queryByRole("group", { name: "导入模式范围" })).not.toBeInTheDocument();
  client.clear();
});

it("describes the Stable import flow and restores focus to the help button", async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><CollectionsPage /></MemoryRouter></QueryClientProvider>);
  const user = userEvent.setup();
  const help = screen.getByRole("button", { name: "如何导入 lazer" });
  await user.click(help);
  expect(screen.getByRole("dialog", { name: "如何导入 lazer" })).toHaveAccessibleDescription(/Realm/);
  expect(screen.getByText("collection.db")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "知道了" }));
  await waitFor(() => expect(help).toHaveFocus());
  client.clear();
});

it("confirms the diff dialog before mirroring the stable side into OPP", async () => {
  const diff: CollectionRefreshPreview = {
    client: "stable",
    has_changes: true,
    additions: [{ name: "FromGame", source: "stable", entry_count: 3, entries_added: 0, entries_removed: 0, pending_overwrite: false }],
    updates: [],
    removals: [{ name: "WrittenBefore", source: "opp", entry_count: 5, entries_added: 0, entries_removed: 0, pending_overwrite: false }],
    preserved: [],
  };
  vi.mocked(desktopApi.previewCollectionRefresh).mockResolvedValueOnce(diff);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><CollectionsPage /></MemoryRouter></QueryClientProvider>);
  await screen.findByText("还没有收藏夹");
  await userEvent.click(screen.getByRole("button", { name: "读取 Stable" }));
  expect(await screen.findByText("读取 osu!stable 收藏夹")).toBeInTheDocument();
  expect(screen.getByText("FromGame")).toBeInTheDocument();
  expect(screen.getByText("WrittenBefore")).toBeInTheDocument();
  // 未确认前不执行覆盖。
  expect(desktopApi.refreshCollectionSummaries).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "覆盖 OPP 收藏夹" }));
  expect(desktopApi.refreshCollectionSummaries).toHaveBeenCalledWith("stable");
  expect(await screen.findByText("已按 osu!stable 侧覆盖 OPP 收藏夹：新增 1、更新 0、删除 1。")).toBeInTheDocument();
  client.clear();
});

it("applies a no-diff read directly without the dialog", async () => {
  vi.mocked(desktopApi.previewCollectionRefresh).mockResolvedValueOnce({
    client: "stable", has_changes: false, additions: [], updates: [], removals: [], preserved: [],
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><CollectionsPage /></MemoryRouter></QueryClientProvider>);
  await screen.findByText("还没有收藏夹");
  await userEvent.click(screen.getByRole("button", { name: "读取 Stable" }));
  expect(await screen.findByText("已读取 osu!stable 收藏夹，与游戏侧一致。")).toBeInTheDocument();
  expect(desktopApi.refreshCollectionSummaries).toHaveBeenCalledWith("stable");
  client.clear();
});

it("updates the same OPP card with both client statuses when the collection data refreshes", async () => {
  const folder: CollectionFolderSummary = {
    id: "o1", name: "练习收藏", creator: "op", source: "opp", read_only: false, pending_write: false,
    entry_count: 1, missing_count: 0, beatmapset_count: 1, revision: 1,
    client_presence: { stable: "missing", lazer: "present" },
  };
  const updated = { folders: [{ ...folder, client_presence: { stable: "present", lazer: "present" } }], sources: [] } as const;
  const updatedSnapshot = { folders: [...updated.folders], sources: [] };
  vi.mocked(desktopApi.listCollectionSummaries)
    .mockResolvedValueOnce({ folders: [folder], sources: [] })
    .mockResolvedValueOnce(updatedSnapshot);
  vi.mocked(desktopApi.previewCollectionRefresh).mockResolvedValueOnce({
    client: "stable", has_changes: false, additions: [], updates: [], removals: [], preserved: [],
  });
  vi.mocked(desktopApi.refreshCollectionSummaries).mockResolvedValueOnce(updatedSnapshot);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><CollectionsPage /></MemoryRouter></QueryClientProvider>);
  const card = await screen.findByRole("button", { name: "打开收藏夹 练习收藏" });
  expect(card).toHaveAccessibleDescription(/Stable.*未匹配.*lazer.*已有/);
  await userEvent.click(screen.getByRole("button", { name: "读取 Stable" }));
  await waitFor(() => expect(card).toHaveAccessibleDescription(/Stable.*已有.*lazer.*已有/));
  expect(screen.getByRole("button", { name: "打开收藏夹 练习收藏" })).toBe(card);
  expect(screen.queryByRole("combobox", { name: "收藏夹来源" })).not.toBeInTheDocument();
  client.clear();
});

it("passes the lazer backup and download options to the native export", async () => {
  const folder: CollectionFolderSummary = {
    id: "f1", name: "网易云歌单", creator: "op", source: "opp", read_only: false, pending_write: true,
    entry_count: 4, missing_count: 2, beatmapset_count: 2, revision: 1,
  };
  vi.mocked(desktopApi.listCollectionSummaries).mockResolvedValue({ folders: [folder], sources: [] });
  vi.mocked(open).mockResolvedValueOnce("/home/player/export");
  vi.mocked(desktopApi.exportLazerBundle).mockResolvedValueOnce({
    written_folders: 1,
    skipped_entries: 0,
    copied_sets: 1,
    missing_maps: 2,
    download_failures: [],
    archive_failures: ["曲包已损坏"],
    directory: "/home/player/export/OPP-lazer-import-fixture",
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><CollectionsPage /></MemoryRouter></QueryClientProvider>);
  await screen.findByRole("button", { name: "打开收藏夹 网易云歌单" });
  await userEvent.click(screen.getByRole("button", { name: "导出给 lazer" }));
  expect(await screen.findByText("选择要导出到 lazer 的收藏夹")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "选择导出目录" }));
  await waitFor(() => expect(desktopApi.exportLazerBundle).toHaveBeenCalledWith(
    "/home/player/export",
    ["f1"],
    true,
    {
      rulesets: ["osu", "taiko", "fruits", "mania"],
      provider: "sayobot",
      includeVideo: false,
      archiveDirectory: "C:\\Users\\Player\\Desktop",
    },
  ));
  expect(await screen.findByText(/OPP-lazer-import-fixture.*1 个曲包解压失败.*2 个难度未找到对应文件/)).toBeInTheDocument();
  client.clear();
});

it("submits one-click Stable export through the unified beatmap download queue", async () => {
  const folder: CollectionFolderSummary = {
    id: "f1", name: "练习集", creator: "op", source: "opp", read_only: false, pending_write: true,
    stable_sync: true, entry_count: 5, missing_count: 2, beatmapset_count: 2, revision: 1,
  };
  vi.mocked(desktopApi.listCollectionSummaries).mockResolvedValue({ folders: [folder], sources: [] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><CollectionsPage /></MemoryRouter></QueryClientProvider>);
  await screen.findByRole("button", { name: "打开收藏夹 练习集" });
  await userEvent.click(screen.getByRole("button", { name: "补齐并写回 Stable" }));
  expect(await screen.findByText("选择要补齐并写回 osu!stable 的收藏夹")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "开始补齐并写回" }));
  await waitFor(() => expect(desktopApi.submitBeatmapDownload).toHaveBeenCalledWith({
    title: "补齐并写回 osu!stable",
    destination: "",
    provider: "sayobot",
    include_video: false,
    overwrite: false,
    target: {
      kind: "collection",
      folder_ids: ["f1"],
      write_back: true,
      rulesets: ["osu", "taiko", "fruits", "mania"],
      delete_archives: true,
      rebuild_osu_db: true,
      launch_stable: true,
    },
  }));
  client.clear();
});
