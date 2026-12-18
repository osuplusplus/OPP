import ReactDOM from "react-dom/client";
import { MusicPlayer } from "./features/music-player/MusicPlayer";
import { musicApi } from "./features/music-player/api";
import { MotionPreferences } from "./shared/components/MotionPreferences";
import { settingsApi } from "./shared/lib/tauri/settings";
import "./shared/components/interactionMotion.css";
import { applyEntryTheme, blockContextMenu } from "./shared/lib/entryBootstrap";
import "./features/music-player/miniBase.css";

applyEntryTheme(musicApi.settings, settingsApi.onMotionPreferenceChanged);
blockContextMenu();
ReactDOM.createRoot(document.getElementById("root")!).render(<MotionPreferences><MusicPlayer mini /></MotionPreferences>);
