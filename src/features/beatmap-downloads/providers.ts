import type { AppSettings, BeatmapDownloadProvider } from "../../shared/types/osu";

export function resolveDefaultDownloadProvider(
  settings: Pick<AppSettings, "default_beatmap_download_provider"> | null | undefined,
): BeatmapDownloadProvider {
  const provider = settings?.default_beatmap_download_provider;
  return provider === "osudirect" ||
    provider === "nekoha" ||
    provider === "hinai" ||
    provider === "catboy" ||
    provider === "nerinyan"
    ? provider
    : "sayobot";
}

export const downloadProviders = [
  ["sayobot", "小夜 Sayobot"],
  ["osudirect", "osu.direct"],
  ["nekoha", "Nekoha Mirror"],
  ["catboy", "Catboy"],
  ["nerinyan", "Nerinyan"],
  ["hinai", "Hinai"],
] as const satisfies readonly (readonly [BeatmapDownloadProvider, string])[];
