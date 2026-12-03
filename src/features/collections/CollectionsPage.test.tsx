import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { expect, it, vi } from "vitest";
import { desktopApi } from "../../shared/lib/tauri";
import type { CollectionFolderSummary, CollectionRefreshPreview } from "../../shared/types/osu";
import { CollectionsPage } from "./CollectionsPage";

vi.mock("../../shared/lib/tauri", async (original) => {
  const real = await original<typeof import("../../shared/lib/tauri")>();
  return { ...real, desktopApi: { ...real.desktopApi,
    listCollectionSummaries: vi.fn().mockResolvedValue({ folders: [], sources: [] }),
    previewCollectionRefresh: vi.fn().mockRejectedValue({ code: "COLLECTION_SOURCE_UNAVAILABLE", message: "未配置 osu!lazer 数据目录" }),
    refreshCollectionSummaries: vi.fn().mockResolvedValue({ folders: [], sources: [] }),
    onBeatmapDownloadProgress: vi.fn().mockResolvedValue(() => undefined),
  } };
});

it("reads the explicitly selected lazer source and exposes source errors", async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><MemoryRouter><CollectionsPage /></MemoryRouter></QueryClientProvider>);
  await screen.findByText("还没有收藏夹");
  await userEvent.click(screen.getByRole("button", { name: "读取 lazer" }));
  expect(desktopApi.previewCollectionRefresh).toHaveBeenCalledWith("lazer");
  expect(await screen.findByText("未配置 osu!lazer 数据目录")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "补齐并写回 Stable" })).toBeInTheDocument();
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
