import type { CollectionEntry, Ruleset } from "../../shared/types/osu";

/**
 * 导入 / 补齐流程的模式范围。
 *
 * 与 ModeContext 的 `opp.global-ruleset`（全局浏览模式）语义不同：
 * 这里只限定「补齐缺失 / 写入收藏夹」时处理哪些模式的难度，
 * 持久化在独立的 key 里，两者互不影响。
 */
export const IMPORT_RULESETS_STORAGE_KEY = "opp.import-rulesets";

export const ALL_IMPORT_RULESETS: readonly Ruleset[] = ["osu", "taiko", "fruits", "mania"];

/**
 * 单条判据：`ruleset === null` 的条目在选择任意子集时都保留——
 * 老数据无法判定模式，按模式过滤不能误删它们。
 * CollectionEntry 与 CollectionCandidate 各自映射到这个判据。
 */
export function matchesRuleset(value: Ruleset | null, selected: readonly Ruleset[]): boolean {
  return value === null || selected.includes(value);
}

/** 按模式筛选条目。空 `rulesets` 返回空结果（由上层禁用按钮，不在这里兜底）。 */
export function filterEntriesByRuleset<T extends CollectionEntry | { ruleset: Ruleset | null }>(
  entries: T[],
  rulesets: readonly Ruleset[],
): T[] {
  return entries.filter((entry) => matchesRuleset(entry.ruleset, rulesets));
}

/** 惰性初始化用：损坏或缺失的存储值一律回退到四项全选（默认行为与历史版本一致）。 */
export function readImportRulesets(): Ruleset[] {
  try {
    const raw = window.localStorage.getItem(IMPORT_RULESETS_STORAGE_KEY);
    if (!raw) return [...ALL_IMPORT_RULESETS];
    const parsed: unknown = JSON.parse(raw);
    const valid = ALL_IMPORT_RULESETS.filter((ruleset) => Array.isArray(parsed) && parsed.includes(ruleset));
    return valid.length ? valid : [...ALL_IMPORT_RULESETS];
  } catch {
    return [...ALL_IMPORT_RULESETS];
  }
}

export function writeImportRulesets(rulesets: Ruleset[]): void {
  window.localStorage.setItem(IMPORT_RULESETS_STORAGE_KEY, JSON.stringify(rulesets));
}
