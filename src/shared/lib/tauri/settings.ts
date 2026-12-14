import type { AppSettings } from "../../types/osu";
import { listen } from "@tauri-apps/api/event";
import { call, isTauri } from "./invoke";

// settings 域的 Tauri 命令适配（从 lib/tauri.ts 拆分，desktopApi 组合导出不变）。
export const settingsApi = {
  onMotionPreferenceChanged: (onChange: (reduced: boolean) => void) =>
    isTauri() ? listen<boolean>("motion-preference-changed", ({ payload }) => onChange(payload)) : Promise.resolve(() => {}),

  getSettings: () => call<AppSettings>("get_settings"),

  updateSettings: (settings: AppSettings) =>
    call<AppSettings>("update_settings", { settings }),

  markOnboardingSeen: (version: number) =>
    call<AppSettings>("mark_onboarding_seen", { version }),

  markPageOnboardingSeen: (pageId: string, version: number) =>
    call<AppSettings>("mark_page_onboarding_seen", { pageId, version }),
};
