import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ModeProvider } from "../../app/ModeContext";
import { desktopApi } from "../../shared/lib/tauri";
import type { ManiaPatternView, ManiaSimilarityQueryResponse, ManiaSimilarityRecommendationResponse, SimilarityIndexStatus } from "../../shared/types/osu";
import { settingsQueryKey } from "../settings/api";
import { defaultSimilarityPreferences } from "./defaults";
import { SimilarBeatmapsPage } from "./SimilarBeatmapsPage";
import { resetManiaSimilaritySessionForTests } from "./ManiaSimilarBeatmapsPage";

vi.mock("./SimilarityRadar", () => ({ SimilarityRadar: ({ patternView, patternViewComparison }: { patternView?: ManiaPatternView | null; patternViewComparison?: ManiaPatternView | null }) => <div data-testid="mania-radar" data-pattern={Boolean(patternView)} data-pattern-comparison={Boolean(patternViewComparison)} /> }));

const patternView: ManiaPatternView = {
  category: "Shield", mode_tag: "Mix", coverage: [.52, .31, .12, .66, .48, .09],
  bars: [{ pattern: "Coordination", amount: 158000, relative: .66, specific_types: [["Shield", .092]] }],
  subtypes: [["Shield", .092]], ln_note_ratio: .234, intensity: [6.4, 12.1, 5.2, 18.5], temporal: [.42, .18, .12], duration_seconds: 120, sv_amount: 0,
};

const ready: SimilarityIndexStatus = { ruleset: "mania", state: "ready", directory: "D:/mania", message: "ready", record_count: 100, analyzer_version: 1, normalization_version: 1, algorithm_id: "mania-v1", data_cutoff_at: null, supports_dynamic_weighting: false, records_by_key_count: { 4: 60, 6: 20, 7: 20 } };
const difficulty = { speed: .7, hand_stream: .6, jack: .5, chordjack: .4, technical: .6, stamina: .7, long_note: .2, course: .5 };
const style = { stream: .7, chordstream: .4, jacks: .3, coordination: .5, density: .6, wildcard: .2, chord_rate: .3, large_chord_rate: .1, rotation_rate: .4, anchor_rate: .2, rhythm_entropy: .5, transition_entropy: .5, ln_note_ratio: .1, hold_occupancy: .1, hybrid_row_ratio: .1, peak_to_sustain_gap: .3 };
const base = { bpm: 180, length_seconds: 120, active_length_seconds: 110, note_count: 800, row_count: 650, avg_nps: 7, peak_nps: 12, break_density: .1, sv_change_rate: 0 };
const target = { ruleset: "mania" as const, beatmap_id: 3001, beatmapset_id: 700, artist: "Reference", title: "Key Target", version: "4K Another", creator: "Mapper", online_url: "https://osu.ppy.sh/beatmaps/3001", pattern_view: null, key_count: 4 as const, family: "rc" as const, pattern: "stream" as const, difficulty, style, base, difficulty_percentile: .78, difficulty_band: 7, game_mod: "NM" as const };
const result = (id: number, keyCount: 4 | 6 | 7, title: string, bpm = 180) => ({ ...target, beatmap_id: id, beatmapset_id: id + 100, title, version: `${keyCount}K Another`, key_count: keyCount, base: { ...base, bpm }, final_distance: .054, distance_components: { skill: .04, pattern: .06, structure: .08, difficulty: .03, context: .05 } });
const response: ManiaSimilarityQueryResponse = { ruleset: "mania", target: { ...target, source: "index", analyzer_version: 1, normalization_version: 1 }, results: [result(3101, 4, "Stream One"), result(3102, 4, "Stream Two", 220)] };
const recommendation: ManiaSimilarityRecommendationResponse = { ruleset: "mania", kind: "recent", seed_count: 10, skipped_seed_count: 0, groups: [
  { key_count: 4, seed_count: 5, results: [result(3201, 4, "4K One"), result(3202, 4, "4K Two")].map((item) => ({ ...item, recommended_by: target })) },
  { key_count: 6, seed_count: 5, results: [{ ...result(3301, 6, "6K One"), recommended_by: { ...target, key_count: 6 as const } }] },
  { key_count: 7, seed_count: 0, results: [] },
] };

function renderPage() {
  localStorage.setItem("opp.global-ruleset", "mania");
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  client.setQueryData(settingsQueryKey, { similarity_preferences: defaultSimilarityPreferences, preview_volume: 65, default_beatmap_download_provider: "hinai", include_video_in_beatmap_downloads: true, beatmap_download_directory: "D:/downloads" });
  return render(<QueryClientProvider client={client}><ModeProvider><MemoryRouter initialEntries={["/online/similar"]}><SimilarBeatmapsPage /></MemoryRouter></ModeProvider></QueryClientProvider>);
}

