//! 图池领域模型与面向前端的序列化契约。
pub(crate) use opp_core::domain::{TournamentInfo, TournamentMod, TournamentPoolRef};

use serde::Serialize;

/// RomAI 段位表：按 ELO 升序排列的（段位 ID、门槛）分段。
/// 门槛与 romai.dev 图池页一致（Candidate 覆盖 1400 以下全部，
/// 数据集最低约 983；其余按百分位分段，已对照全量 1336 池计数校验）。
pub const ROMAI_TIERS: [(&str, i32); 8] = [
    ("candidate", 0),
    ("silver", 1400),
    ("gold", 1500),
    ("platinum", 1600),
    ("diamond", 1700),
    ("atomos", 1800),
    ("cosmic", 1900),
    ("quantum", 2000),
];

/// 由 ELO 推导 RomAI 段位 ID：返回不超过该 ELO 的最高门槛段位。
pub fn romai_tier(elo: i32) -> &'static str {
    ROMAI_TIERS
        .iter()
        .rev()
        .find(|(_, floor)| elo >= *floor)
        .map(|(id, _)| *id)
        .unwrap_or(ROMAI_TIERS[0].0)
}

/// 补全后的谱面展示资料，来自 osu! 官方接口或 Nerinyan 镜像。
#[derive(Debug, Clone, Serialize)]
pub struct TournamentBeatmap {
    pub beatmapset_id: i32,
    pub title: String,
    pub artist: String,
    pub creator: String,
    pub difficulty_name: String,
    /// 谱面 MD5 校验和，用于收藏夹候选与本地文件匹配。
    pub checksum: Option<String>,
    /// 谱集是否被作者禁用下载，保存快照时用于标记不可下载的图位。
    pub download_disabled: bool,
    /// 接口返回的原始谱面 JSON，随图池快照原样落盘，重启后无需重新请求。
    pub metadata: serde_json::Value,
}

/// 图池中的单个图位：谱面 ID 加选图信息，谱面资料在补全阶段回填。
#[derive(Debug, Clone, Serialize)]
pub struct TournamentPoolEntry {
    pub beatmap_id: i32,
    /// 图位组别（NM/HD/LZ 等），与 `position` 的组合在池内必须唯一。
    pub selection_type: String,
    /// 同一类型内的序号，从 1 开始，0 视为非法。
    pub position: u32,
    /// 星域杯的实际 Mods，空数组表示未指定 Mods。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mods: Option<Vec<TournamentMod>>,
    /// 选图人 ID（rino 接口提供），仅作展示。
    pub selected_by: Option<String>,
    /// 选图人用户名，展示时优先于 `selected_by`。
    pub selected_by_name: Option<String>,
    pub comment: String,
    /// 是否为自定义图位（对应 rino 上游的 `isCustome` 字段）。
    pub is_custom: bool,
    /// 是否为原图位（对应 rino 上游的 `isOrigin` 字段）。
    pub is_original: bool,
    /// 补全成功后的谱面资料。
    pub beatmap: Option<TournamentBeatmap>,
    /// 补全失败的错误消息，前端据此提示刷新重试。
    pub resolution_error: Option<String>,
}

/// 一个完整图池：来源引用、标题、比赛信息与全部图位。
#[derive(Debug, Clone, Serialize)]
pub struct TournamentPool {
    pub reference: TournamentPoolRef,
    pub title: String,
    /// `flatten` 把比赛信息平铺到图池顶层，与前端展示契约保持一致。
    #[serde(flatten)]
    pub info: TournamentInfo,
    pub entries: Vec<TournamentPoolEntry>,
}

/// 显式同步的结果：目标收藏夹 ID、同步后的条目数与解析出的图池。
#[derive(Debug, Serialize)]
pub struct TournamentPoolSyncResult {
    pub folder_id: String,
    pub entry_count: usize,
    pub pool: TournamentPool,
}

/// 打开图池的结果：`existing` 为 `true` 表示命中已关联的本地文件夹，未发起网络请求。
#[derive(Serialize)]
pub struct PoolOpenResult {
    pub folder_id: String,
    pub existing: bool,
}
