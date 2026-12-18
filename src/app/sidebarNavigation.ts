import {
  Activity, Brain, Database, Film, Heart, Image, ListMusic, Map, Music2, PackageOpen, Palette,
  ScanSearch, Trophy, Users, WandSparkles, Wrench, type LucideIcon,
} from "lucide-react";

export interface SidebarFeature {
  to: string;
  label: string;
  icon: LucideIcon;
  emphasis?: "beatmaps" | "similar" | "trainer";
  onboarding?: string;
}

interface SidebarGroup {
  label: string;
  sections: { items: SidebarFeature[]; onboarding?: string }[];
}

export const sidebarGroups: SidebarGroup[] = [
  { label: "核心功能", sections: [
    { onboarding: "online-and-collections", items: [
      { to: "/online/beatmaps", label: "在线谱面", icon: Music2, emphasis: "beatmaps" },
      { to: "/playlist-import", label: "歌单导入", icon: ListMusic, emphasis: "beatmaps" },
      { to: "/collections", label: "谱面收藏夹", icon: Heart, emphasis: "beatmaps" },
      { to: "/beatmaphub", label: "BeatmapHub", icon: PackageOpen, emphasis: "beatmaps" },
    ] },
    { items: [
      { to: "/online/similar", label: "相似谱面", icon: ScanSearch, emphasis: "similar", onboarding: "similar-beatmaps" },
      { to: "/skill-analysis", label: "技能分析", icon: Brain, emphasis: "similar", onboarding: "skill-analysis" },
      { to: "/career", label: "生涯动态", icon: Activity, emphasis: "trainer" },
      { to: "/community/tournaments", label: "比赛公告", icon: Trophy, emphasis: "trainer" },
      { to: "/community/lobbies", label: "约玩大厅", icon: Users, emphasis: "trainer" },
      { to: "/trainer", label: "谱面练习生成器", icon: WandSparkles, emphasis: "trainer", onboarding: "trainer" },
    ] },
  ] },
  { label: "资料与资源", sections: [
    { items: [{ to: "/data", label: "数据中心", icon: Database, onboarding: "data-center" }] },
    { onboarding: "local-resources", items: [
      { to: "/local/maps", label: "本地谱面", icon: Map },
      { to: "/local/skins", label: "本地皮肤", icon: Palette },
      { to: "/local/media", label: "截图与回放", icon: Image },
    ] },
  ] },
  { label: "创作与工具", sections: [
    { items: [{ to: "/local/media/render", label: "回放渲染", icon: Film, onboarding: "replay-render" }] },
  ] },
];

export const toolsFeature: SidebarFeature = { to: "/tools", label: "工具集合", icon: Wrench, onboarding: "tools" };
