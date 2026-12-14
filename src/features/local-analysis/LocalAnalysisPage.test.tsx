import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ModeProvider } from "../../app/ModeContext";
import { MemoryRouter } from "react-router-dom";
import { stageSet } from "./stageFixtures.test-data";
import type {
  LocalBeatmapSetSummary,
  LocalLibrarySummary,
  LocalIndexLoadStatus,
  LocalSourceStatus,
} from "../../shared/types/osu";
import {
  LocalAnalysisPage,
  type LocalSection,
} from "./LocalAnalysisPage";

const mocks = vi.hoisted(() => ({
  getLocalSources: vi.fn(),
  getLocalSummary: vi.fn(),
  queryLocalBeatmapSets: vi.fn(),
  pickRandomLocalBeatmapSet: vi.fn(),
  getLocalBeatmapSet: vi.fn(),
  getLocalIndexStatus: vi.fn(),
  queryLocalSkins: vi.fn(),
  getLocalSkinDetail: vi.fn(),
  getLocalSkinPreview: vi.fn(),
  getLocalSkinAsset: vi.fn(),
  onLocalScanProgress: vi.fn(async () => () => undefined),
  scanLocalSource: vi.fn(),
  musicResourceId: vi.fn(),
  musicAvailable: vi.fn(),
  musicLocation: vi.fn(),
}));

vi.mock("../music-player/api", async (original) => {
  const actual = await original<typeof import("../music-player/api")>();
  return { ...actual, useMusicResourceId: mocks.musicResourceId, musicApi: { ...actual.musicApi, available: mocks.musicAvailable, location: mocks.musicLocation } };
});

vi.mock("../settings/api", () => ({ useSettings: () => ({ data: { preview_volume: 65 } }) }));

vi.mock("../../shared/lib/tauri", () => ({
  desktopApi: {
    ...mocks,
    chooseLocalDirectory: vi.fn(),
    setLocalSource: vi.fn(),
    resetLocalSource: vi.fn(),
    cancelLocalScan: vi.fn(),
    getLocalBeatmapDetail: vi.fn(),
    getLocalBeatmapBackground: vi.fn(),
  },
}));

function source(client: "stable" | "lazer"): LocalSourceStatus {
  return {
    client,
    mode: "auto",
    configured_path: null,
    install_root: client === "stable" ? "D:\\osu!" : "C:\\Local\\osulazer",
    data_root: client === "stable" ? "D:\\osu!" : "C:\\Roaming\\osu",
    version: "2026",
    valid: true,
    validation_errors: [],
    capabilities: {
      beatmaps: client === "stable" ? "full" : "partial",
      difficulty: "full",
      skins: client === "stable" ? "full" : "partial",
      skin_resources: client === "stable" ? "full" : "unavailable",
      realm_index: false,
    },
    last_scanned_at: null,
  };
}

function summary(client: "stable" | "lazer"): LocalLibrarySummary {
  return {
    client,
    completeness: client === "stable" ? "complete" : "partial",
    source_root: client === "stable" ? "D:\\osu!" : "C:\\Roaming\\osu",
    scanned_at: "2026-07-25T00:00:00Z",
    beatmap_count: 10,
    beatmap_set_count: 4,
    beatmap_set_count_inferred: client === "lazer",
    skin_count: 2,
    source_file_count: 20,
    source_bytes: 1024,
    diagnostic_count: 0,
    mode_counts: { osu: 10 },
    calculation: {
      engine: "rosu-pp",
      engine_version: "4.0.1",
      engine_released_at: "2026-04-12",
      upstream_repository: "ppy/osu",
      upstream_revision: "28c846b4d9366484792e27f4729cd1afa2cdeb66",
      upstream_date: "2025-10-13",
      ruleset_versions: {
        osu: 20250306,
        taiko: 20250306,
        fruits: 20250306,
        mania: 20241007,
      },
      modifiers: "NoMod",
      performance_assumption: "满分 / 最大连击 / 0 miss",
    },
  };
}

