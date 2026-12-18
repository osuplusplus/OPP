import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Link, MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ModeProvider } from "../../app/ModeContext";
import { desktopApi } from "../../shared/lib/tauri";
import type { OnlineBeatmapSearchResponse, OnlineBeatmapset } from "../../shared/types/osu";
import { PlaylistImportProvider } from "./PlaylistImportContext";
import PlaylistImportPage from "./PlaylistImportPage";
import { usePlaylistImport } from "./usePlaylistImport";

const duplicity: OnlineBeatmapset = {
  id: 1,
  artist: "HyuN feat. Sennzai",
  title: "Duplicity Shade",
  creator: "Mapper",
  status: "ranked",
  favourite_count: 1200,
  preview_url: "https://b.ppy.sh/preview/1.mp3",
  beatmaps: [
    { id: 10, beatmapset_id: 1, difficulty_rating: 5, mode: "osu", status: "ranked", total_length: 200, version: "Insane" },
  ],
};

const multiDifficulty: OnlineBeatmapset = {
  ...duplicity,
  id: 2,
  beatmaps: [
    { id: 20, beatmapset_id: 2, difficulty_rating: 2, mode: "osu", status: "ranked", total_length: 100, version: "Easy" },
    { id: 21, beatmapset_id: 2, difficulty_rating: 5.2, mode: "osu", status: "ranked", total_length: 200, version: "Insane" },
    { id: 22, beatmapset_id: 2, difficulty_rating: 7.8, mode: "osu", status: "ranked", total_length: 200, version: "Extra" },
  ],
};

/** jsdom 不播音频，只记录调用。 */
class FakeAudio {
  static instances: FakeAudio[] = [];
  volume = 1;
  onended: (() => void) | null = null;
  onerror: (() => void) | null = null;
  play = vi.fn(async () => undefined);
  pause = vi.fn();
  constructor(public src: string) {
    FakeAudio.instances.push(this);
  }
}

