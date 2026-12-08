/* eslint-disable react-refresh/only-export-components */
import { createContext, useContext, useState, type ReactNode } from "react";
import { useMode } from "../../app/ModeContext";
import { usePlaylistImport } from "./usePlaylistImport";

/**
 * 歌单导入会话的持有层。
 *
 * 挂在路由外层（`ConnectedApplication`）：用户在搜索或复核中途切去其他页面时，
 * hook 不随页面卸载——匹配进度、已确认的结果、输入的链接都原样保留，
 * 回来接着操作；搜索甚至会在后台继续跑完。
 *
 * 没有 Provider 时（单元测试、独立使用），`PlaylistImportPage` 退回本地状态，
 * 行为与旧版一致：离开即全新会话。
 */
export interface PlaylistImportSession {
  input: string;
  setInput: (value: string) => void;
  importer: ReturnType<typeof usePlaylistImport>;
}

const PlaylistImportContext = createContext<PlaylistImportSession | null>(null);

export function PlaylistImportProvider({ children }: { children: ReactNode }) {
  const { ruleset } = useMode();
  const [input, setInput] = useState("");
  const importer = usePlaylistImport(ruleset);
  return (
    <PlaylistImportContext.Provider value={{ input, setInput, importer }}>
      {children}
    </PlaylistImportContext.Provider>
  );
}

/** 返回 null 表示不在 Provider 内，调用方应退回本地状态。 */
export function usePlaylistImportSession() {
  return useContext(PlaylistImportContext);
}
