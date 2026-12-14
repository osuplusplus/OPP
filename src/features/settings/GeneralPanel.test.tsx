import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useState } from "react";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LocalLibrarySummary, LocalSourceStatus } from "../../shared/types/osu";
import { GeneralPanel } from "./panels/GeneralPanel";
import { ModeProvider } from "../../app/ModeContext";
import { Sidebar } from "../../app/Sidebar";
import { SidebarFeaturesPanel } from "./panels/SidebarFeaturesPanel";

const mocks = vi.hoisted(() => ({
  getLocalSources: vi.fn(),
  getLocalSummary: vi.fn(),
  getLocalIndexStatus: vi.fn(async () => ({ phase: "ready", clients: {} })),
  scanLocalSource: vi.fn(),
  onLocalScanProgress: vi.fn(async () => () => undefined),
  getGameStatus: vi.fn(async () => ({ clients: [] })),
  onGameStatusChanged: vi.fn(async () => () => undefined),
  configure: vi.fn(),
}));

vi.mock("../../shared/lib/tauri", () => ({
  desktopApi: mocks,
}));

vi.mock("../../app/GameLauncher", () => ({ GameLauncher: () => null }));

function source(valid = true): LocalSourceStatus {
  return {
    client: "stable",
    mode: "auto",
    configured_path: null,
    install_root: valid ? "D:\\osu!" : null,
    data_root: valid ? "D:\\osu!" : null,
    version: null,
    valid,
    validation_errors: valid ? [] : ["未找到 osu! 数据目录"],
    capabilities: {
      beatmaps: "full",
      difficulty: "full",
      skins: "full",
      skin_resources: "full",
      realm_index: false,
    },
    last_scanned_at: null,
  };
}

function summary(): LocalLibrarySummary {
  return {
    client: "stable",
    completeness: "complete",
    source_root: "D:\\osu!",
    scanned_at: "2026-08-16T00:00:00Z",
    beatmap_count: 10,
    beatmap_set_count: 4,
    beatmap_set_count_inferred: false,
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
      upstream_revision: "revision",
      upstream_date: "2025-10-13",
      ruleset_versions: { osu: 20250306 },
      modifiers: "NoMod",
      performance_assumption: "满分",
    },
  };
}

function renderSettings(path = "/tools") {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[path]}>
        <ModeProvider>
          <GeneralPanel onConfigure={mocks.configure} />
        </ModeProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

it("hides individual sidebar links, keeps settings accessible and restores all links on request", async () => {
  function Example() {
    const [hidden, setHidden] = useState<string[]>([]);
    return <><Sidebar loading={false} hiddenFeatures={hidden} /><SidebarFeaturesPanel hidden={hidden} busy={false} onChange={setHidden} /></>;
  }
  render(<MemoryRouter initialEntries={["/settings"]}><Example /></MemoryRouter>);
  const user = userEvent.setup();
  await user.click(screen.getByRole("checkbox", { name: "回放渲染" }));
  await user.click(screen.getByRole("checkbox", { name: "工具集合" }));
  expect(screen.queryByRole("link", { name: "回放渲染" })).not.toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "工具集合" })).not.toBeInTheDocument();
  expect(screen.getByRole("link", { name: "设置" })).toHaveAttribute("aria-current", "page");
  expect(screen.queryByRole("checkbox", { name: "设置" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "全部显示" }));
  expect(screen.getByRole("link", { name: "回放渲染" })).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "工具集合" })).toBeInTheDocument();
});

describe("General settings local scan action", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    mocks.getLocalSources.mockResolvedValue([source()]);
    mocks.getLocalSummary.mockResolvedValue(null);
    mocks.scanLocalSource.mockResolvedValue(summary());
  });

  it("persists mode and client switches and restores them when reopened", async () => {
    const user = userEvent.setup();
    const view = renderSettings("/settings");
    await user.click(screen.getByRole("tab", { name: "mania" }));
    await user.click(screen.getByRole("tab", { name: "Lazer" }));
    expect(localStorage.getItem("opp.global-ruleset")).toBe("mania");
    expect(localStorage.getItem("opp.global-client")).toBe("lazer");
    view.unmount();
    renderSettings("/settings");
    expect(screen.getByRole("tab", { name: "mania" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tab", { name: "Lazer" })).toHaveAttribute("aria-selected", "true");
  });

  it("can start the first local scan from a non-local page", async () => {
    const user = userEvent.setup();
    renderSettings("/tools");

    const button = await screen.findByRole("button", { name: "扫描本地数据" });
    await user.click(button);

    await waitFor(() => {
      expect(mocks.scanLocalSource).toHaveBeenCalledWith("stable", false);
    });
  });

  it("hides the scan action when the current client already has an index", async () => {
    mocks.getLocalSummary.mockResolvedValue(summary());
    renderSettings("/online/beatmaps");

    await waitFor(() => expect(mocks.getLocalSummary).toHaveBeenCalled());
    expect(screen.queryByRole("button", { name: "扫描本地数据" })).not.toBeInTheDocument();
  });

  it("offers data-source configuration instead of a failing scan", async () => {
    const user = userEvent.setup();
    mocks.getLocalSources.mockResolvedValue([source(false)]);
    renderSettings("/data");

    await user.click(await screen.findByRole("button", { name: "配置数据源" }));
    expect(mocks.configure).toHaveBeenCalledOnce();
    expect(mocks.scanLocalSource).not.toHaveBeenCalled();
  });
});
