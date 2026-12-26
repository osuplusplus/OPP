import type {
  SimilarityBaseFeatures,
  SimilarityFilters,
  SimilarityIndexStatus,
  OsuSimilarityQueryRequest,
  SimilarityPreferences,
} from "../../shared/types/osu";
import { manualWeightingFromPreferences } from "./defaults";

export const similarityIndexRecovery: Record<
  Exclude<SimilarityIndexStatus["state"], "ready" | "unconfigured" | "unsupported">,
  string
> = {
  missing: "找不到原来的数据集。请恢复原目录后重新校验，或选择新目录。",
  invalid: "数据集校验失败。请对照目录示例检查所选层级，缺少文件时请重新完整解压。",
  incompatible: "数据集版本不兼容。请下载当前模式的数据集，解压到新目录后重新选择。",
};

export function matchesCandidateFilters(
  base: SimilarityBaseFeatures,
  starRating: number | null,
  filters: SimilarityFilters,
) {
  return (
    (filters.min_star == null || (starRating != null && starRating >= filters.min_star)) &&
    (filters.max_star == null || (starRating != null && starRating <= filters.max_star)) &&
    (filters.min_ar == null || base.ar >= filters.min_ar) &&
    (filters.max_ar == null || base.ar <= filters.max_ar) &&
    (filters.min_cs == null || base.cs >= filters.min_cs) &&
    (filters.max_cs == null || base.cs <= filters.max_cs) &&
    (filters.min_od == null || base.od >= filters.min_od) &&
    (filters.max_od == null || base.od <= filters.max_od) &&
    (filters.min_bpm == null || base.bpm >= filters.min_bpm) &&
    (filters.max_bpm == null || base.bpm <= filters.max_bpm) &&
    (filters.min_length_seconds == null || base.length_seconds >= filters.min_length_seconds) &&
    (filters.max_length_seconds == null || base.length_seconds <= filters.max_length_seconds) &&
    (filters.min_object_density == null || base.object_density >= filters.min_object_density) &&
    (filters.max_object_density == null || base.object_density <= filters.max_object_density) &&
    (filters.min_circle_ratio == null || base.circle_ratio >= filters.min_circle_ratio) &&
    (filters.max_circle_ratio == null || base.circle_ratio <= filters.max_circle_ratio) &&
    (filters.min_slider_ratio == null || base.slider_ratio >= filters.min_slider_ratio) &&
    (filters.max_slider_ratio == null || base.slider_ratio <= filters.max_slider_ratio)
  );
}

export function resolveSimilarityWeighting(
  request: OsuSimilarityQueryRequest,
  preferences: SimilarityPreferences,
) {
  if (preferences.advanced_enabled && preferences.mode === "manual" && request.weighting.mode === "manual") {
    return request.weighting;
  }
  // Also migrates old saved dynamic preferences without resetting the user settings.
  return manualWeightingFromPreferences(preferences);
}
