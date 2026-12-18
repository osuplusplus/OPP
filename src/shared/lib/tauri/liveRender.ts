import type { FfmpegStatusInfo, OsuClient } from "../../types/osu";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { call, isTauri } from "./invoke";

export type LiveEncoderId = "x264" | "x265" | "nvenc" | "hevc_nvenc";
/** 导出弹窗的编码器选择:auto = 优先 HEVC NVENC → H.264 NVENC → x264。 */
export type LiveEncoderChoice = LiveEncoderId | "auto";

export interface LiveEncoderCapability {
  id: LiveEncoderId;
  codec: string;
  media: "h264" | "hevc";
  hardware: boolean;
  available: boolean;
}

export interface LiveEncoderProbe {
  ffmpegAvailable: boolean;
  /** libx265 或 hevc_nvenc 任一可用。 */
  hevcAvailable: boolean;
  /** h264_nvenc 或 hevc_nvenc 任一可用。 */
  nvencAvailable: boolean;
  encoders: LiveEncoderCapability[];
}

export interface LiveExportParams {
  outPath: string;
  width: number;
  height: number;
  fps: number;
  encoder: LiveEncoderId;
  quality: number;
  /** 软件 veryfast..slower;NVENC p1..p7;空 = 编码器默认。 */
  preset: string;
  /** 软件 animation/film/grain/stillimage;NVENC hq/ll/ull。 */
  tune: string;
  /** NVENC 码率控制。 */
  rc: "vbr" | "constqp" | "cbr";
  /** NVENC constqp 固定 QP;null = 用 quality。 */
  qp: number | null;
  /** 关键帧间隔;null = 编码器默认。 */
  gop: number | null;
  /** 追加到 ffmpeg 命令末尾的额外参数。 */
  extraArgs: string[];
  audio: boolean;
  hitsounds: boolean;
  /** 结算屏（玩法结束后追加）,默认开。 */
  results: boolean;
  /** GPU NV12 直读;奇数尺寸自动回退 BGRA。 */
  gpuYuv: boolean;
  /** 导出区间 ms;null = 回放开头/结尾。 */
  start: number | null;
  end: number | null;
  /** 导出专用 BGM 偏移 ms(与预览偏移独立,默认 0)。 */
  audioOffset: number;
}

export interface LiveRenderOptions {
  /** 玩法 HUD 总开关(预览与导出共用;off 隐藏整个 HUD,物件/光标照常)。 */
  hud: boolean;
  urBar: boolean;
  followPoints: boolean;
  keyOverlay: boolean;
  /** 实时 PP 计数器(逐物件渐增,Argon 样式挂 ACC 行下方;后端字段 ppDisplay)。 */
  ppDisplay: boolean;
  /** 谱面背景图,默认开。 */
  bg: boolean;
  /** 故事板渲染(.osu Events + 共享 .osb;切换重建会话)。 */
  storyboard: boolean;
  /** 背景视频(故事板 Video 元素,ffmpeg 管道解码)。 */
  video: boolean;
  /** 背景亮度 0..1,独立常驻选项:同时作用于背景图/故事板/背景视频(拖动即时生效)。 */
  bgOpacity: number;
  audio: boolean;
  audioOffset: number;
  hitsounds: boolean;
  /** 光标尺寸倍率 0.1..2(lazer GameplayCursorSize,默认 1)。 */
  cursorSize: number;
  /** 用户皮肤目录路径;null = 内置 Argon-Pro(后端字段 skinPath)。 */
  skinPath: string | null;
  /** 强制用皮肤 combo 色覆盖谱面 [Colours](stable 行为,默认关:谱面色优先)。 */
  skinColours: boolean;
  /** 结算屏头像落盘路径(resolveAvatarFile 产物);null = 首字母占位。 */
  avatarPath: string | null;
  /** 打击误差热图(默认关)。 */
  offsetHeatmap: boolean;
  /** UR 条判定色轴(默认开)。 */
  urGuides: boolean;
  /** 光标本体(默认开;关闭时拖尾/涟漪一起隐藏)。 */
  showCursor: boolean;
  /** 光标拖尾(默认开)。 */
  showCursorTrail: boolean;
  /** 光标点击涟漪(默认关)。 */
  showCursorRipples: boolean;
  /** 滑条渐入(默认开)。 */
  snakingIn: boolean;
  /** 滑条渐出(默认开)。 */
  snakingOut: boolean;
  /** 打击动画(默认开;关闭 = 减少动画模式)。 */
  hitAnimations: boolean;
  /** 休息段背景变亮(默认开)。 */
  breakLighten: boolean;
  /** 有皮肤时仍强制 Argon HUD(默认关)。 */
  argonHud: boolean;
  /** HUD 显示经典分数(默认关)。 */
  classicScore: boolean;
  /** HD 视觉覆盖:"auto" | "on" | "off"。 */
  hd: "auto" | "on" | "off";
  /** 结算屏样式(导出时由导出配置覆盖,预览本身不画结算屏)。 */
  resultsStyle: "lazer" | "stable";
}

