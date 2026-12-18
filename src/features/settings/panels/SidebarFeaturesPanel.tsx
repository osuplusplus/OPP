import { sidebarGroups, toolsFeature } from "../../../app/sidebarNavigation";
import { Button, Card, SectionTitle } from "../../../shared/components/ui";

export function SidebarFeaturesPanel({ hidden, busy, onChange }: {
  hidden: string[];
  busy: boolean;
  onChange: (hidden: string[]) => void;
}) {
  return <Card className="p-6">
    <div className="flex flex-wrap items-start justify-between gap-3">
      <SectionTitle title="功能自定义" description="勾选要显示在左侧导航栏的功能。隐藏后仍可通过其他入口打开对应页面。" />
      <Button size="sm" variant="secondary" disabled={busy || !hidden.length} onClick={() => onChange([])}>全部显示</Button>
    </div>
    <div className="mt-5 space-y-4">
      {sidebarGroups.map(({ label, sections }, index) => {
        const features = sections.flatMap(({ items }) => items);
        if (index === sidebarGroups.length - 1) features.push(toolsFeature);
        return <fieldset key={label} disabled={busy} className="space-y-2">
          <legend className="text-sm font-medium text-[var(--text-muted)]">{label}</legend>
          <div className="grid gap-2 lg:grid-cols-2 2xl:grid-cols-3">
            {features.map(({ to, label, icon: Icon }) => <label key={to} className="flex items-center gap-2 rounded-lg border border-[var(--line-subtle)] px-3 py-2 text-sm has-[:disabled]:opacity-60">
              <input type="checkbox" checked={!hidden.includes(to)} onChange={(event) => onChange(event.target.checked ? hidden.filter((route) => route !== to) : [...hidden, to])} className="accent-[var(--theme-primary)]" />
              <Icon aria-hidden="true" className="size-4 shrink-0 text-[var(--text-muted)]" />
              {label}
            </label>)}
          </div>
        </fieldset>;
      })}
    </div>
  </Card>;
}
