import type { CollectionClientPresence, CollectionPresence } from "../../shared/types/osu";

const labels: Record<CollectionPresence, string> = {
  present: "已有",
  different: "未匹配",
  missing: "未匹配",
  pending: "未确认",
  unchecked: "未确认",
  unavailable: "未确认",
};

const descriptions: Record<CollectionPresence, string> = {
  present: "找到名称和谱面一致的收藏夹。",
  different: "找到同名收藏夹，但谱面不完全一致。",
  missing: "未找到同名收藏夹。",
  pending: "尚未找到同名收藏夹，OPP 有待写回的改动。",
  unchecked: "暂无法确认，可重新读取收藏或检查是否有未下载的谱面。",
  unavailable: "客户端目录不可用，可在设置中检查路径。",
};

export function CollectionPresenceBadges({ id, presence }: { id?: string; presence?: CollectionClientPresence }) {
  return <span className="collection-presence" id={id}>
    {(["stable", "lazer"] as const).map((client) => {
      const label = client === "stable" ? "Stable" : "lazer";
      const status = presence?.[client] ?? "unchecked";
      const context = client === "lazer" && ["present", "different", "missing"].includes(status) ? "以最近一次读取为准。" : "";
      return <span key={client} className="collection-presence-badge" data-status={status} title={`${label}：${descriptions[status]}${context}`}>
        <b>{label}</b>{labels[status]}
      </span>;
    })}
  </span>;
}