afterEach(() => { vi.restoreAllMocks(); localStorage.clear(); resetManiaSimilaritySessionForTests(); });

describe("mania similarity workspace", () => {
  it("offers the Mania archive, a manual fallback and the matching directory example", async () => {
    vi.spyOn(desktopApi, "getSimilarityIndexStatus").mockResolvedValue({ ...ready, state: "unconfigured", directory: null });
    const open = vi.spyOn(desktopApi, "openExternal").mockRejectedValueOnce(new Error("No browser")).mockResolvedValue(undefined);
    renderPage();

    fireEvent.click(await screen.findByRole("button", { name: "下载数据集" }));
    const url = "https://github.com/osuplusplus/osu-difficulty-lab/releases/download/v0.3.0/osu-mania-dataset-1.0.zip";
    expect(open).toHaveBeenCalledWith(url);
    expect(await screen.findByRole("alert")).toHaveTextContent(url);
    expect(screen.getByRole("figure")).toHaveTextContent("mania-metadata.sqlite");
    fireEvent.click(screen.getByRole("button", { name: "GitHub 发布页" }));
    expect(open).toHaveBeenLastCalledWith("https://github.com/osuplusplus/osu-difficulty-lab/releases/tag/v0.3.0");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it.each(["更换目录", "重新校验"])("refreshes both recommendation stages after %s", async (action) => {
    const user = userEvent.setup();
    const directory = action === "更换目录" ? "D:/mania-1.0" : ready.directory;
    vi.spyOn(desktopApi, "getSimilarityIndexStatus").mockResolvedValue(ready);
    vi.spyOn(desktopApi, "chooseDirectory").mockResolvedValue(directory);
    const configure = vi.spyOn(desktopApi, "configureSimilarityIndex").mockResolvedValue({ ...ready, directory });
    const recommend = vi.spyOn(desktopApi, "recommendSimilarBeatmaps").mockResolvedValue(recommendation);
    renderPage();
    const button = { name: /根据最近游玩推荐/ };
    await user.click(await screen.findByRole("checkbox", { name: "过滤今日已推荐" }));
    for (let i = 0; i < 2; i++) {
      await user.click(screen.getByRole("button", button));
      await screen.findByText("4K One");
      await user.click(screen.getByRole("button", { name: "返回搜索首页" }));
    }
    expect(recommend).toHaveBeenCalledTimes(2);
    recommend.mockResolvedValue({
      ...recommendation,
      groups: [{ key_count: 4, seed_count: 1, results: [{ ...result(4101, 4, "New index"), recommended_by: target }] }],
    });
    await user.click(screen.getByRole("button", { name: action }));
    await waitFor(() => expect(configure).toHaveBeenCalledWith("mania", directory));
    await waitFor(() => expect(screen.getByRole("button", button)).toBeEnabled());
    await user.click(screen.getByRole("button", button));
    await waitFor(() => expect(recommend).toHaveBeenCalledTimes(4));
    expect(recommend.mock.calls.slice(2)).toEqual(recommend.mock.calls.slice(0, 2));
    expect(await screen.findByText("New index")).toBeInTheDocument();
    expect(screen.queryByText("4K One")).not.toBeInTheDocument();
  });

  it.each([[true, true], [true, false], [false, true], [false, false]])("preserves each available MMA pattern independently (reference=%s, candidate=%s)", async (hasSource, hasCandidate) => {
    const user = userEvent.setup();
    vi.spyOn(desktopApi, "getSimilarityIndexStatus").mockResolvedValue(ready);
    vi.spyOn(desktopApi, "querySimilarBeatmaps").mockResolvedValue({
      ...response,
      target: { ...response.target, pattern_view: hasSource ? patternView : null },
      results: response.results.map((item) => ({ ...item, pattern_view: hasCandidate ? { ...patternView, category: "Jumpstream", mode_tag: "RC", ln_note_ratio: .05 } : null })),
    });
    renderPage();
    await user.type(await screen.findByLabelText("搜索本地谱面、Beatmap ID 或链接"), "3001");
    await user.click(screen.getByRole("button", { name: "查询相似" }));
    await screen.findByText("Stream One");
    expect(screen.getByTestId("mania-radar")).toHaveAttribute("data-pattern", String(hasSource));
    expect(screen.getByTestId("mania-radar")).toHaveAttribute("data-pattern-comparison", String(hasCandidate));
    if (hasSource) {
      const panel = within(screen.getByRole("region", { name: "参考谱面键型" }));
      expect(panel.getByText("Mix")).toBeInTheDocument();
      expect(panel.getByText("Shield")).toBeInTheDocument();
      expect(panel.getByText("RC 76.6%")).toBeInTheDocument();
    } else expect(screen.queryByRole("region", { name: "参考谱面键型" })).not.toBeInTheDocument();
    if (hasCandidate) {
      const panel = within(screen.getByRole("region", { name: "候选谱面键型" }));
      expect(panel.getByText("RC")).toBeInTheDocument();
      expect(panel.getByText("Jumpstream")).toBeInTheDocument();
      expect(panel.getByText("LN 5.0%")).toBeInTheDocument();
    } else expect(screen.queryByRole("region", { name: "候选谱面键型" })).not.toBeInTheDocument();
  });

  it("keeps source-free results browsable and in history without sending synthetic IDs online", async () => {
    const user = userEvent.setup();
    vi.spyOn(desktopApi, "getSimilarityIndexStatus").mockResolvedValue(ready);
    const localSource = { ...target, beatmap_id: 2 ** 48, beatmapset_id: 900001, online_url: "" };
    const localRecommendation: ManiaSimilarityRecommendationResponse = {
      ...recommendation,
      groups: [{ key_count: 4, seed_count: 1, results: [1, 2].map((id) => ({ ...result(2 ** 48 + id, 4, `Local ${id}`), online_url: "", beatmapset_id: 900001 + id, recommended_by: localSource })) }],
    };
    vi.spyOn(desktopApi, "recommendSimilarBeatmaps").mockResolvedValue(localRecommendation);
    const metadata = vi.spyOn(desktopApi, "getOnlineBeatmapset");
    const background = vi.spyOn(desktopApi, "getOnlineBeatmapBackground");
    const download = vi.spyOn(desktopApi, "submitBeatmapDownload");
    renderPage();
    await user.click(await screen.findByRole("button", { name: /根据最近游玩推荐/ }));
    await screen.findByText("Local 1");
    for (const name of ["试听", "下载", "预览", "收藏"]) {
      const button = screen.getByRole("button", { name });
      expect(button).toBeDisabled();
      await user.click(button);
    }
    await waitFor(() => expect(localStorage.getItem("opp.similarity-recommendation-history.v2")).toContain("Local 1"));
    await user.click(screen.getByRole("button", { name: /下一首/ }));
    expect(await screen.findByText("Local 2")).toBeInTheDocument();
    await waitFor(() => expect(localStorage.getItem("opp.similarity-recommendation-history.v2")).toContain("Local 2"));
    await user.click(screen.getByRole("button", { name: "历史" }));
    const history = within(screen.getByRole("dialog", { name: "今日 Mania 推荐历史" }));
    const entry = history.getByRole("button", { name: /Local 1/ });
    expect(entry).toBeDisabled();
    await user.click(entry);
    expect(screen.getByRole("dialog", { name: "今日 Mania 推荐历史" })).toBeInTheDocument();
    expect(metadata).not.toHaveBeenCalled();
    expect(background).not.toHaveBeenCalled();
    expect(download).not.toHaveBeenCalled();
  });

  it.each(["recent", "best"] as const)("keeps %s quick/full requests and cached results isolated by Mod pool", async (kind) => {
    const user = userEvent.setup();
    vi.spyOn(desktopApi, "getSimilarityIndexStatus").mockResolvedValue(ready);
    const recommend = vi.spyOn(desktopApi, "recommendSimilarBeatmaps").mockImplementation(async (request) => ({ ...recommendation, kind: request.kind }));
    renderPage();
    const buttonName = kind === "recent" ? /根据最近游玩推荐/ : /根据你的 BP 推荐/;
    await screen.findByRole("button", { name: buttonName });
    // Mod 池按钮逐个切换；移除参考 Mod 时参考自动回落到池内第一项，单池时下拉不出现。
    const steps: { toggle: "NM" | "DT" | "HT" | null; pool: string[]; reference: string }[] = [
      { toggle: null, pool: ["NM"], reference: "NM" },
      { toggle: "DT", pool: ["NM", "DT"], reference: "NM" },
      { toggle: "HT", pool: ["NM", "DT", "HT"], reference: "NM" },
      { toggle: "NM", pool: ["DT", "HT"], reference: "DT" },
    ];
    for (const [index, step] of steps.entries()) {
      if (step.toggle) await user.click(screen.getByRole("button", { name: step.toggle }));
      if (step.pool.length > 1) expect(screen.getByRole("combobox", { name: "参考 Mod" })).toHaveValue(step.reference);
      else expect(screen.queryByRole("combobox", { name: "参考 Mod" })).not.toBeInTheDocument();
      await user.click(screen.getByRole("button", { name: buttonName }));
      await screen.findByText("4K One");
      await waitFor(() => expect(recommend).toHaveBeenCalledTimes((index + 1) * 2));
      expect(recommend.mock.calls[index * 2][0]).toEqual(expect.objectContaining({ kind, candidate_mods: step.pool, seed_limit: 5, result_limit: 5 }));
      expect(recommend.mock.calls[index * 2 + 1][0]).toEqual(expect.objectContaining({ kind, candidate_mods: step.pool }));
      expect(recommend.mock.calls[index * 2 + 1][0].seed_limit).toBeUndefined();
      expect(recommend.mock.calls[index * 2 + 1][0].result_limit).toBeGreaterThan(5);
      await waitFor(() => expect(localStorage.getItem("opp.similarity-recommendation-history.v2")).toContain("4K One"));
      await user.click(screen.getByRole("button", { name: "返回搜索首页" }));
      await screen.findByRole("button", { name: buttonName });
      localStorage.removeItem("opp.similarity-recommendation-history.v2");
    }
    // 唯一候选再点一次是 no-op，池不能被清空；换池后重新发起请求。
    await user.click(screen.getByRole("button", { name: "DT" }));
    await user.click(screen.getByRole("button", { name: "HT" }));
    await user.click(screen.getByRole("button", { name: "HT" }));
    expect(screen.queryByRole("combobox", { name: "参考 Mod" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: buttonName }));
    await screen.findByText("4K One");
    await waitFor(() => expect(recommend).toHaveBeenCalledTimes(10));
    expect(recommend.mock.calls[8][0]).toEqual(expect.objectContaining({ kind, candidate_mods: ["HT"], seed_limit: 5 }));
  });

  it("queries with Mania mods and navigates one result at a time", async () => {
    const user = userEvent.setup();
    vi.spyOn(desktopApi, "getSimilarityIndexStatus").mockResolvedValue(ready);
    const query = vi.spyOn(desktopApi, "querySimilarBeatmaps").mockResolvedValue(response);
    renderPage();
    await user.click(await screen.findByRole("button", { name: "DT" }));
    await user.click(screen.getByRole("button", { name: "HT" }));
    await user.selectOptions(screen.getByRole("combobox", { name: "参考 Mod" }), "DT");
    await user.type(screen.getByLabelText("搜索本地谱面、Beatmap ID 或链接"), "3001");
    await user.click(screen.getByRole("button", { name: "查询相似" }));
    expect(await screen.findByText("Stream One")).toBeInTheDocument();
    expect(screen.queryByText("Stream Two")).not.toBeInTheDocument();
    expect(query).toHaveBeenCalledWith(expect.objectContaining({ ruleset: "mania", source: { kind: "beatmap_id", value: "3001" }, target_mod: "DT", candidate_mods: ["NM", "DT", "HT"] }));
    await user.click(screen.getByRole("button", { name: /下一首/ }));
    expect(screen.getByText("Stream Two")).toBeInTheDocument();
    expect(screen.getByTestId("mania-radar")).toBeInTheDocument();
  });

  it("keeps key-count groups and records each viewed recommendation", async () => {
    const user = userEvent.setup();
    vi.spyOn(desktopApi, "getSimilarityIndexStatus").mockResolvedValue(ready);
    vi.spyOn(desktopApi, "recommendSimilarBeatmaps").mockImplementation(async (request) => request.seed_limit ? { ...recommendation, groups: recommendation.groups.map((group) => ({ ...group, results: group.results.slice(0, 1) })) } : recommendation);
    renderPage();
    await user.click(await screen.findByRole("button", { name: /根据最近游玩推荐/ }));
    expect(await screen.findByText("4K One")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("tab", { name: /6K · 1/ })).toBeInTheDocument());
    await waitFor(() => expect(localStorage.getItem("opp.similarity-recommendation-history.v2")).toContain("4K One"));
    expect(localStorage.getItem("opp.similarity-recommendation-history.v2")).not.toContain("4K Two");
    await user.click(screen.getByRole("tab", { name: /6K · 1/ }));
    expect(screen.getByText("6K One")).toBeInTheDocument();
    await waitFor(() => expect(localStorage.getItem("opp.similarity-recommendation-history.v2")).toContain("6K One"));
  });

  it("filters returned Mania candidates and reports the before/after count", async () => {
    const user = userEvent.setup();
    vi.spyOn(desktopApi, "getSimilarityIndexStatus").mockResolvedValue(ready);
    const query = vi.spyOn(desktopApi, "querySimilarBeatmaps").mockResolvedValue(response);
    renderPage();
    await user.type(await screen.findByLabelText("搜索本地谱面、Beatmap ID 或链接"), "3001");
    await user.click(screen.getByRole("button", { name: "查询相似" }));
    await screen.findByText("Stream One");
    await user.click(screen.getByRole("button", { name: /候选谱面筛选/ }));
    fireEvent.change(screen.getByLabelText("BPM 最低"), { target: { value: "200" } });
    expect(screen.getByText("Stream One")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "应用筛选" }));
    expect(screen.getByText("Stream Two")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /候选谱面筛选/ }));
    expect(screen.getByText(/当前 1 \/ 2/)).toBeInTheDocument();
    expect(query).toHaveBeenCalledTimes(1);
  });
});
