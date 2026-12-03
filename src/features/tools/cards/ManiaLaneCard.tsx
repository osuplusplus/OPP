import { useState } from "react";
import { FolderOpen, Scissors } from "lucide-react";
import { Button, Card, SectionTitle } from "../../../shared/components/ui";
import { errorMessage } from "../../../shared/lib/format";
import { desktopApi } from "../../../shared/lib/tauri";
import type { ManiaLaneChart } from "../../../shared/types/osu";

export function ManiaLaneCard() {
  const [chart, setChart] = useState<(ManiaLaneChart & { path: string }) | null>(null);
  const [removed, setRemoved] = useState<number[]>([]);
  const [busy, setBusy] = useState<"read" | "write" | null>(null);
  const [output, setOutput] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);

  const keep = chart?.note_counts.flatMap((_, index) =>
    removed.includes(index + 1) ? [] : [index + 1],
  ) ?? [];
  const canExport = !!chart && removed.length > 0 && keep.some((lane) => chart.note_counts[lane - 1] > 0);

  const choose = async () => {
    setBusy("read");
    setError(null);
    try {
      const path = await desktopApi.chooseManiaLaneFile();
      if (!path) return;
      setChart(null);
      setRemoved([]);
      setOutput(null);
      setChart({ ...await desktopApi.inspectManiaLanes(path), path });
    } catch (caught) {
      setError(caught);
    } finally {
      setBusy(null);
    }
  };

  const exportChart = async () => {
    if (!chart || !canExport) return;
    setBusy("write");
    setError(null);
    setOutput(null);
    try {
      setOutput(await desktopApi.reduceManiaLanes(chart.path, keep));
    } catch (caught) {
      setError(caught);
    } finally {
      setBusy(null);
    }
  };

  return (
    <Card className="p-6">
      <div className="flex items-start gap-4">
        <div className="grid size-11 shrink-0 place-items-center rounded-2xl border border-[var(--theme-primary-soft)] bg-[var(--theme-primary-muted)] text-[var(--theme-primary)]">
          <Scissors className="size-5" />
        </div>
        <SectionTitle
          title="Mania 自定义删轨"
          description="选择原生 Mania 的 .osu 文件，勾选要删除的轨道。剩余轨道按原顺序重新排列，另存为同目录的新难度，不修改原谱面。"
        />
      </div>
      <div className="mt-5">
        <Button variant="secondary" loading={busy === "read"} disabled={busy !== null} onClick={() => void choose()}>
          <FolderOpen className="size-4" />选择 .osu 谱面
        </Button>
      </div>
      {chart ? (
        <div className="mt-5 space-y-4">
          <div>
            <p className="text-sm font-medium">{chart.difficulty} · {chart.key_count}K</p>
            <p className="mt-1 break-all text-xs opacity-75">{chart.path}</p>
          </div>
          <fieldset disabled={busy !== null}>
            <legend className="mb-2 text-sm">勾选要删除的轨道（从左到右）</legend>
            <div className="flex flex-wrap gap-2">
              {chart.note_counts.map((count, index) => {
                const lane = index + 1;
                const checked = removed.includes(lane);
                return (
                  <label key={lane} className="flex min-h-11 items-center gap-2 rounded-lg border border-current/20 px-3 text-sm has-[:checked]:bg-[var(--theme-primary-muted)]">
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={(event) => {
                        const remove = event.currentTarget.checked;
                        setRemoved((current) => remove ? [...current, lane] : current.filter((value) => value !== lane));
                        setOutput(null);
                        setError(null);
                      }}
                    />
                    <span>第 {lane} 轨 <span className="text-xs opacity-75">· {count} 音符</span></span>
                  </label>
                );
              })}
            </div>
          </fieldset>
          <div className="flex flex-wrap items-center gap-3">
            <Button loading={busy === "write"} disabled={busy !== null || !canExport} onClick={() => void exportChart()}>
              导出 {keep.length > 0 ? `${keep.length}K ` : ""}谱面
            </Button>
            <p className="text-xs opacity-75" aria-live="polite">
              {removed.length === 0 ? "请至少删除一轨" : !canExport ? "请至少保留一条有音符的轨道" : `保留第 ${keep.join("、")} 轨`}
            </p>
          </div>
        </div>
      ) : null}
      {output ? <p role="status" className="mt-4 break-all text-sm">已导出：{output}</p> : null}
      {error ? <p role="alert" className="mt-4 text-sm text-[var(--theme-danger,#f87171)]">{errorMessage(error)}</p> : null}
    </Card>
  );
}
