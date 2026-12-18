import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { CollectionFolderSummary, Ruleset } from "../../shared/types/osu";
import { ALL_IMPORT_RULESETS } from "./importRuleset";
import { StableExportDialog } from "./StableExportDialog";

function folder(
  id: string,
  name: string,
  entryCount: number,
  extra?: Partial<CollectionFolderSummary>,
): CollectionFolderSummary {
  return {
    id,
    name,
    creator: "user",
    source: "opp",
    read_only: false,
    pending_write: true,
    stable_sync: true,
    entry_count: entryCount,
    missing_count: 1,
    beatmapset_count: 1,
    revision: 1,
    ...extra,
  };
}

const folders = [
  folder("a", "网易云歌单", 12, { source: "opp", stable_sync: true }),
  folder("b", "未同步收藏夹", 8, { source: "opp", stable_sync: false }),
  folder("c", "lazer 只读镜像", 5, { source: "lazer", read_only: true, stable_sync: false }),
];

describe("StableExportDialog", () => {
  it("排除只读 lazer 镜像，默认预选参与同步的收藏夹并开启自动清理与自动启动", async () => {
    const onConfirm = vi.fn();
    const user = userEvent.setup();
    render(
      <StableExportDialog
        busy={false}
        folders={folders}
        importRulesets={ALL_IMPORT_RULESETS}
        onCancel={() => undefined}
        onConfirm={onConfirm}
        onImportRulesetsChange={() => undefined}
      />,
    );

    expect(screen.queryByText("lazer 只读镜像")).toBeNull();
    expect(screen.getByText(/另有 1 个 osu!lazer 只读收藏夹不直接参与 Stable 同步/)).toBeTruthy();
    expect(screen.getByText("已选 1 / 2")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "开始补齐并写回" }));
    expect(onConfirm).toHaveBeenCalledWith(["a"], {
      deleteArchives: true,
      autoLaunch: true,
    });
  });

  it("允许改选收藏夹、取消自动删包或取消自动启动游戏", async () => {
    const onConfirm = vi.fn();
    const user = userEvent.setup();
    render(
      <StableExportDialog
        busy={false}
        folders={folders}
        importRulesets={ALL_IMPORT_RULESETS}
        onCancel={() => undefined}
        onConfirm={onConfirm}
        onImportRulesetsChange={() => undefined}
      />,
    );

    await user.click(screen.getByRole("checkbox", { name: /未同步收藏夹/ }));
    await user.click(screen.getByRole("checkbox", { name: /自动删除下载的 \.osz/ }));
    await user.click(screen.getByRole("checkbox", { name: /自动启动 osu!stable/ }));
    expect(screen.getByText("已选 2 / 2")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "开始补齐并写回" }));
    expect(onConfirm).toHaveBeenCalledWith(["a", "b"], {
      deleteArchives: false,
      autoLaunch: false,
    });
  });

  it("模式范围全空时禁用确认按钮并显示提示", () => {
    const empty: Ruleset[] = [];
    render(
      <StableExportDialog
        busy={false}
        folders={folders}
        importRulesets={empty}
        onCancel={() => undefined}
        onConfirm={() => undefined}
        onImportRulesetsChange={() => undefined}
      />,
    );

    expect(screen.getByText("请至少选择一种模式")).toBeTruthy();
    expect((screen.getByRole("button", { name: "开始补齐并写回" }) as HTMLButtonElement).disabled).toBe(true);
  });
});
