import { useCallback, useEffect, useRef, useState } from "react";
import { normalizePreviewUrl } from "./filters";

/**
 * osu! 试听播放。
 *
 * 项目里此前有三处各自 `new Audio()` 的实现（在线谱面页、相似谱面页、mania 相似页），
 * 每次都要重复处理「切歌先停上一首」「播放结束复位」「加载失败提示」。
 * 这里抽成一处，新的调用方直接复用，不必再抄一遍。
 *
 * 同一时刻只允许一首在播——试听是"挑谱面"的辅助手段，多首混播没有意义。
 */
export function useAudioPreview(volume: number) {
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const [playingId, setPlayingId] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  const level = Math.min(1, Math.max(0, volume / 100));

  const stop = useCallback(() => {
    audioRef.current?.pause();
    audioRef.current = null;
    setPlayingId(null);
  }, []);

  /** 播放 / 暂停某个谱面集。`id` 用 beatmapset id，便于界面标出正在播的那一行。 */
  const toggle = useCallback(
    (id: number, rawUrl: string | undefined) => {
      setError(null);
      if (playingId === id) {
        stop();
        return;
      }
      const url = normalizePreviewUrl(rawUrl);
      if (!url) {
        setError("该谱面没有可用试听音频。");
        return;
      }
      audioRef.current?.pause();
      const audio = new Audio(url);
      audio.volume = level;
      audioRef.current = audio;
      setPlayingId(id);
      // 回调里比对 audioRef，避免旧音频的 ended 事件把新音频的状态清掉。
      audio.onended = () => {
        if (audioRef.current === audio) setPlayingId(null);
      };
      audio.onerror = () => {
        if (audioRef.current !== audio) return;
        setPlayingId(null);
        setError("试听加载失败，请稍后重试。");
      };
      void audio.play().catch(() => {
        if (audioRef.current !== audio) return;
        setPlayingId(null);
        setError("无法播放试听，请稍后重试。");
      });
    },
    [level, playingId, stop],
  );

  // 音量设置改变时同步到正在播放的音频。
  useEffect(() => {
    if (audioRef.current) audioRef.current.volume = level;
  }, [level]);

  // 组件卸载（比如关闭面板）时停止播放，否则音频会在后台继续响。
  useEffect(() => () => {
    audioRef.current?.pause();
    audioRef.current = null;
  }, []);

  return { playingId, error, toggle, stop, clearError: () => setError(null) };
}
