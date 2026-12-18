import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { CollectionFolderSummary, Ruleset } from "../../shared/types/osu";
import { ALL_IMPORT_RULESETS } from "./importRuleset";
import { LazerExportDialog } from "./LazerExportDialog";

function folder(
  id: string,
  name: string,
  entryCount: number,
  source: CollectionFolderSummary["source"] = "stable",
): CollectionFolderSummary {
  return {
    id,
    name,
    creator: "user",
    source,
    read_only: source === "lazer",
    pending_write: false,
    entry_count: entryCount,
    missing_count: 0,
    beatmapset_count: 1,
    revision: 1,
  };
}

const folders = [
  folder("a", "练习曲包", 12, "stable"),
  folder("b", "比赛图池", 34, "opp"),
  folder("c", "lazer 镜像", 5, "lazer"),
];

describe("LazerExportDialog", () => {
  it("默认预选非 lazer 来源收藏夹且开启自动下载与删 .osz，lazer 镜像默认不勾选但允许手选", async () => {
    const onConfirm = vi.fn();
    const user = userEvent.setup();
    render(
      <LazerExportDialog
        busy={false}
        folders={folders}
        importRulesets={ALL_IMPORT_RULESETS}
        onCancel={() => undefined}
        onConfirm={onConfirm}
        onImportRulesetsChange={() => undefined}
      />,
    );

    expect(screen.getByText("已选 2 / 3")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "选择导出目录" }));
    expect(onConfirm).toHaveBeenCalledWith(["a", "b"], {
      downloadMissing: true,
      deleteArchives: true,
    });
  });

  it("支持手动勾选 lazer 镜像或取消其他收藏夹，并可关闭自动删除 .osz", async () => {
    const onConfirm = vi.fn();
    const user = userEvent.setup();
    render(
      <LazerExportDialog
        busy={false}
        folders={folders}
        importRulesets={ALL_IMPORT_RULESETS}
        onCancel={() => undefined}
        onConfirm={onConfirm}
        onImportRulesetsChange={() => undefined}
      />,
    );

    await user.click(screen.getByRole("checkbox", { name: /比赛图池/ }));
    await user.click(screen.getByRole("checkbox", { name: /lazer 镜像/ }));
    await user.click(screen.getByRole("checkbox", { name: /自动删除下载的 \.osz/ }));
    expect(screen.getByText("已选 2 / 3")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "选择导出目录" }));
    expect(onConfirm).toHaveBeenCalledWith(["a", "c"], {
      downloadMissing: true,
      deleteArchives: false,
    });
  });

  it("弹窗内模式范围全空且开启下载缺失谱面时，禁用确认并提示至少选择一种模式", () => {
    const empty: Ruleset[] = [];
    render(
      <LazerExportDialog
        busy={false}
        folders={folders}
        importRulesets={empty}
        onCancel={() => undefined}
        onConfirm={() => undefined}
        onImportRulesetsChange={() => undefined}
      />,
    );

    expect(screen.getByText("请至少选择一种模式")).toBeTruthy();
    expect((screen.getByRole("button", { name: "选择导出目录" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("清空后主按钮禁用，避免导出空目录", async () => {
    const user = userEvent.setup();
    render(
      <LazerExportDialog
        busy={false}
        folders={folders}
        importRulesets={ALL_IMPORT_RULESETS}
        onCancel={() => undefined}
        onConfirm={() => undefined}
        onImportRulesetsChange={() => undefined}
      />,
    );

    await user.click(screen.getByRole("button", { name: "清空" }));
    expect(screen.getByText("已选 0 / 3")).toBeTruthy();
    expect((screen.getByRole("button", { name: "选择导出目录" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("没有收藏夹时给出说明并禁用确认", () => {
    render(
      <LazerExportDialog
        busy={false}
        folders={[]}
        importRulesets={ALL_IMPORT_RULESETS}
        onCancel={() => undefined}
        onConfirm={() => undefined}
        onImportRulesetsChange={() => undefined}
      />,
    );
    expect(screen.getByText("还没有收藏夹可导出。")).toBeTruthy();
    expect((screen.getByRole("button", { name: "选择导出目录" }) as HTMLButtonElement).disabled).toBe(true);
  });
});
