import ReactDOM from "react-dom/client";
import { desktopApi } from "./shared/lib/tauri";
import { OverlayWindow } from "./features/overlay/OverlayWindow";
import { MotionPreferences } from "./shared/components/MotionPreferences";
import { settingsApi } from "./shared/lib/tauri/settings";
import "./shared/components/interactionMotion.css";
import { applyEntryTheme, blockContextMenu } from "./shared/lib/entryBootstrap";
import "./features/overlay/overlay.css";

applyEntryTheme(desktopApi.getSettings, settingsApi.onMotionPreferenceChanged);
blockContextMenu();
ReactDOM.createRoot(document.getElementById("root")!).render(<MotionPreferences><OverlayWindow /></MotionPreferences>);
