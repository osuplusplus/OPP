import { memo, useEffect, useRef, useState } from "react";
import { AudioLines, ListMusic, Play, Search, Trash2, X } from "lucide-react";
import { musicApi, musicError } from "./api";
import type { MusicQueuePage, MusicState } from "../../shared/types/music";

const ROW = 48;
const PAGE = 50;
export const MusicQueue = memo(function MusicQueue({ state, onError, busy = false }: { state: MusicState; onError: (message: string) => void; busy?: boolean }) {
  const [search, setSearch] = useState("");
  const [view, setView] = useState({ query: "", offset: 0 });
  const [loaded, setLoaded] = useState<{ data: MusicQueuePage; offset: number; query: string } | null>(null);
  const page = loaded?.offset === view.offset && loaded.query === view.query && loaded.data.version === state.queue_version ? loaded.data : null;
  // Keep the scroll extent while the next page is loading; removing it resets scrollTop to zero.
  const total = page?.total ?? (view.query && loaded?.query === view.query ? loaded.data.total : state.total);
  const scroll = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const timer = window.setTimeout(() => { setView({ query: search, offset: 0 }); if (scroll.current) scroll.current.scrollTop = 0; }, 180);
    return () => window.clearTimeout(timer);
  }, [search]);
  useEffect(() => {
    let active = true;
    void musicApi.queue(view.offset, PAGE + 12, view.query).then((result) => {
      if (!active || result.version < state.queue_version) return;
      if (view.offset >= result.total && view.offset > 0) {
        const offset = Math.floor(Math.max(0,result.total - 1) / PAGE) * PAGE;
        setView({ ...view, offset });
        if (scroll.current) scroll.current.scrollTop = offset * ROW;
      } else setLoaded({ data: result, ...view });
    })
      .catch((error) => { if (active) onError(musicError(error)); });
    return () => { active = false; };
  }, [view, state.queue_version, onError]);
  const run = (action: "select" | "remove", id: string) => { void musicApi.control({ action, id }).catch((error) => onError(musicError(error))); };
  return <div className="music-queue">
    <div className="music-queue-heading">
      <h3>播放列表 <span>{state.total.toLocaleString()} 首</span></h3>
      <button type="button" aria-label="清空播放列表" title="清空播放列表" disabled={!state.total || busy} onClick={() => void musicApi.control({ action: "clear" }).catch((e) => onError(musicError(e)))}><Trash2 /></button>
    </div>
    <div className="music-search">
      <Search aria-hidden="true" />
      <input type="text" aria-label="搜索播放列表" placeholder="搜索歌名、艺术家" value={search} onChange={(event) => setSearch(event.target.value)} />
      {search && <button type="button" aria-label="清除搜索" title="清除搜索" onClick={() => setSearch("")}><X /></button>}
    </div>
    <div className="music-queue-scroll" ref={scroll} onScroll={(event) => {
      const offset = Math.floor(event.currentTarget.scrollTop / ROW / PAGE) * PAGE;
      if (offset !== view.offset) setView({ ...view, offset });
    }}>
      {total > 0 ? <div style={{ height: total * ROW, position: "relative" }}>
        <div style={{ position: "absolute", top: view.offset * ROW, width: "100%" }}>
          {page?.items.map((track) => {
            const current = state.current?.id === track.id;
            return (
              <div className={`music-queue-row${current ? " is-current" : ""}`} key={track.id}>
                <button type="button" className="music-track-pick" disabled={busy} onClick={() => run("select", track.id)} aria-label={`播放 ${track.title}`} aria-current={current ? "true" : undefined}>
                  <span className="music-track-icon" aria-hidden="true">{current && state.playing ? <AudioLines /> : <Play />}</span>
                  <span><strong title={track.title}>{track.title}</strong><small>{track.artist} · {track.clients.join(" / ")}</small></span>
                </button>
                <button type="button" aria-label={`移除 ${track.title}`} title="从播放列表移除" disabled={busy} onClick={() => run("remove", track.id)}><X /></button>
              </div>
            );
          })}
        </div>
      </div> : <p className="music-empty"><ListMusic aria-hidden="true" />{!page ? "正在读取播放列表…" : state.total ? "没有匹配的歌曲" : "播放列表为空"}</p>}
    </div>
  </div>;
}, (a, b) => a.onError === b.onError && a.busy === b.busy && a.state.playing === b.state.playing && a.state.queue_version === b.state.queue_version && a.state.total === b.state.total && a.state.current?.id === b.state.current?.id);