export interface LiveSkinEntry {
  name: string;
  path: string;
}

// liveRender 域的 Tauri 命令适配（从 lib/tauri.ts 拆分，desktopApi 组合导出不变）。
export const liveRenderApi = {
  liveRenderOpen: (
    beatmapPath: string,
    replayPath: string,
    options: LiveRenderOptions,
    rect: { x: number; y: number; width: number; height: number; viewport_width?: number; viewport_height?: number },
  ) =>
    call<{ durationMs: number }>("live_render_open", {
      beatmapPath,
      replayPath,
      options,
      rect,
    }),

  /** 以谱面 Autoplay 打开实时预览时传入空 replayPath。 */
  liveRenderMove: (rect: { x: number; y: number; width: number; height: number; viewport_width?: number; viewport_height?: number; suppressed?: boolean }) =>
    call<void>("live_render_move", { rect }),

  liveRenderSeek: (timeMs: number) => call<void>("live_render_seek", { timeMs }),

  liveRenderSetOptions: (options: LiveRenderOptions) =>
    call<void>("live_render_set_options", { options }),

  liveRenderResolveAvatar: (userId: number, avatarUrl: string) =>
    call<string | null>("resolve_avatar_file", { userId, avatarUrl }),

  liveRenderCheckFfmpeg: () => call<string | null>("live_render_check_ffmpeg"),

  liveRenderListSkins: (client: OsuClient) => call<LiveSkinEntry[]>("live_render_list_skins", { client }),

  liveRenderCheckNvenc: () => call<[boolean, boolean]>("live_render_check_nvenc"),
  /** ffmpeg 编码器能力探测(含 HEVC 软/硬编可用性;结果后端缓存)。 */
  liveRenderProbeEncoders: () => call<LiveEncoderProbe>("live_render_probe_encoders"),
  liveRenderGetFfmpegStatus: () => call<FfmpegStatusInfo>("live_render_get_ffmpeg_status"),

  liveRenderExport: (
    beatmapPath: string,
    replayPath: string,
    options: LiveRenderOptions,
    params: LiveExportParams,
  ) =>
    call<string>("live_render_export", {
      beatmapPath,
      replayPath,
      options,
      params,
    }),

  liveRenderExportCancel: () => call<void>("live_render_export_cancel"),

  liveRenderOpenExportOutput: (path: string) =>
    call<void>("live_render_open_export_output", { path }),

  onLiveRenderExport: async (
    handler: (progress: {
      phase: string;
      frame: number;
      total: number;
      message: string;
      fps?: number;
      etaMs?: number;
      elapsedMs?: number;
    }) => void,
  ): Promise<UnlistenFn> => {
    if (!isTauri()) return () => undefined;
    return listen<{
      phase: string;
      frame: number;
      total: number;
      message: string;
      fps?: number;
      etaMs?: number;
      elapsedMs?: number;
    }>("live-render-export", (event) => handler(event.payload));
  },
  liveRenderPlay: () => call<void>("live_render_play"),

  liveRenderPause: () => call<void>("live_render_pause"),

  liveRenderClose: () => call<void>("live_render_close"),

  onLiveRenderTime: async (
    handler: (state: { active: boolean; playing: boolean; timeMs: number; durationMs: number }) => void,
  ): Promise<UnlistenFn> => {
    if (!isTauri()) return () => undefined;
    return listen<{
      active: boolean;
      playing: boolean;
      time_ms: number;
      duration_ms: number;
    }>("live-render-time", (event) =>
      handler({
        active: event.payload.active,
        playing: event.payload.playing,
        timeMs: event.payload.time_ms,
        durationMs: event.payload.duration_ms,
      }),
    );
  },

  /** 皮肤热切换失败(加载错误;当前皮肤保持不变)。 */
  onLiveRenderSkinError: async (handler: (message: string) => void): Promise<UnlistenFn> => {
    if (!isTauri()) return () => undefined;
    return listen<string>("live-render-skin-error", (event) => handler(event.payload));
  },

  /** 渲染线程异常:会话已被后端清理(停播 + 销毁窗口),UI 需复位。 */
  onLiveRenderError: async (handler: (message: string) => void): Promise<UnlistenFn> => {
    if (!isTauri()) return () => undefined;
    return listen<string>("live-render-error", (event) => handler(event.payload));
  },
};
