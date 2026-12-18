/* eslint-disable react-refresh/only-export-components */
import { createContext, useContext, useRef, useState, type ReactNode } from "react";
import { useMode } from "../../app/ModeContext";
import { ALL_DIFFICULTIES, type DifficultyScope, type PlaylistInputMode } from "./playlistImportModel";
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
interface CollectionDraft {
  folderChoice: string | null;
  newFolderName: string | null;
  autoDownload: boolean;
  createdFolder: { id: string; name: string } | null;
  submitting: boolean;
  error: string | null;
}

export function usePlaylistImportSessionState() {
  const { ruleset } = useMode();
  const [inputMode, setInputMode] = useState<PlaylistInputMode>("link");
  const [inputs, setInputs] = useState({ link: "", text: "" });
  const [scope, setScope] = useState<DifficultyScope>(ALL_DIFFICULTIES);
  const [writeDraft, setWriteDraft] = useState<CollectionDraft>({
    folderChoice: null,
    newFolderName: null,
    autoDownload: false,
    createdFolder: null,
    submitting: false,
    error: null,
  });
  const writeLockRef = useRef(false);
  const importer = usePlaylistImport(ruleset);
  return { inputMode, setInputMode, inputs, setInputs, scope, setScope, writeDraft, setWriteDraft, writeLockRef, importer };
}

export type PlaylistImportSession = ReturnType<typeof usePlaylistImportSessionState>;

const PlaylistImportContext = createContext<PlaylistImportSession | null>(null);

export function PlaylistImportProvider({ children }: { children: ReactNode }) {
  const session = usePlaylistImportSessionState();
  return (
    <PlaylistImportContext.Provider value={session}>
      {children}
    </PlaylistImportContext.Provider>
  );
}

/** 返回 null 表示不在 Provider 内，调用方应退回本地状态。 */
export function usePlaylistImportSession() {
  return useContext(PlaylistImportContext);
}