function renderPage(section: LocalSection = "maps", route = "/local/maps") {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[route]}><ModeProvider>
        <LocalAnalysisPage section={section} />
      </ModeProvider></MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("LocalAnalysisPage", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    mocks.musicResourceId.mockReturnValue(null);
    mocks.musicAvailable.mockReturnValue(false);
    mocks.getLocalSources.mockResolvedValue([source("stable"), source("lazer")]);
    mocks.getLocalIndexStatus.mockResolvedValue({ phase: "ready", clients: {} });
    mocks.pickRandomLocalBeatmapSet.mockImplementation(async (query) => (await mocks.queryLocalBeatmapSets(query)).items[0] ?? null);
    mocks.getLocalBeatmapSet.mockImplementation(async () => (await mocks.queryLocalBeatmapSets({})).items[0]);
    mocks.queryLocalBeatmapSets.mockResolvedValue({
      items: [],
      total: 0,
      offset: 0,
      limit: 40,
    });
    mocks.queryLocalSkins.mockResolvedValue({
      items: [],
      total: 0,
      offset: 0,
      limit: 100,
    });
  });

  it("shows the first-scan state for a valid source without an index", async () => {
    mocks.getLocalSummary.mockResolvedValue(null);
    renderPage();

    expect(await screen.findByText("还没有本地索引")).toBeInTheDocument();
    expect(screen.getAllByText(/扫描/).length).toBeGreaterThan(0);
  });

  it("shows a client restore error while the healthy client remains queryable", async () => {
    const failed = { phase: "idle", restore_error: "Stable 快照校验失败", last_scan_at: null, last_change_at: null, pending_changes: 0, added: 0, modified: 0, removed: 0, reused: 0 };
    mocks.getLocalIndexStatus.mockResolvedValue({ phase: "ready", error: null, clients: { stable: failed } } satisfies LocalIndexLoadStatus);
    mocks.getLocalSummary.mockImplementation(async (client) => client === "lazer" ? summary(client) : null);
    renderPage();
    expect(await screen.findByRole("alert")).toHaveTextContent("Stable 快照校验失败");
    expect(screen.queryByText("还没有本地索引")).not.toBeInTheDocument();
    expect(mocks.getLocalSummary).not.toHaveBeenCalledWith("stable");
    await userEvent.click(screen.getByRole("tab", { name: "Lazer" }));
    await waitFor(() => expect(mocks.getLocalSummary).toHaveBeenCalledWith("lazer"));
    expect(screen.queryByText(/Stable 快照校验失败/)).not.toBeInTheDocument();
  });

  it("offers a rescan after task failure and reads the repaired client", async () => {
    mocks.getLocalIndexStatus.mockResolvedValue({ phase: "error", error: "后台任务失败" } satisfies LocalIndexLoadStatus);
    mocks.getLocalSummary.mockResolvedValue(summary("stable"));
    mocks.scanLocalSource.mockImplementation(async () => {
      mocks.getLocalIndexStatus.mockResolvedValue({ phase: "ready", error: null } satisfies LocalIndexLoadStatus);
      return summary("stable");
    });
    renderPage();
    expect(await screen.findByRole("alert")).toHaveTextContent("后台任务失败");
    await userEvent.click(await screen.findByRole("button", { name: "重新扫描当前客户端" }));
    expect(mocks.scanLocalSource).toHaveBeenCalledWith("stable", true);
    await waitFor(() => expect(mocks.getLocalSummary).toHaveBeenCalledWith("stable"));
    expect(screen.queryByText("还没有本地索引")).not.toBeInTheDocument();
  });

  it("prioritizes an exact collection difficulty over the saved client and playing song", async () => {
    localStorage.setItem("opp.global-client", "lazer");
    mocks.musicResourceId.mockReturnValue("another-playing-resource");
    mocks.musicAvailable.mockReturnValue(true);
    mocks.getLocalSummary.mockImplementation(async (client) => summary(client));
    mocks.getLocalBeatmapSet.mockResolvedValue(stageSet);
    mocks.queryLocalBeatmapSets.mockResolvedValue({ items: [stageSet], total: 1, offset: 0, limit: 20 });
    renderPage("maps", "/local/maps?client=stable&ruleset=osu&set=set-1&resource=501");
    await screen.findByRole("heading", { name: "Local Song" });
    expect(screen.getByRole("tab", { name: /Easy/ })).toHaveAttribute("aria-selected", "true");
    expect(localStorage.getItem("opp.global-client")).toBe("stable");
    expect(mocks.musicLocation).not.toHaveBeenCalled();
  });

  it("switches both library management and beatmap queries to lazer without closing management", async () => {
    mocks.getLocalSummary.mockImplementation(async (client) => summary(client));
    const user = userEvent.setup();
    renderPage();
    await screen.findByRole("region", { name: "本地谱面工作区" });
    await user.click(screen.getByRole("button", { name: /谱库管理/ }));
    await user.click(within(screen.getByRole("dialog", { name: "谱库管理" })).getByRole("tab", { name: "Lazer" }));
    await waitFor(() => expect(mocks.getLocalSummary).toHaveBeenCalledWith("lazer"));
    const dialog = screen.getByRole("dialog", { name: "谱库管理" });
    expect(within(dialog).getByRole("tab", { name: "Lazer" })).toHaveAttribute("aria-selected", "true");
    expect(within(dialog).getByText("C:\\Roaming\\osu")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "关闭谱库管理" }));
    await waitFor(() => expect(mocks.queryLocalBeatmapSets).toHaveBeenCalledWith(expect.objectContaining({ client: "lazer" })));
    expect(localStorage.getItem("opp.global-client")).toBe("lazer");
  });

  it("can select lazer before either library has an index", async () => {
    mocks.getLocalSummary.mockResolvedValue(null);
    renderPage();
    await screen.findByText("还没有本地索引");
    await userEvent.click(screen.getByRole("tab", { name: "Lazer" }));
    await waitFor(() => expect(mocks.getLocalSummary).toHaveBeenCalledWith("lazer"));
    expect(await screen.findByText("C:\\Roaming\\osu")).toBeVisible();
  });

  it("waits for the saved lazer index before querying its summary", async () => {
    localStorage.setItem("opp.global-client", "lazer");
    let loaded!: (status: LocalIndexLoadStatus) => void;
    mocks.getLocalIndexStatus.mockReturnValue(new Promise<LocalIndexLoadStatus>((resolve) => { loaded = resolve; }));
    mocks.getLocalSummary.mockResolvedValue(summary("lazer"));
    renderPage();
    await waitFor(() => expect(mocks.getLocalIndexStatus).toHaveBeenCalled());
    expect(mocks.getLocalSummary).not.toHaveBeenCalled();
    expect(screen.queryByText("还没有本地索引")).not.toBeInTheDocument();
    await act(async () => loaded({ phase: "ready", error: null, clients: {} }));
    await waitFor(() => expect(mocks.getLocalSummary).toHaveBeenCalledWith("lazer"));
    expect(screen.queryByText("还没有本地索引")).not.toBeInTheDocument();
  });

  it("uses the global ruleset in paged beatmap queries", async () => {
    mocks.getLocalSummary.mockResolvedValue(summary("stable"));
    renderPage();

    await waitFor(() => expect(mocks.queryLocalBeatmapSets).toHaveBeenCalled());
    expect(mocks.queryLocalBeatmapSets).toHaveBeenCalledWith(
      expect.objectContaining({
        client: "stable",
        rulesets: ["osu"],
        offset: 0,
        limit: 20,
      }),
    );
  });

  it("renders incomplete lazer difficulty data without crashing", async () => {
    localStorage.setItem("opp.global-client", "lazer");
    mocks.getLocalSummary.mockResolvedValue(summary("lazer"));
    mocks.queryLocalBeatmapSets.mockResolvedValue({
      items: [{
        set_key: "realm:incomplete",
        completeness: "complete",
        grouping_inferred: false,
        beatmap_set_id: null,
        title: "Incomplete Lazer Set",
        title_unicode: "",
        artist: "Mapper",
        artist_unicode: "",
        creators: ["Mapper"],
        min_stars: null,
        max_stars: null,
        bpm: null,
        length_ms: 0,
        object_count: 0,
        modified_at: null,
        background_resource_id: null,
        difficulties: [{
          resource: {
            resource_id: "lazer:beatmap:incomplete",
            client: "lazer",
            content_hash: "incomplete",
            logical_path: null,
          },
          set_key: "realm:incomplete",
          set_grouping_inferred: false,
          beatmap_id: null,
          beatmap_set_id: null,
          title: "Incomplete Lazer Set",
          title_unicode: "",
          artist: "Mapper",
          artist_unicode: "",
          creator: "Mapper",
          difficulty_name: "Unknown",
          ruleset: "osu",
          format_version: 14,
          stars: null,
          max_pp: null,
          max_combo: null,
          bpm: null,
          length_ms: 0,
          object_count: 0,
          cs: null,
          ar: null,
          od: null,
          hp: null,
          average_nps: null,
          peak_nps: null,
          modified_at: null,
          analysis_status: "partial",
        }],
      } as unknown as LocalBeatmapSetSummary],
      total: 1,
      offset: 0,
      limit: 40,
    });

    renderPage();

    expect(await screen.findByText("Incomplete Lazer Set")).toBeInTheDocument();
    expect(screen.getAllByText("—").length).toBeGreaterThan(0);
  });

  it("keeps lazer Skin browsing in its own partial-index section", async () => {
    localStorage.setItem("opp.global-client", "lazer");
    mocks.getLocalSummary.mockResolvedValue(summary("lazer"));
    renderPage("skins");

    expect(await screen.findByText("本地皮肤")).toBeInTheDocument();
    expect(await screen.findByText("Realm 索引")).toBeInTheDocument();
    await waitFor(() => expect(mocks.queryLocalSkins).toHaveBeenCalled());
    expect(mocks.queryLocalBeatmapSets).not.toHaveBeenCalled();
  });

  it("loads image and sound manifests for the selected stable Skin", async () => {
    const resource = {
      resource_id: "stable:skin:fixture",
      client: "stable" as const,
      content_hash: "fixture",
      logical_path: "Skins/Fixture/skin.ini",
    };
    const skin = {
      resource,
      completeness: "complete" as const,
      name: "Fixture Skin",
      author: "OPP",
      version: "2.7",
      section_count: 1,
      has_mania_config: false,
      resource_count: 3,
      total_bytes: 1024,
      modified_at: null,
      accent_colors: [[255, 120, 180]],
    };
    mocks.getLocalSummary.mockResolvedValue(summary("stable"));
    mocks.queryLocalSkins.mockResolvedValue({
      items: [skin],
      total: 1,
      offset: 0,
      limit: 100,
    });
    mocks.getLocalSkinDetail.mockResolvedValue({
      summary: skin,
      sections: [{ name: "General", entries: [] }],
      inventory: {
        file_count: 3,
        total_bytes: 1024,
        by_extension: { ini: 1, png: 1, wav: 1 },
      },
      notice: null,
    });
    mocks.getLocalSkinPreview.mockResolvedValue({
      skin_resource_id: resource.resource_id,
      completeness: "complete",
      images: [{
        resource_id: "image:cursor",
        kind: "image",
        name: "cursor.png",
        logical_path: "cursor.png",
        extension: "png",
        size: 128,
        category: "光标",
      }],
      sounds: [{
        resource_id: "audio:hitnormal",
        kind: "audio",
        name: "normal-hitnormal.wav",
        logical_path: "normal-hitnormal.wav",
        extension: "wav",
        size: 256,
        category: "击打音效",
      }],
    });
    mocks.getLocalSkinAsset.mockResolvedValue({
      resource_id: "image:cursor",
      kind: "image",
      mime_type: "image/png",
      data_url: "data:image/png;base64,AA==",
    });

    renderPage("skins");

    expect(
      await screen.findByRole("heading", { name: "Fixture Skin" }),
    ).toBeInTheDocument();
    await waitFor(() => expect(mocks.getLocalSkinPreview).toHaveBeenCalled());
    expect(await screen.findByAltText("cursor.png")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /音效/ })).toBeInTheDocument();
  });
});
