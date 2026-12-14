import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { BeatmapDownloadJob, BeatmapDownloadJobRequest } from "../../shared/types/osu";
import { dismissDownloadConfirmations, requestBeatmapDownload } from "./api";
import { DownloadCenter } from "./DownloadCenter";
import { DownloadDialogHost } from "./DownloadDialog";

const api = vi.hoisted(() => ({
  getBeatmapDownloadDefaultDirectory: vi.fn(),
  chooseBeatmapDownloadDirectory: vi.fn(),
  submitBeatmapDownload: vi.fn(),
  getBeatmapDownloadJobs: vi.fn(),
  onBeatmapDownloadJob: vi.fn(),
  prepareBeatmapDownloadRetry: vi.fn(),
  cancelBeatmapDownloadJob: vi.fn(),
  openDownloadedPath: vi.fn(),
  openExternal: vi.fn(),
  openBeatmapFiles: vi.fn(),
}));
vi.mock("../../shared/lib/tauri", () => ({ desktopApi: api }));

const map = { beatmapset_id: 73, artist: "Artist", title: "Song" };

function job(id: number, overrides: Partial<BeatmapDownloadJob> = {}): BeatmapDownloadJob {
  return {
    id, sequence: 1, title: `任务 ${id}`, phase: "queued", cancelling: false, collection: false,
    progress: { phase: "started", total: 3, processed: 0, completed: 0, skipped: 0, failed: 0, current_beatmapset_id: null, current_title: null, message: null },
    rate: null, provider: "sayobot", destination: "/downloads", client: null, message: null,
    result: null, imported: 0, import_errors: [], error: null, written_folders: null, write_deferred: false,
    ...overrides,
  };
}

function mount() {
  const client = new QueryClient();
  render(<QueryClientProvider client={client}><DownloadCenter /><DownloadDialogHost defaultClient="stable" /></QueryClientProvider>);
}

beforeEach(() => {
  dismissDownloadConfirmations();
  vi.resetAllMocks();
  api.getBeatmapDownloadDefaultDirectory.mockResolvedValue("/downloads");
  api.getBeatmapDownloadJobs.mockResolvedValue([]);
  api.onBeatmapDownloadJob.mockResolvedValue(() => undefined);
  api.openExternal.mockResolvedValue(undefined);
});

it("opens confirmation before submitting and passes the chosen directory, fallback source, and client", async () => {
  const user = userEvent.setup();
  mount();
  const queued = job(100);
  api.submitBeatmapDownload.mockResolvedValue(queued);
  api.chooseBeatmapDownloadDirectory.mockResolvedValue("/chosen");
  let result!: Promise<BeatmapDownloadJob | null>;
  act(() => { result = requestBeatmapDownload({ title: map.title, items: [map] }); });
  const dialog = within(await screen.findByRole("dialog", { name: "下载谱面" }));
  expect(api.submitBeatmapDownload).not.toHaveBeenCalled();
  await user.click(dialog.getByRole("button", { name: "选择目录" }));
  await user.selectOptions(dialog.getByRole("combobox", { name: "首选下载源" }), "nekoha");
  await user.selectOptions(dialog.getByRole("combobox", { name: "下载后" }), "lazer");
  await user.click(dialog.getByRole("checkbox", { name: "包含视频" }));
  await user.click(dialog.getByRole("button", { name: "确认下载" }));
  await expect(result).resolves.toBe(queued);
  expect(api.submitBeatmapDownload).toHaveBeenCalledExactlyOnceWith({
    title: map.title, destination: "/chosen", provider: "nekoha", include_video: false, overwrite: false,
    target: { kind: "beatmapsets", items: [map], client: "lazer" },
  });
});

it("opens selected beatmapsets on the official site without enqueuing a mirror job", async () => {
  const user = userEvent.setup();
  mount();
  const other = { ...map, beatmapset_id: 74, title: "Another song" };
  act(() => { void requestBeatmapDownload({ title: "选中谱面", items: [map, other] }); });
  const dialog = within(await screen.findByRole("dialog", { name: "下载谱面" }));
  const select = dialog.getByRole("combobox", { name: "首选下载源" });
  await dialog.findByRole("option", { name: "osu! 官网（浏览器）" });
  await user.selectOptions(select, "official");
  expect(dialog.queryByRole("button", { name: "选择目录" })).not.toBeInTheDocument();
  await user.click(dialog.getByRole("button", { name: /Another song/ }));
  expect(api.openExternal).toHaveBeenCalledExactlyOnceWith("https://osu.ppy.sh/beatmapsets/74");
  expect(api.submitBeatmapDownload).not.toHaveBeenCalled();
});

it("shows the shared rate, ignores older snapshots and cancels a specific queued task", async () => {
  const user = userEvent.setup();
  const active = job(101, { sequence: 3, phase: "downloading", rate: 1024 * 1024 });
  const pending = job(102);
  let emit!: (update: BeatmapDownloadJob) => void;
  api.getBeatmapDownloadJobs.mockResolvedValue([active, pending]);
  api.onBeatmapDownloadJob.mockImplementation(async (listener) => {
    emit = listener;
    return () => undefined;
  });
  mount();
  await user.click(screen.getByRole("button", { name: "下载中心" }));
  const panel = within(await screen.findByRole("dialog", { name: "下载中心" }));
  expect(await panel.findByText("1.00 MB/s")).toBeInTheDocument();
  act(() => emit({ ...active, sequence: 2, rate: 500 }));
  expect(panel.getByText("1.00 MB/s")).toBeInTheDocument();
  act(() => emit({ ...active, sequence: 4, rate: null }));
  expect(panel.queryByText("1.00 MB/s")).not.toBeInTheDocument();
  const cards = panel.getAllByRole("article");
  await user.click(within(cards.find((card) => card.textContent?.includes(pending.title))!).getByRole("button", { name: "取消任务" }));
  expect(api.cancelBeatmapDownloadJob).toHaveBeenCalledExactlyOnceWith(pending.id);
});

it("reopens the same confirmation with retry options and waits for user approval", async () => {
  const user = userEvent.setup();
  const failed = job(103, { phase: "failed" });
  api.getBeatmapDownloadJobs.mockResolvedValue([failed]);
  api.prepareBeatmapDownloadRetry.mockResolvedValue({
    title: failed.title, destination: "/retry", provider: "catboy", include_video: false, overwrite: false,
    target: { kind: "beatmapsets", items: [map], client: "stable" },
  } satisfies BeatmapDownloadJobRequest);
  mount();
  await user.click(screen.getByRole("button", { name: "下载中心" }));
  const card = (await screen.findByRole("heading", { name: failed.title })).closest("article")!;
  await user.click(within(card).getByRole("button", { name: "重试未完成项" }));
  const dialog = within(await screen.findByRole("dialog", { name: "下载谱面" }));
  await waitFor(() => expect(dialog.getByRole("combobox", { name: "首选下载源" })).toHaveValue("catboy"));
  expect(dialog.getByRole("combobox", { name: "下载后" })).toHaveValue("stable");
  expect(dialog.getByText("/retry")).toBeInTheDocument();
  await user.click(dialog.getByRole("button", { name: "取消" }));
  expect(api.submitBeatmapDownload).not.toHaveBeenCalled();
});
