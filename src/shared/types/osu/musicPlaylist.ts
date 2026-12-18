/** 由后端从来源歌单归一后的曲目。 */
export interface MusicPlaylistTrack {
  song_id: number;
  title: string;
  /** 多歌手以 " / " 连接，可直接交给 playlistModel 的 splitArtists。 */
  artist: string;
  album: string;
  duration_ms: number;
  /** 曲目标题别名（译名/副题/原语名，已清洗去重）。 */
  title_aliases?: string[];
  /** 歌手别名（罗马字/英文/日文原名，已清洗去重）。 */
  artist_aliases?: string[];
}

export interface MusicPlaylist {
  playlist_id: string;
  name: string;
  cover_url: string | null;
  /** 歌单声明的曲目总数。 */
  total: number;
  /** 下架或无版权、拿不到详情的曲目数。 */
  unavailable_count: number;
  /** 顺序与歌单页面一致。 */
  tracks: MusicPlaylistTrack[];
}

export type NeteasePlaylist = MusicPlaylist;
export type NeteasePlaylistTrack = MusicPlaylistTrack;
