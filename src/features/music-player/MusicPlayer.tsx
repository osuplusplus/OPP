import * as Dialog from "@radix-ui/react-dialog";
import { useCallback, useEffect, useId, useRef, useState, type MouseEvent } from "react";
import {
  ArrowDownWideNarrow, ChevronDown, ChevronUp, Disc3, Maximize2, Minimize2, Minus,
  Pause, Pin, PinOff, Play, Plus, Repeat, Repeat1, Shuffle, SkipBack, SkipForward, Volume2, VolumeX, X,
} from "lucide-react";
import { TitleBarPanel, titleBarPanelTriggerClass } from "../../shared/components/TitleBarPanel";
import { Button } from "../../shared/components/ui";
import type { MusicMode, MusicQueueRequest } from "../../shared/types/music";
import { MusicCover, MusicProgress, MusicSlider } from "./MusicPlayback";
import { MusicQueue } from "./MusicQueue";
import { musicApi, musicError, useMusicControls } from "./api";
import type { StageMusicSource } from "./stageMusicSource";
import "./musicPlayer.css";

const modes = {
  sequential: { label: "顺序播放", Icon: ArrowDownWideNarrow },
  repeat_all: { label: "列表循环", Icon: Repeat },
  repeat_one: { label: "单曲循环", Icon: Repeat1 },
  shuffle: { label: "随机播放", Icon: Shuffle },
};

const volumePercent = (volume: number) => `${Math.round(volume * 100)}%`;