afterEach(() => {
  // 模式选择持久化在 localStorage，清掉避免泄漏到后续用例（默认应回到全选）。
  window.localStorage.removeItem("opp.import-rulesets");
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function renderPage() {
  // 页面现在自己读收藏夹列表并直接写入，jsdom 里没有 tauri 通道，给个桩。
  vi.spyOn(desktopApi, "listCollectionSummaries").mockResolvedValue({
    folders: [{
      id: "folder-1", name: "我的收藏", creator: "", source: "stable",
      read_only: false, pending_write: false, entry_count: 0, missing_count: 0,
      beatmapset_count: 0, revision: 1,
    }],
    sources: [],
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ModeProvider>
        <MemoryRouter initialEntries={["/playlist-import"]}>
          <PlaylistImportPage />
        </MemoryRouter>
      </ModeProvider>
    </QueryClientProvider>,
  );
}

async function openWithPlaylist(rows: OnlineBeatmapset[]) {
  vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockResolvedValue({ beatmapsets: rows });
  const user = userEvent.setup();
  renderPage();
  await user.click(screen.getByRole("button", { name: "曲目列表" }));
  await user.type(screen.getByLabelText("曲目列表"), "Duplicity Shade - Sennzai / HyuN");
  await user.click(screen.getByRole("button", { name: /解析并匹配/ }));
  return user;
}

describe("PlaylistImportPage", () => {
  it("renders the standard page header so the page tour can anchor on it", () => {
    renderPage();
    expect(screen.getByRole("heading", { level: 1, name: "歌单导入" })).toBeTruthy();
    expect(document.querySelector('[data-page-guide-title="true"]')).not.toBeNull();
    expect(document.querySelector('[data-page-guide-pl-input="true"]')).not.toBeNull();
    expect(document.querySelector('[data-page-guide-pl-results="true"]')).not.toBeNull();
  });

  it("keeps link and text drafts separate and submits a recognized link with Enter", async () => {
    const fetch = vi.spyOn(desktopApi, "fetchMusicPlaylist").mockResolvedValue({
      playlist_id: "12345", name: "公开歌单", cover_url: null, total: 1, unavailable_count: 0,
      tracks: [{ song_id: 1, title: "Duplicity Shade", artist: "Sennzai", album: "", duration_ms: 200_000 }],
    });
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockResolvedValue({ beatmapsets: [duplicity] });
    const user = userEvent.setup();
    renderPage();
    const url = "https://c.y.qq.com/base/fcgi-bin/u?__=example";
    await user.click(screen.getByLabelText("公开歌单链接"));
    await user.paste(`分享歌单\n${url}\n打开 App`);
    expect(screen.getByText("链接来源 · QQ 音乐")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(screen.getByLabelText("曲目列表"), "第一首 - 歌手{Enter}第二首 - 歌手");
    expect(fetch).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "歌单链接" }));
    const linkInput = screen.getByLabelText("公开歌单链接");
    expect(linkInput).toHaveValue(`分享歌单 ${url} 打开 App`);
    await user.type(linkInput, "{Enter}");
    await screen.findByRole("heading", { name: "公开歌单" });
    expect(fetch).toHaveBeenCalledExactlyOnceWith(url);
  });

  it("blocks middle-click autoscroll on the page without affecting left clicks", () => {
    renderPage();
    const page = document.querySelector(".playlist-import-page")!;
    expect(fireEvent.mouseDown(page, { button: 1 })).toBe(false);
    expect(fireEvent.mouseDown(page, { button: 0 })).toBe(true);
  });

  it("disables writing and hints when every import ruleset is deselected", async () => {
    const add = vi.spyOn(desktopApi, "addCollectionEntries").mockResolvedValue(undefined);
    const user = await openWithPlaylist([duplicity]);
    await screen.findByText(/已匹配/);
    expect((screen.getByRole("button", { name: /写入收藏夹/ }) as HTMLButtonElement).disabled).toBe(false);

    // 默认四项全选；逐个取消后写入被禁用并给出提示，而不是静默写入空集合。
    for (const label of ["osu!", "taiko", "catch", "mania"]) {
      await user.click(screen.getByRole("button", { name: label }));
    }
    expect(screen.getByText("请至少选择一种模式")).toBeTruthy();
    expect((screen.getByRole("button", { name: /写入收藏夹/ }) as HTMLButtonElement).disabled).toBe(true);
    await user.click(screen.getByRole("button", { name: /写入收藏夹/ }));
    expect(add).not.toHaveBeenCalled();

    // 恢复「osu!」后写入恢复可用（测试歌单是 osu 难度；localStorage 存 Ruleset 值）。
    await user.click(screen.getByRole("button", { name: "osu!" }));
    expect((screen.getByRole("button", { name: /写入收藏夹/ }) as HTMLButtonElement).disabled).toBe(false);
    expect(JSON.parse(window.localStorage.getItem("opp.import-rulesets") ?? "[]")).toEqual(["osu"]);
  });

  it("writes the confirmed difficulties straight into the chosen collection", async () => {
    const add = vi.spyOn(desktopApi, "addCollectionEntries").mockResolvedValue(undefined);
    const user = await openWithPlaylist([duplicity]);

    expect(await screen.findByText(/已匹配/)).toBeTruthy();

    await user.click(screen.getByRole("button", { name: /写入收藏夹/ }));

    // 不再弹二次确认：点一次就直接落库。
    expect(add).toHaveBeenCalledTimes(1);
    const [folderId, candidates] = add.mock.calls[0];
    expect(folderId).toBe("folder-1");
    expect(candidates).toHaveLength(1);
    expect(candidates[0]).toMatchObject({ beatmapset_id: 1, beatmap_id: 10, difficulty_name: "Insane" });
  });

  it("creates a new collection when a name is typed instead of picking one", async () => {
    const create = vi.spyOn(desktopApi, "createCollection").mockResolvedValue({ id: "new-1" } as never);
    const add = vi.spyOn(desktopApi, "addCollectionEntries").mockResolvedValue(undefined);
    const user = await openWithPlaylist([duplicity]);
    await screen.findByText(/已匹配/);

    await user.selectOptions(screen.getByRole("combobox", { name: /目标收藏夹/ }), "");
    await user.type(screen.getByLabelText("新收藏夹名称"), "想练的流图");
    await user.click(screen.getByRole("button", { name: /写入收藏夹/ }));

    expect(create).toHaveBeenCalledWith("想练的流图", "");
    expect(add).toHaveBeenCalledWith("new-1", expect.any(Array));
  });

  it("retries a failed add using the newly created collection ID", async () => {
    const create = vi.spyOn(desktopApi, "createCollection").mockResolvedValue({ id: "new-1" } as never);
    const add = vi.spyOn(desktopApi, "addCollectionEntries")
      .mockRejectedValueOnce(new Error("写入中断")).mockResolvedValueOnce(undefined);
    const user = await openWithPlaylist([duplicity]);
    await screen.findByText(/已匹配/);

    await user.selectOptions(screen.getByRole("combobox", { name: /目标收藏夹/ }), "");
    await user.type(screen.getByLabelText("新收藏夹名称"), "新收藏");
    await user.click(screen.getByRole("button", { name: "写入收藏夹" }));
    expect(await screen.findByText(/重试会使用同一个收藏夹/)).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: /目标收藏夹/ })).toHaveValue("new-1");
    await user.click(screen.getByRole("button", { name: "重试写入" }));
    expect(create).toHaveBeenCalledTimes(1);
    expect(add.mock.calls.map(([folder]) => folder)).toEqual(["new-1", "new-1"]);
  });

  it("keeps the review results when the user leaves and returns", async () => {
    // 生产环境的状态由路由外层的 PlaylistImportProvider 持有：
    // 中途切页不丢匹配结果，回来接着复核（E2E 实测暴露过的痛点）。
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockResolvedValue({ beatmapsets: [duplicity] });
    vi.spyOn(desktopApi, "listCollectionSummaries").mockResolvedValue({
      folders: [{
        id: "folder-1", name: "我的收藏", creator: "", source: "stable",
        read_only: false, pending_write: false, entry_count: 0, missing_count: 0,
        beatmapset_count: 0, revision: 1,
      }],
      sources: [],
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={client}>
        <ModeProvider>
          <PlaylistImportProvider>
            <MemoryRouter initialEntries={["/playlist-import"]}>
              <Link to="/other">离开</Link>
              <Link to="/playlist-import">回来</Link>
              <Routes>
                <Route path="/playlist-import" element={<PlaylistImportPage />} />
                <Route path="/other" element={<div>其他页面</div>} />
              </Routes>
            </MemoryRouter>
          </PlaylistImportProvider>
        </ModeProvider>
      </QueryClientProvider>,
    );
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(screen.getByLabelText("曲目列表"), "Duplicity Shade - Sennzai / HyuN");
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));
    expect(await screen.findByText(/已匹配/)).toBeTruthy();

    await user.click(screen.getByRole("link", { name: "离开" }));
    expect(screen.getByText("其他页面")).toBeTruthy();

    await user.click(screen.getByRole("link", { name: "回来" }));
    // 匹配结果与输入原样保留，不需要重新解析。
    expect(screen.getByText(/已匹配/)).toBeTruthy();
    expect(screen.getAllByText(/粘贴的曲目列表/).length).toBeGreaterThan(0);
  });

  it("keeps the write button disabled until matching finishes", async () => {
    // 搜索进行中点「写入收藏夹」会把半成品静默写进收藏夹——按钮必须等匹配结束。
    let resolveSearch!: (value: { beatmapsets: OnlineBeatmapset[] }) => void;
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockReturnValue(
      new Promise((resolve) => { resolveSearch = resolve; }),
    );
    const user = userEvent.setup();
    renderPage();
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(screen.getByLabelText("曲目列表"), "Duplicity Shade - Sennzai / HyuN");
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));

    const busyButton = await screen.findByRole("button", { name: "写入收藏夹" }) as HTMLButtonElement;
    expect(busyButton.disabled).toBe(true);

    resolveSearch({ beatmapsets: [duplicity] });
    expect(await screen.findByText(/已匹配/)).toBeTruthy();
    const ready = screen.getByRole("button", { name: /写入收藏夹/ }) as HTMLButtonElement;
    expect(ready.disabled).toBe(false);
  });

  it("navigates to the collections page after writing", async () => {
    function LocationProbe() {
      const location = useLocation();
      return <span data-testid="location">{location.pathname}</span>;
    }
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockResolvedValue({ beatmapsets: [duplicity] });
    vi.spyOn(desktopApi, "addCollectionEntries").mockResolvedValue(undefined);
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.spyOn(desktopApi, "listCollectionSummaries").mockResolvedValue({
      folders: [{
        id: "folder-1", name: "我的收藏", creator: "", source: "stable",
        read_only: false, pending_write: false, entry_count: 0, missing_count: 0,
        beatmapset_count: 0, revision: 1,
      }],
      sources: [],
    });
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={client}>
        <ModeProvider>
          <MemoryRouter initialEntries={["/playlist-import"]}>
            <span data-testid="location-holder" /><LocationProbe />
            <PlaylistImportPage />
          </MemoryRouter>
        </ModeProvider>
      </QueryClientProvider>,
    );
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(screen.getByLabelText("曲目列表"), "Duplicity Shade - Sennzai / HyuN");
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));
    await screen.findByText(/已匹配/);
    await user.click(screen.getByRole("button", { name: /写入收藏夹/ }));

    await waitFor(() => expect(screen.getByTestId("location").textContent).toBe("/collections"));
  });

  it("filters the review list down to a single kind of result", async () => {
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockImplementation(async (query) => ({
      beatmapsets: query.title === "Duplicity Shade" ? [duplicity] : [],
    }));
    const user = userEvent.setup();
    renderPage();
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(
      screen.getByLabelText("曲目列表"),
      "Duplicity Shade - Sennzai\nzzz unknown - nobody",
    );
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));

    await waitFor(() => expect(screen.queryAllByText("zzz unknown")).toHaveLength(1));
    expect(screen.queryAllByText("Duplicity Shade").length).toBeGreaterThan(0);

    await user.click(screen.getByRole("button", { name: /未找到/ }));
    expect(screen.queryAllByText("zzz unknown")).toHaveLength(1);
    expect(screen.queryAllByText("Duplicity Shade")).toHaveLength(0);

    await user.click(screen.getByRole("button", { name: /已选/ }));
    expect(screen.queryAllByText("Duplicity Shade").length).toBeGreaterThan(0);
    expect(screen.queryAllByText("zzz unknown")).toHaveLength(0);
  });

  it("previews the selected beatmap and marks the row as playing", async () => {
    FakeAudio.instances = [];
    vi.stubGlobal("Audio", FakeAudio);
    const user = await openWithPlaylist([duplicity]);

    await screen.findByText(/已匹配/);
    await user.click(screen.getByRole("button", { name: /^试听 Duplicity Shade/ }));

    expect(FakeAudio.instances).toHaveLength(1);
    expect(FakeAudio.instances[0].src).toBe("https://b.ppy.sh/preview/1.mp3");
    expect(await screen.findByRole("button", { name: /^暂停试听 Duplicity Shade/ })).toBeTruthy();
  });

  it("stops hammering the api after consecutive failures", async () => {
    const search = vi
      .spyOn(desktopApi, "searchOnlineBeatmapsets")
      .mockRejectedValue(new Error("connect timeout"));
    const user = userEvent.setup();
    renderPage();
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(
      screen.getByLabelText("曲目列表"),
      ["a - one", "b - two", "c - three", "d - four", "e - five", "f - six"].join("\n"),
    );
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));

    // 6 行 × 最多 3 级降级 = 18 次上限；熔断生效后应远少于这个数。
    await waitFor(() => expect(screen.getByText(/连续 5 次请求失败/)).toBeTruthy());
    expect(search.mock.calls.length).toBeLessThan(18);
  });

  it("offers to resume once the network recovers", async () => {
    let calls = 0;
    const search = vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockImplementation(async () => {
      calls += 1;
      if (calls <= 5) throw new Error("connect timeout");
      return { beatmapsets: [duplicity] };
    });
    const user = userEvent.setup();
    renderPage();
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(
      screen.getByLabelText("曲目列表"),
      ["a - one", "b - two", "c - three", "d - four", "e - five", "f - six"].join("\n"),
    );
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));

    await waitFor(() => expect(screen.getByText(/连续 5 次请求失败/)).toBeTruthy());
    const resume = screen.getByRole("button", { name: /继续匹配/ }) as HTMLButtonElement;
    expect(resume.disabled).toBe(false);

    // 继续时只补没出结果的行，不该把整张歌单从头再搜一遍。
    const before = search.mock.calls.length;
    await user.click(resume);
    await waitFor(() => expect(search.mock.calls.length).toBeGreaterThan(before));
    // 恢复后提示清掉，按钮也随剩余行归零而消失。
    await waitFor(() => expect(screen.queryByText(/连续 5 次请求失败/)).toBeNull());
    expect(screen.queryByRole("button", { name: /继续匹配/ })).toBeNull();
  });

  it("pauses on repeated rate limiting and shows the cooldown", async () => {
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockRejectedValue(
      new Error("429 Too Many Requests"),
    );
    const user = userEvent.setup();
    renderPage();
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(
      screen.getByLabelText("曲目列表"),
      ["a - one", "b - two", "c - three"].join("\n"),
    );
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));

    // 单次 429 不中断，连着 3 次才判定额度用尽。
    await waitFor(() => expect(screen.getByText(/连续 3 次返回/)).toBeTruthy());
    const cooldown = screen.getByRole("button", { name: /限流等待/ }) as HTMLButtonElement;
    expect(cooldown.disabled).toBe(true);
  });

  it("offers all difficulties by default and a star range on demand", async () => {
    const user = await openWithPlaylist([multiDifficulty]);
    await screen.findByText(/已匹配/);

    expect(screen.getByText("3 条可写入收藏夹")).toBeInTheDocument();

    await user.click(screen.getByRole("radio", { name: "仅星级范围" }));
    await user.click(screen.getByRole("button", { name: "4–6★" }));

    expect(screen.getByText("1 条可写入收藏夹")).toBeInTheDocument();
    expect(screen.getByText("2 个被星级条件排除")).toBeInTheDocument();
  });

  it("accepts two-decimal star values the way osu displays them", async () => {
    const user = await openWithPlaylist([multiDifficulty]);
    await screen.findByText(/已匹配/);
    await user.click(screen.getByRole("radio", { name: "仅星级范围" }));

    const min = screen.getByLabelText("最低星级") as HTMLInputElement;
    // 未改动时按 osu 的两位小数回显。
    expect(min.value).toBe("0.00");

    await user.clear(min);
    await user.type(min, "5.23");
    // 小数点必须能正常输入——受控 number 输入框做不到这一点。
    expect(min.value).toBe("5.23");
  });

  it("pushes the other bound instead of swapping when the range collapses", async () => {
    const user = await openWithPlaylist([multiDifficulty]);
    await screen.findByText(/已匹配/);
    await user.click(screen.getByRole("radio", { name: "仅星级范围" }));

    const min = screen.getByLabelText("最低星级") as HTMLInputElement;
    const max = screen.getByLabelText("最高星级") as HTMLInputElement;

    await user.clear(max);
    await user.type(max, "5");
    expect(min.value).toBe("0.00");

    // 最低被抬到 5 以上时，最高跟着走——交换会让滑块跳到另一头。
    await user.clear(min);
    await user.type(min, "8");
    expect(max.value).toBe("8.00");
  });

  it("switches back to all difficulties through the preset chip", async () => {
    const user = await openWithPlaylist([multiDifficulty]);
    await screen.findByText(/已匹配/);
    await user.click(screen.getByRole("radio", { name: "仅星级范围" }));
    await user.click(screen.getByRole("button", { name: "4–6★" }));

    const all = screen.getByRole("radio", { name: "全部难度" }) as HTMLInputElement;
    expect(all.checked).toBe(false);

    await user.click(screen.getByRole("button", { name: "全部" }));
    expect(all.checked).toBe(true);
  });

  it("keeps unmatched songs out of the collection but still tells the user", async () => {
    const add = vi.spyOn(desktopApi, "addCollectionEntries").mockResolvedValue(undefined);
    const user = await openWithPlaylist([]);

    expect(await screen.findByText(/需要确认/)).toBeTruthy();
    const submit = screen.getByRole("button", { name: /写入收藏夹/ }) as HTMLButtonElement;
    expect(submit.disabled).toBe(true);
    await user.click(submit);
    expect(add).not.toHaveBeenCalled();
  });

  it("hides duplicate playlist title in meta when input is collapsed (P3)", async () => {
    const fetch = vi.spyOn(desktopApi, "fetchMusicPlaylist").mockResolvedValue({
      playlist_id: "17694522788",
      name: "超时空辉夜姬 OST",
      cover_url: null,
      total: 1,
      unavailable_count: 0,
      tracks: [{ song_id: 1, title: "Duplicity Shade", artist: "Sennzai", album: "", duration_ms: 200_000 }],
    });
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockResolvedValue({ beatmapsets: [duplicity] });
    const user = userEvent.setup();
    renderPage();
    await user.type(screen.getByLabelText("公开歌单链接"), "https://music.163.com/playlist?id=17694522788");
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));
    await screen.findByText(/已匹配/);
    expect(fetch).toHaveBeenCalledWith("https://music.163.com/playlist?id=17694522788");

    // 折叠态下歌单名只出现在顶部折叠摘要中，不再与下方 .pl-meta 重复显示。
    expect(screen.getAllByText(/超时空辉夜姬 OST/)).toHaveLength(1);
  });

  it("lets users confirm a candidate with the keyboard and restores focus to its row", async () => {
    const looseCandidate: OnlineBeatmapset = {
      ...duplicity,
      id: 99,
      title: "Completely Unrelated Song",
      artist: "Someone Else",
    };
    const user = await openWithPlaylist([looseCandidate]);
    await screen.findByText(/有候选但分数不足/);

    const picker = screen.getByRole("button", { name: /选择谱面 · Duplicity Shade/ });
    await user.click(picker);
    await user.keyboard("{Escape}");
    await waitFor(() => expect(picker).toHaveFocus());
    await user.keyboard("{Enter}");
    const candidate = screen.getByRole("radio", { name: /Completely Unrelated Song/ });
    await user.click(candidate);
    await user.click(screen.getByRole("button", { name: "应用选择" }));
    expect(await screen.findByText("手动选择")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: /更换谱面 · Duplicity Shade/ })).toHaveFocus());
  });

  it("prefills new collection name with the fetched playlist title and passes auto-download state when checked", async () => {
    function LocationProbe() {
      const location = useLocation();
      return (
        <span data-testid="location-state">
          {location.pathname}:{JSON.stringify(location.state ?? null)}
        </span>
      );
    }
    const fetch = vi.spyOn(desktopApi, "fetchMusicPlaylist").mockResolvedValue({
      playlist_id: "3805603854",
      name: "OWC Tiebreaker 合集",
      cover_url: null,
      total: 1,
      unavailable_count: 0,
      tracks: [{ song_id: 1, title: "Duplicity Shade", artist: "Sennzai", album: "", duration_ms: 200_000 }],
    });
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockResolvedValue({ beatmapsets: [duplicity] });
    const create = vi.spyOn(desktopApi, "createCollection").mockResolvedValue({ id: "pl-new" } as never);
    const add = vi.spyOn(desktopApi, "addCollectionEntries").mockResolvedValue(undefined);
    vi.spyOn(desktopApi, "listCollectionSummaries").mockResolvedValue({ folders: [], sources: [] });

    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={client}>
        <ModeProvider>
          <MemoryRouter initialEntries={["/playlist-import"]}>
            <LocationProbe />
            <PlaylistImportPage />
          </MemoryRouter>
        </ModeProvider>
      </QueryClientProvider>,
    );

    await user.type(screen.getByLabelText("公开歌单链接"), "分享歌单 https://y.qq.com/n/ryqq/playlist/3805603854");
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));
    await screen.findByText(/已匹配/);
    expect(fetch).toHaveBeenCalledWith("https://y.qq.com/n/ryqq/playlist/3805603854");

    // 没有可写收藏夹时自动切到新建收藏夹，输入框直接带出歌单原名。
    const nameInput = screen.getByLabelText("新收藏夹名称") as HTMLInputElement;
    expect(nameInput.value).toBe("OWC Tiebreaker 合集");

    await user.click(screen.getByRole("checkbox", { name: /写入后立即补齐谱面/ }));
    await user.click(screen.getByRole("button", { name: /写入收藏夹/ }));

    expect(create).toHaveBeenCalledWith("OWC Tiebreaker 合集", "");
    expect(add).toHaveBeenCalledWith("pl-new", expect.any(Array));
    await waitFor(() =>
      expect(screen.getByTestId("location-state").textContent).toBe('/collections:{"autoDownloadFolderId":"pl-new"}'),
    );
  });

  it("displays a source error without searching for the playlist URL", async () => {
    const url = "https://music.apple.com/cn/playlist/pl.u-private";
    const fetch = vi.spyOn(desktopApi, "fetchMusicPlaylist").mockRejectedValue({
      code: "PLAYLIST_UNAVAILABLE",
      message: "Apple Music 歌单不可访问，可能是私密歌单",
    });
    const search = vi.spyOn(desktopApi, "searchOnlineBeatmapsets");
    const user = userEvent.setup();
    renderPage();

    await user.type(screen.getByLabelText("公开歌单链接"), url);
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));

    expect(await screen.findByText(/可能是私密歌单/)).toBeTruthy();
    expect(fetch).toHaveBeenCalledWith(url);
    expect(search).not.toHaveBeenCalled();
  });

  it("defaults to Ranked + Loved, allows switching status scope, caches duplicate queries, and retries transient 429", async () => {
    let calls = 0;
    const search = vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockImplementation(async () => {
      calls += 1;
      if (calls === 1) throw new Error("429 Too Many Requests");
      return { beatmapsets: [{ ...duplicity, status: "loved" }] };
    });
    const user = userEvent.setup();
    renderPage();

    // 默认选中 Ranked + Loved，宽松关键词兜底默认关闭。
    await user.click(screen.getByText("匹配设置"));
    expect(screen.getByRole("combobox", { name: "谱面状态" })).toHaveValue("leaderboard");
    expect((screen.getByRole("checkbox", { name: /宽松关键词兜底/ }) as HTMLInputElement).checked).toBe(false);

    // 粘贴两行完全相同的歌，验证单次 429 退避重试当前级且第二行直接命中会话缓存不再重复请求。
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(
      screen.getByLabelText("曲目列表"),
      "Duplicity Shade - Sennzai\nDuplicity Shade - Sennzai",
    );
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));

    await waitFor(() => expect(screen.getAllByText(/已匹配/)).toHaveLength(2));
    // 第 1 次 429 + 第 2 次重试成功，第二行复用缓存 -> 总调用次数应为 2。
    expect(search).toHaveBeenCalledTimes(2);
    expect(search).toHaveBeenCalledWith(expect.objectContaining({
      status: "leaderboard",
      ruleset: null,
    }));
  });

  it("renders lazy osu! covers on matched rows and candidates, with stable placeholder on error or unmatched", async () => {
    const withCover: OnlineBeatmapset = {
      ...duplicity,
      id: 1616036,
      covers: { card: "https://assets.ppy.sh/beatmaps/1616036/covers/card.jpg" },
    };
    const altCandidate: OnlineBeatmapset = {
      ...duplicity,
      id: 1859500,
      title: "Duplicity Shade (TV Size)",
      covers: { list: "https://assets.ppy.sh/beatmaps/1859500/covers/list.jpg" },
    };
    vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockImplementation(async (query) => ({
      beatmapsets: query.title === "Duplicity Shade" ? [withCover, altCandidate] : [],
    }));
    const user = userEvent.setup();
    renderPage();
    await user.click(screen.getByRole("button", { name: "曲目列表" }));
    await user.type(
      screen.getByLabelText("曲目列表"),
      "Duplicity Shade - Sennzai\nUnmatched Song - Nobody",
    );
    await user.click(screen.getByRole("button", { name: /解析并匹配/ }));

    await screen.findByText(/已匹配/);
    const rowImgs = document.querySelectorAll(".pl-rows .pl-cover img");
    expect(rowImgs).toHaveLength(1);
    expect(rowImgs[0]).toHaveAttribute("src", "https://assets.ppy.sh/beatmaps/1616036/covers/card.jpg");
    expect(rowImgs[0]).toHaveAttribute("loading", "lazy");

    // 坏图触发 onError 后回退为稳定占位，不残留破损 img。
    fireEvent.error(rowImgs[0]);
    expect(document.querySelectorAll(".pl-rows .pl-cover img")).toHaveLength(0);
    expect(document.querySelectorAll(".pl-rows .pl-cover")).toHaveLength(2);

    // 候选弹窗中每张候选谱面也展示各自真实封面。
    await user.click(screen.getByRole("button", { name: /更换谱面 · Duplicity Shade/ }));
    const candidateImgs = document.querySelectorAll(".pl-candidates .pl-cover img");
    expect(candidateImgs).toHaveLength(2);
    expect(candidateImgs[0]).toHaveAttribute("src", "https://assets.ppy.sh/beatmaps/1616036/covers/card.jpg");
    expect(candidateImgs[1]).toHaveAttribute("src", "https://assets.ppy.sh/beatmaps/1859500/covers/list.jpg");
  });
});

it("ignores late rate-limit responses after starting a new playlist", async () => {
  const rejectOld: ((error: Error) => void)[] = [];
  const search = vi.spyOn(desktopApi, "searchOnlineBeatmapsets").mockImplementation(() => {
    if (rejectOld.length === 3) return Promise.resolve({ beatmapsets: [duplicity] });
    return new Promise<OnlineBeatmapSearchResponse>((_, reject) => { rejectOld.push(reject); });
  });
  const { result } = renderHook(() => usePlaylistImport("osu"));
  act(() => {
    void result.current.start("Obsidian Dawn - First Artist\nVelvet Horizon - Second Artist\nMarble Garden - Third Artist");
  });
  await waitFor(() => expect(search).toHaveBeenCalledTimes(3));
  await act(async () => {
    result.current.cancel();
    const fresh = result.current.start("Duplicity Shade - HyuN feat. Sennzai");
    for (const reject of rejectOld) reject(new Error("HTTP 429"));
    await fresh;
  });
  expect(result.current.stopReason).toBeNull();
  expect(result.current.rows[0]?.selected?.beatmapset.id).toBe(duplicity.id);
});
