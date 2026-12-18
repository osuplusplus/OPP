import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { SkinWorkshopPage } from "./SkinWorkshopPage";

const mocks = vi.hoisted(() => ({
  scanLocalSource: vi.fn(),
  localIndex: { canRead: true, loading: false, restoreError: null as string | null, taskError: null, statusQuery: { error: null } },
}));

vi.mock("../../shared/lib/tauri", () => ({
  desktopApi: {
    scanLocalSource: mocks.scanLocalSource,
  },
}));

vi.mock("../../app/ModeContext", () => ({
  useMode: () => ({ client: "stable" }),
}));

vi.mock("../local-analysis/api", () => ({
  localIndexStatusKey: ["local-index-status"],
  useLocalLibraryIndex: () => mocks.localIndex,
  localSkinsKey: () => ["local-skins"],
  useLocalSkinDetail: () => ({ data: null }),
  useLocalSkins: () => ({
    data: { items: [] },
    isLoading: false,
    refetch: vi.fn(),
  }),
}));

describe("SkinWorkshopPage", () => {
  it("renders the current direct-edit workshop entry", () => {
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <QueryClientProvider client={queryClient}>
        <SkinWorkshopPage />
      </QueryClientProvider>,
    );

    expect(screen.getByRole("heading", { name: "Skin Workshop" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "选择要编辑的 Skin" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "打开 .osk" })).toBeInTheDocument();
  });

  it("rescans the local source before refreshing the skin library", async () => {
    mocks.scanLocalSource.mockResolvedValue(undefined);
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <QueryClientProvider client={queryClient}>
        <SkinWorkshopPage />
      </QueryClientProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "重新扫描 Skin" }));

    await waitFor(() => {
      expect(mocks.scanLocalSource).toHaveBeenCalledWith("stable", false);
    });
  });

  it("offers recovery instead of an empty skin library after restore failure", async () => {
    mocks.localIndex.canRead = false;
    mocks.localIndex.restoreError = "快照校验失败";
    try {
      const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
      render(<QueryClientProvider client={queryClient}><SkinWorkshopPage /></QueryClientProvider>);
      expect(screen.getByRole("alert")).toHaveTextContent("快照校验失败");
      expect(screen.queryByText("没有可用的 Stable Skin")).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: "打开 .osk" })).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "重新扫描当前客户端" }));
      await waitFor(() => expect(mocks.scanLocalSource).toHaveBeenCalledWith("stable", true));
    } finally {
      mocks.localIndex.canRead = true;
      mocks.localIndex.restoreError = null;
    }
  });
});