export function MusicPlayer({ mini = false, stageSource }: { mini?: boolean; stageSource?: StageMusicSource | null }) {
  const state = useMusicControls();
  const queueId = useId();
  const [expanded, setExpanded] = useState(false);
  const [opened, setOpened] = useState(false);
  const [pinned, setPinned] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const previousVolume = useRef(0);
  const [source, setSource] = useState("all");
  const [collections, setCollections] = useState<{ id: string; name: string }[]>([]);
  const available = musicApi.available();
  const { current } = state;
  const artwork = useMusicArtwork(current?.id, mini || expanded);
  const report = useCallback((message: string) => setError(message), []);
  const run = async (action: () => Promise<unknown>) => {
    setError(null);
    setBusy(true);
    try { await action(); }
    catch (error) { report(musicError(error)); }
    finally { setBusy(false); }
  };

  useEffect(() => {
    let active = true;
    let dispose: (() => void) | undefined;
    void musicApi.onWindowError((message) => {
      if (active) { report(message); setBusy(false); }
    }).then((stop) => { if (active) dispose = stop; else stop(); })
      .catch((error) => { if (active) report(musicError(error)); });
    return () => { active = false; dispose?.(); };
  }, [report]);

  useEffect(() => {
    if (!mini) return;
    let active = true;
    void musicApi.ready().then((session) => {
      if (active) setPinned(session.pinned ?? true);
    }).catch((error) => { if (active) report(musicError(error)); });
    return () => { active = false; };
  }, [mini, report]);

  useEffect(() => {
    if (!expanded || mini || !available) return;
    let active = true;
    void musicApi.collections().then((result) => {
      if (active) setCollections(result.folders);
    }).catch((error) => { if (active) report(musicError(error)); });
    return () => { active = false; };
  }, [expanded, mini, available, report]);

  const toggleMiniQueue = () => void run(async () => {
    if (expanded) {
      setExpanded(false);
      try { await musicApi.layout(false, pinned); }
      catch (error) {
        setExpanded(true);
        throw error;
      }
      return;
    }
    await musicApi.layout(true, pinned);
    setOpened(true);
    setExpanded(true);
  });

  const { client, resourceId, query } = stageSource ?? {};
  const selectedSource = (source === "results" && !query)
    || (source.startsWith("collection:") && !collections.some((folder) => `collection:${folder.id}` === source))
    ? "all"
    : source;
  const playSource = () => {
    const request: MusicQueueRequest = selectedSource === "results" ? { query }
      : selectedSource.startsWith("collection:") ? { collection_id: selectedSource.slice("collection:".length) }
      : selectedSource === "stable" || selectedSource === "lazer" ? { client: selectedSource } : {};
    void run(() => musicApi.setQueue(request));
  };
  const dragMini = (event: MouseEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as Element).closest("button, input, select, .music-progress, .music-mini-actions")) return;
    event.preventDefault();
    void musicApi.drag().catch((error) => report(musicError(error)));
  };

  const controlsDisabled = busy || !available;
  const transport = (
    <div className="music-transport" role="group" aria-label="播放控制">
      <button type="button" aria-label="上一首" title="上一首" disabled={!state.total || controlsDisabled} onClick={() => void run(() => musicApi.control({ action: "previous" }))}><SkipBack /></button>
      <button type="button" className="music-play" aria-label={state.playing ? "暂停音乐" : "播放音乐"} title={state.playing ? "暂停音乐" : "播放音乐"} disabled={controlsDisabled} onClick={() => void run(() => state.total ? musicApi.control({ action: "toggle" }) : musicApi.setQueue(resourceId ? { client, resource_id: resourceId } : {}))}>
        <span className="music-play-glyph">{state.playing ? <Pause /> : <Play />}</span>
      </button>
      <button type="button" aria-label="下一首" title="下一首" disabled={!state.total || controlsDisabled} onClick={() => void run(() => musicApi.control({ action: "next" }))}><SkipForward /></button>
    </div>
  );
  const { Icon: ModeIcon } = modes[state.mode];
  const modeControl = (
    <div className="music-mode">
      <ModeIcon aria-hidden="true" />
      <select aria-label="播放方式" value={state.mode} disabled={controlsDisabled} onChange={(event) => {
        const mode = event.target.value as MusicMode;
        void run(() => musicApi.control({ action: "mode", mode }));
      }}>
        {Object.entries(modes).map(([mode, { label }]) => <option key={mode} value={mode}>{label}</option>)}
      </select>
    </div>
  );
  const volumeControl = (
    <div className="music-volume">
      <button type="button" aria-label={state.volume > 0 ? "静音" : "取消静音"} title={state.volume > 0 ? "静音" : "取消静音"} disabled={controlsDisabled} onClick={() => {
        if (state.volume > 0) previousVolume.current = state.volume;
        void run(() => musicApi.control({ action: "volume", value: state.volume > 0 ? 0 : previousVolume.current || .65 }));
      }}>{state.volume > 0 ? <Volume2 /> : <VolumeX />}</button>
      <MusicSlider
        label="音乐音量"
        value={state.volume}
        max={1}
        step={.01}
        disabled={!available}
        format={volumePercent}
        onCommit={(value) => {
          setError(null);
          return musicApi.control({ action: "volume", value });
        }}
        onError={report}
      />
    </div>
  );
  const noticeText = error || state.notice || (mini && state.background_tasks > 0 ? `${state.background_tasks} 项后台任务继续运行` : null);
  const notice = noticeText && <p className="music-notice" role={error ? "alert" : "status"} title={noticeText}>{noticeText}</p>;

  if (mini) {
    return (
      <section className={`music-player music-mini${expanded ? " is-expanded" : ""}`} aria-label="迷你音乐播放器">
        <div className="music-now" onMouseDown={dragMini}>
          <MusicCover source={artwork} />
          <div className="music-copy"><strong title={current?.title}>{current?.title || "本地音乐"}</strong><span>{current?.artist || "暂无播放曲目"}</span></div>
          {transport}
          <div className="music-mini-actions">
            <button type="button" aria-label={pinned ? "取消置顶" : "窗口置顶"} aria-pressed={pinned} onClick={() => void run(async () => { await musicApi.layout(expanded, !pinned); setPinned(!pinned); })}>{pinned ? <Pin /> : <PinOff />}</button>
            <button type="button" aria-label="恢复完整界面" onClick={() => void run(() => musicApi.mode(false))}><Maximize2 /></button>
            <button type="button" aria-label="收起到托盘" onClick={() => void run(musicApi.hide)}><Minus /></button>
            <button type="button" aria-label="退出播放器" onClick={() => void run(musicApi.exit)}><X /></button>
          </div>
          <button type="button" className="music-list-toggle" aria-label={expanded ? "收起播放列表" : "展开播放列表"} aria-controls={queueId} aria-expanded={expanded} disabled={busy} onClick={toggleMiniQueue}>{expanded ? <ChevronUp /> : <ChevronDown />}</button>
          <MusicProgress onError={report} />
        </div>
        {notice}
        <div className="music-expanded opp-motion-menu" data-state={expanded ? "open" : "closed"} data-opp-motion="menu" id={queueId} aria-hidden={!expanded} inert={!expanded}>
          {opened && <><div className="music-options">{modeControl}{volumeControl}</div><MusicQueue state={state} onError={report} /></>}
        </div>
      </section>
    );
  }

  return (
    <Dialog.Root open={expanded} onOpenChange={setExpanded}>
      <Dialog.Trigger asChild>
        <button
          type="button"
          className={`music-trigger ${titleBarPanelTriggerClass}`}
          aria-label="本地谱面播放器"
          aria-description={current ? `${state.playing ? "正在播放" : "当前曲目"}：${current.title}` : undefined}
          title={current ? `${state.playing ? "正在播放" : "当前曲目"}：${current.title}` : "本地谱面播放器"}
          data-playing={state.playing}
        >
          <Disc3 size={18} aria-hidden="true" />
          {state.playing && <span className="music-trigger-playing" aria-hidden="true" />}
        </button>
      </Dialog.Trigger>
      <TitleBarPanel open={expanded} className="music-center" scrimClassName="music-scrim" onOpenAutoFocus={(event) => {
        event.preventDefault();
        if (event.currentTarget instanceof HTMLElement) event.currentTarget.focus({ preventScroll: true });
      }}>
        <header className="music-center-header">
          <span className="music-center-icon" aria-hidden="true"><Disc3 size={20} /></span>
          <Dialog.Title className="min-w-0 flex-1 truncate text-base font-semibold">本地谱面播放器</Dialog.Title>
          <Dialog.Description className="sr-only">播放本地谱面音乐，调整播放方式和管理队列</Dialog.Description>
          <Button type="button" className="music-header-action" aria-label="切换迷你播放器" title="切换迷你播放器" size="icon" variant="ghost" disabled={controlsDisabled} onClick={() => void run(() => musicApi.mode(true))}><Minimize2 size={17} /></Button>
          <Dialog.Close asChild><Button type="button" className="music-header-action" aria-label="关闭播放器" size="icon" variant="ghost"><X size={17} /></Button></Dialog.Close>
        </header>
        <div className="music-player music-full">
          <section className="music-card" aria-label="当前曲目">
            <div className="music-now">
              <div className="music-record" aria-hidden="true"><MusicCover source={artwork} /></div>
              <div className="music-copy">
                {current && <span className="music-playback-status">{state.playing ? "正在播放" : "已暂停"}</span>}
                <strong title={current?.title}>{current?.title || "暂无播放曲目"}</strong>
                <span title={current?.artist}>{current?.artist || "选择歌曲来源开始播放"}</span>
              </div>
            </div>
            <div className="music-deck">
              <MusicProgress onError={report} />
              <div className="music-deck-controls">{modeControl}{transport}{volumeControl}</div>
            </div>
          </section>
          {notice}
          {available ? (
            <section className="music-library" aria-label="本地谱库和队列">
              <div className="music-sources">
                <div className="music-source-picker">
                  <label htmlFor={queueId}>歌曲来源</label>
                  <div className="music-source-inputs">
                    <select id={queueId} value={selectedSource} onChange={(event) => setSource(event.target.value)}>
                      <option value="all">全部本地谱库</option>
                      <option value="stable">Stable 谱库</option>
                      <option value="lazer">lazer 谱库</option>
                      {query && <option value="results">当前搜索与筛选结果</option>}
                      {collections.map((folder) => <option value={`collection:${folder.id}`} key={folder.id}>收藏夹 · {folder.name}</option>)}
                    </select>
                    <button type="button" className="music-source-play" disabled={busy} onClick={playSource} aria-label="播放所选来源"><Play />播放</button>
                  </div>
                </div>
                {resourceId && <button type="button" className="music-append" disabled={busy} onClick={() => void run(() => musicApi.setQueue({ client, resource_id: resourceId, append: true }))} aria-label="将当前谱面加入播放列表"><Plus />加入当前谱面</button>}
              </div>
              <MusicQueue state={state} onError={report} busy={busy} />
            </section>
          ) : <p className="music-empty">请在 OPP 桌面应用中使用本地播放器。</p>}
        </div>
      </TitleBarPanel>
    </Dialog.Root>
  );
}

function useMusicArtwork(id: string | undefined, visible: boolean) {
  const [cover, setCover] = useState<{ id: string; source: string | null } | null>(null);
  const covered = cover?.id === id;
  useEffect(() => {
    if (!id || !visible || covered) return;
    let active = true;
    void musicApi.artwork(id).then((source) => {
      if (active) setCover({ id, source });
    }).catch(() => {});
    return () => { active = false; };
  }, [id, visible, covered]);
  return covered ? cover?.source ?? null : null;
}
