import { osuUserUrl } from "../shared/lib/osuUrl";
import { Fragment, useEffect, useRef } from "react";
import { ExternalLink, Settings } from "lucide-react";
import { NavLink, useLocation } from "react-router-dom";
import type { OwnProfile } from "../shared/types/osu";
import { cn } from "../shared/lib/cn";
import { SelectionIndicator } from "../shared/components/SelectionIndicator";
import { Avatar } from "../shared/components/Avatar";
import { Skeleton } from "../shared/components/ui";
import { desktopApi } from "../shared/lib/tauri";
import { GameLauncher } from "./GameLauncher";
import { sidebarGroups, toolsFeature, type SidebarFeature } from "./sidebarNavigation";

function NavItem({ to, label, icon: Icon, emphasis, onboarding }: SidebarFeature) {
  const location = useLocation();
  // Only the data center has nested navigation.  Using prefix matching for
  // every item made “截图与回放” remain selected on /local/media/render.
  const active = location.pathname === to || (to === "/data" && location.pathname.startsWith("/data/"));
  const linkRef = useRef<HTMLAnchorElement>(null);

  useEffect(() => {
    if (!active) return;
    const frame = window.requestAnimationFrame(() => linkRef.current?.scrollIntoView?.({ block: "nearest" }));
    return () => window.cancelAnimationFrame(frame);
  }, [active]);

  return (
    <NavLink
      className={cn(
        "opp-nav-item group flex min-h-10 items-center gap-3 px-3 text-[13px] font-medium text-slate-400 outline-none hover:bg-[var(--surface-interactive)] hover:text-slate-100 focus-visible:ring-2 focus-visible:ring-[var(--theme-primary)]",
        emphasis && "min-h-11",
        active && "text-white",
      )}
      end={to !== "/data"}
      data-onboarding={onboarding}
      ref={linkRef}
      to={to}
    >
      {active && <SelectionIndicator edge="left" group={to === "/tools" || to === "/settings" ? "sidebar-tools" : "sidebar-pages"} />}
      {emphasis ? (
        <span className={cn("grid size-7 shrink-0 place-items-center", emphasis === "beatmaps" ? "text-cyan-200" : emphasis === "similar" ? "text-violet-200" : "text-pink-200")}>
          <Icon className="size-4" />
        </span>
      ) : <Icon className="size-4 shrink-0" />}
      <span className={cn("min-w-0 flex-1 truncate", emphasis && "font-semibold")}>{label}</span>
    </NavLink>
  );
}

function NavGroup({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <section className="mt-5 first:mt-0">
      <p className="mb-1.5 px-2.5 text-[9px] font-bold uppercase tracking-[0.2em] text-slate-600">{label}</p>
      <div className="space-y-0.5">{children}</div>
    </section>
  );
}

export function Sidebar({ profile, loading, hiddenFeatures = [] }: { profile?: OwnProfile; loading: boolean; hiddenFeatures?: string[] }) {
  const hidden = new Set(hiddenFeatures);
  return (
    <aside className="fixed bottom-0 left-0 top-[var(--titlebar-height)] z-40 flex w-[var(--sidebar-width)] flex-col overflow-hidden border-r border-[var(--line-subtle)] bg-[var(--surface-sidebar)] px-3 pb-3 pt-4">
      <nav aria-label="主导航" className="min-h-0 flex-1 overflow-y-auto pr-1">
        {sidebarGroups.map(({ label, sections }) => {
          const visible = sections.map(({ items, onboarding }) => ({ items: items.filter(({ to }) => !hidden.has(to)), onboarding })).filter(({ items }) => items.length);
          if (!visible.length) return null;
          return <NavGroup key={label} label={label}>
            {visible.map(({ items, onboarding }) => {
              const links = items.map((item) => <NavItem key={item.to} {...item} />);
              return onboarding ? <div key={onboarding} data-onboarding={onboarding}>{links}</div> : <Fragment key={items[0].to}>{links}</Fragment>;
            })}
          </NavGroup>;
        })}
      </nav>
      <GameLauncher />
      <div className="mt-2 shrink-0">{!hidden.has(toolsFeature.to) && <NavItem {...toolsFeature} />}<NavItem icon={Settings} label="设置" onboarding="settings" to="/settings" />{loading ? <div className="mt-2 flex items-center gap-3 px-2 py-1"><Skeleton className="size-8 rounded-lg" /><Skeleton className="h-3 w-20" /></div> : profile ? <div className="mt-2 flex items-center gap-3 border-t border-white/[0.06] px-2 pt-3"><Avatar className="size-8 rounded-lg border border-white/10" profile={profile} /><div className="min-w-0 flex-1"><p className="truncate text-xs font-semibold text-white">{profile.username}</p></div><button aria-label="在浏览器中打开个人主页" className="grid size-8 shrink-0 place-items-center rounded-md text-slate-500 transition-colors hover:bg-white/[0.06] hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--theme-primary)]" onClick={() => void desktopApi.openExternal(osuUserUrl(profile.id))} title="在浏览器中打开个人主页" type="button"><ExternalLink className="size-3.5" /></button></div> : null}</div>
    </aside>
  );
}
