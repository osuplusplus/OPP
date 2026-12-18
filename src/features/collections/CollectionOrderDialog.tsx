import { useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowDown, ArrowUp } from "lucide-react";
import { AppDialog } from "../../shared/components/AppDialog";
import { Button, Input } from "../../shared/components/ui";
import { errorMessage } from "../../shared/lib/format";
import { desktopApi } from "../../shared/lib/tauri";
import type { CollectionFolderSummary } from "../../shared/types/osu";
import { collectionBrowserKey, collectionEntriesKey, collectionSummariesKey } from "./api";

const pageSize = 20;

export function CollectionOrderDialog({ folder, onClose, onCloseAutoFocus }: {
  folder: CollectionFolderSummary;
  onClose: () => void;
  onCloseAutoFocus: (event: Event) => void;
}) {
  const client = useQueryClient();
  const [offset, setOffset] = useState(0);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [position, setPosition] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const moving = useRef(false);
  const total = folder.entry_count;
  const pageOffset = Math.min(offset, Math.floor(Math.max(0, total - 1) / pageSize) * pageSize);
  const entriesKey = collectionEntriesKey(folder.id);
  const entries = useQuery({
    queryKey: [...entriesKey, "custom-order", folder.revision, pageOffset],
    queryFn: () => desktopApi.queryCollectionEntries(folder.id, pageOffset, pageSize, folder.revision, true),
  });
  const selectedIndex = entries.data?.items.findIndex((entry) => entry.id === selectedId) ?? -1;
  const from = pageOffset + selectedIndex;
  const target = Number(position) - 1;
  const move = async (to: number) => {
    if (moving.current || !selectedId || selectedIndex < 0 || !Number.isInteger(to) || to < 0 || to >= total || to === from) return;
    moving.current = true;
    setBusy(true);
    setError(null);
    try {
      await desktopApi.moveCollectionEntry(folder.id, selectedId, from, to);
      setPosition(String(to + 1));
      setOffset(Math.floor(to / pageSize) * pageSize);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      void client.invalidateQueries({ queryKey: collectionBrowserKey });
      await client.invalidateQueries({ queryKey: entriesKey });
      moving.current = false;
      setBusy(false);
    }
  };
  const changePage = (next: number) => {
    setSelectedId(null);
    setPosition("");
    setError(null);
    setOffset(next);
  };
  const controlsDisabled = busy || entries.isFetching || selectedIndex < 0;
  return <AppDialog open onOpenChange={(open) => { if (!open && !moving.current) onClose(); }} onCloseAutoFocus={onCloseAutoFocus} closeDisabled={busy}
    title="调整谱面顺序" description={`${folder.name} · 选中谱面后可上移、下移或指定位置。调整后自动保存到 OPP。`}
    bodyClassName="flex flex-col overflow-hidden"
    footer={<>
      {total > pageSize && <nav className="mr-auto flex flex-wrap items-center gap-2 text-sm" aria-label="调整顺序分页">
        <span className="mr-1 text-[var(--text-muted)]">{pageOffset + 1}–{Math.min(pageOffset + pageSize, total)} / {total}</span>
        <Button size="sm" variant="secondary" disabled={busy || pageOffset === 0} onClick={() => changePage(pageOffset - pageSize)}>上一页</Button>
        <Button size="sm" variant="secondary" disabled={busy || pageOffset + pageSize >= total} onClick={() => changePage(pageOffset + pageSize)}>下一页</Button>
      </nav>}
      <Button disabled={busy} onClick={onClose}>完成</Button>
    </>}>
    <form className="mb-3 flex shrink-0 flex-wrap items-center gap-2" onSubmit={(event) => { event.preventDefault(); void move(target); }}>
      <Button type="button" size="sm" variant="secondary" disabled={controlsDisabled || from === 0} onClick={() => void move(from - 1)}><ArrowUp className="size-4" />上移</Button>
      <Button type="button" size="sm" variant="secondary" disabled={controlsDisabled || from + 1 >= total} onClick={() => void move(from + 1)}><ArrowDown className="size-4" />下移</Button>
      <Input className="max-w-24" aria-label="目标位置" type="number" min={1} max={total} placeholder="位置" value={position} disabled={controlsDisabled} onChange={(event) => setPosition(event.target.value)} />
      <Button type="submit" size="sm" variant="secondary" disabled={controlsDisabled || !Number.isInteger(target) || target < 0 || target >= total || target === from}>移到该位置</Button>
    </form>
    {error && <p className="mb-3 text-sm text-rose-300" role="alert">{error}</p>}
    {entries.isError && <Button variant="secondary" onClick={() => void Promise.all([
      client.invalidateQueries({ queryKey: collectionSummariesKey }), entries.refetch(),
    ])}>读取谱面顺序失败，点击重试</Button>}
    {entries.isPending && <p className="text-sm text-[var(--text-muted)]" role="status">正在读取谱面…</p>}
    {entries.data && <fieldset key={pageOffset} disabled={busy || entries.isFetching} className="min-h-0 space-y-1 overflow-y-auto rounded-md">
      <legend className="sr-only">选择要移动的谱面</legend>
      {entries.data.items.map((entry, index) => {
        const number = pageOffset + index + 1;
        const title = entry.title || (entry.beatmap_id ? `谱面 #${entry.beatmap_id}` : "未知谱面");
        const subtitle = [entry.artist, entry.difficulty_name].filter(Boolean).join(" · ");
        return <label key={entry.id} className="flex items-center gap-3 rounded-md border border-[var(--line-subtle)] px-3 py-2 text-sm has-[:checked]:border-[var(--theme-primary)] has-[:checked]:bg-[var(--surface-interactive)]">
          <input type="radio" name="collection-order-entry" aria-label={`第 ${number} 位 ${title} ${subtitle}`.trim()} className="accent-[var(--theme-primary)]" checked={selectedId === entry.id} onChange={() => { setSelectedId(entry.id); setPosition(String(number)); setError(null); }} />
          <span className="min-w-7 tabular-nums text-[var(--text-muted)]">{number}</span>
          <span className="min-w-0"><strong className="block truncate">{title}</strong><span className="block truncate text-xs text-[var(--text-muted)]">{subtitle}</span></span>
        </label>;
      })}
    </fieldset>}
  </AppDialog>;
}
