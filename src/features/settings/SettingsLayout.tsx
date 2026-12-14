import { SelectionIndicator } from "../../shared/components/SelectionIndicator";
import { MotionSurface } from "../../shared/components/MotionSurface";
import { RouteDialog } from "../../shared/components/RouteDialog";
import {
  SlidersHorizontal,
  Bug,
  User,
  Palette,
  Download,
  FolderOpen,
  Database,
  Film,
  Layers,
  Wrench,
  Info,
} from "lucide-react";
import { cn } from "../../shared/lib/cn";

const categories = [
  { id: "general", label: "常规", icon: SlidersHorizontal },
  { id: "logs", label: "日志与诊断", icon: Bug },
  { id: "account", label: "账户", icon: User },
  { id: "appearance", label: "外观", icon: Palette },
  { id: "online", label: "在线谱面", icon: Download },
  { id: "directories", label: "游戏目录", icon: FolderOpen },
  { id: "local-data", label: "本地数据", icon: Database },
  { id: "replay", label: "回放渲染", icon: Film },
  { id: "overlay", label: "游戏覆盖", icon: Layers },
  { id: "tools", label: "工具与缓存", icon: Wrench },
  { id: "about", label: "关于", icon: Info },
] as const;

export type SettingsCategory = typeof categories[number]["id"];

interface SettingsLayoutProps {
  children: React.ReactNode;
  activeCategory: SettingsCategory;
  onCategoryChange: (category: SettingsCategory) => void;
}

export function SettingsLayout({ children, activeCategory, onCategoryChange }: SettingsLayoutProps) {
  return (
    <RouteDialog closeLabel="关闭设置" title="设置">
      {/* 左侧导航栏 */}
      <aside className="flex w-56 shrink-0 flex-col border-r border-white/[0.08] bg-black/20">
        <div className="border-b border-white/[0.06] p-6">
          <h1 className="text-xl font-bold text-white">设置</h1>
        </div>

        <nav className="flex-1 overflow-y-auto p-3">
          <div className="space-y-1">
            {categories.map((category) => {
              const Icon = category.icon;
              const isActive = activeCategory === category.id;

              return (
                <button
                  aria-current={isActive ? "true" : undefined}
                  key={category.id}
                  onClick={() => onCategoryChange(category.id)}
                  className={cn(
                    "relative flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-sm font-medium transition-colors",
                    isActive
                      ? "bg-[var(--theme-primary)]/15 text-[var(--theme-primary)] shadow-sm"
                      : "text-slate-300 hover:bg-white/[0.05] hover:text-white"
                  )}
                  type="button"
                >
                  {isActive && <SelectionIndicator edge="left" group="settings-category" />}
                  <Icon className="size-4 shrink-0" />
                  <span className="truncate">{category.label}</span>
                </button>
              );
            })}
          </div>
        </nav>

      </aside>

      {/* 右侧内容区域 */}
      <main className="flex-1 overflow-y-auto">
        <MotionSurface changeKey={activeCategory} className="p-6" kind="section">
          {children}
        </MotionSurface>
      </main>
    </RouteDialog>
  );
}
