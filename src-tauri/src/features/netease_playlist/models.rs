use serde::Serialize;

/// 歌单里的一首歌，已完成外部字段到内部语义的转换。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NeteaseTrack {
    /// 网易云歌曲 ID，用于回查与去重。
    pub song_id: u64,
    pub title: String,
    /// 多歌手以 `" / "` 连接，与前端 `splitArtists` 的约定一致。
    pub artist: String,
    pub album: String,
    /// 时长（毫秒）。部分老歌曲可能缺失，缺失时为 0。
    pub duration_ms: u64,
    /// 曲目标题别名（来自网易云 `alia`/`alias`/`tns`/`transNames`，已清洗去重）。
    #[serde(default)]
    pub title_aliases: Vec<String>,
    /// 歌手别名（来自网易云 `ar[].alias`/`artists[].alias`/`trans`，已清洗去重）。
    #[serde(default)]
    pub artist_aliases: Vec<String>,
}

/// 一次歌单拉取的完整结果。
#[derive(Debug, Clone, Serialize)]
pub struct NeteasePlaylist {
    pub playlist_id: String,
    pub name: String,
    pub cover_url: Option<String>,
    /// 歌单声明的曲目总数，与 `tracks.len()` 的差值即不可用曲目。
    pub total: usize,
    /// 已下架或无版权的曲目数量；它们拿不到详情，但仍占 `trackIds` 的位置。
    pub unavailable_count: usize,
    /// 顺序与歌单页面一致。
    pub tracks: Vec<NeteaseTrack>,
}
