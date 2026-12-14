use serde::Serialize;

/// 歌单里的一首歌，已完成外部字段到内部语义的转换。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MusicPlaylistTrack {
    /// 来源平台的数字曲目 ID。来源未提供时为 0。
    pub song_id: u64,
    pub title: String,
    /// 多歌手以 `" / "` 连接，与前端 `splitArtists` 的约定一致。
    pub artist: String,
    pub album: String,
    /// 时长（毫秒）。部分老歌曲可能缺失，缺失时为 0。
    pub duration_ms: u64,
    /// 来源平台提供的曲目标题别名。
    #[serde(default)]
    pub title_aliases: Vec<String>,
    /// 来源平台提供的歌手别名。
    #[serde(default)]
    pub artist_aliases: Vec<String>,
}

/// 一次歌单拉取的完整结果。
#[derive(Debug, Clone, Serialize)]
pub struct MusicPlaylist {
    pub playlist_id: String,
    pub name: String,
    pub cover_url: Option<String>,
    /// 歌单声明的曲目总数，与 `tracks.len()` 的差值即不可用曲目。
    pub total: usize,
    /// 来源计入总数但无法导入的曲目数。
    pub unavailable_count: usize,
    /// 顺序与歌单页面一致。
    pub tracks: Vec<MusicPlaylistTrack>,
}
