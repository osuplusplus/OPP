import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { desktopApi } from "../../../shared/lib/tauri";
import { ManiaLaneCard } from "./ManiaLaneCard";

const source = "C:/Songs/Map/Example.osu";
const output = "C:/Songs/Map/Example [4K 2-4-5-7].osu";

function mockPick(note_counts = [3, 2, 4, 19, 0, 1, 15]) {
  vi.spyOn(desktopApi, "chooseManiaLaneFile").mockResolvedValue(source);
  return vi.spyOn(desktopApi, "inspectManiaLanes").mockResolvedValue({
    difficulty: "Insane",
    key_count: note_counts.length,
    note_counts,
  });
}

afterEach(() => vi.restoreAllMocks());

describe("ManiaLaneCard", () => {
  it("sends the kept lanes in source order and reports the new file", async () => {
    const inspect = mockPick();
    const reduce = vi.spyOn(desktopApi, "reduceManiaLanes").mockResolvedValue(output);
    render(<ManiaLaneCard />);

    await userEvent.click(screen.getByRole("button", { name: /选择 .osu/ }));
    expect(await screen.findByText("Insane · 7K")).toBeInTheDocument();
    expect(inspect).toHaveBeenCalledWith(source);
    expect(screen.getByRole("button", { name: /导出/ })).toBeDisabled();

    for (const lane of [6, 1, 3]) {
      await userEvent.click(screen.getByRole("checkbox", { name: new RegExp(`第 ${lane} 轨`) }));
    }
    await userEvent.click(screen.getByRole("button", { name: "导出 4K 谱面" }));
    expect(reduce).toHaveBeenCalledWith(source, [2, 4, 5, 7]);
    expect(await screen.findByRole("status")).toHaveTextContent(output);
  });

  it("prevents export when no notes remain and restores eligibility when an occupied lane is kept", async () => {
    mockPick([5, 0, 1]);
    const reduce = vi.spyOn(desktopApi, "reduceManiaLanes");
    render(<ManiaLaneCard />);

    await userEvent.click(screen.getByRole("button", { name: /选择 .osu/ }));
    const first = await screen.findByRole("checkbox", { name: /第 1 轨/ });
    const third = screen.getByRole("checkbox", { name: /第 3 轨/ });
    await userEvent.click(first);
    await userEvent.click(third);
    expect(screen.getByText("请至少保留一条有音符的轨道")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "导出 1K 谱面" })).toBeDisabled();
    expect(reduce).not.toHaveBeenCalled();
    await userEvent.click(first);
    expect(screen.getByRole("button", { name: "导出 2K 谱面" })).toBeEnabled();
  });

  it("reports an invalid replacement instead of leaving the previous file exportable", async () => {
    const inspect = mockPick().mockRejectedValueOnce({
      code: "MANIA_CHART_INVALID",
      message: "仅支持原生 osu!mania 谱面",
    });
    render(<ManiaLaneCard />);
    const choose = screen.getByRole("button", { name: /选择 .osu/ });
    fireEvent.click(choose);
    expect(await screen.findByText(/仅支持原生 osu!mania 谱面/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /导出/ })).not.toBeInTheDocument();

    await userEvent.click(choose);
    expect(await screen.findByText("Insane · 7K")).toBeInTheDocument();
    inspect.mockRejectedValueOnce({ code: "MANIA_CHART_INVALID", message: "无法读取新谱面" });
    await userEvent.click(choose);
    expect(await screen.findByText(/无法读取新谱面/)).toBeInTheDocument();
    expect(screen.queryByText("Insane · 7K")).not.toBeInTheDocument();
  });
});
