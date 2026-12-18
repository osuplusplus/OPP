import { afterEach, describe, expect, it } from "vitest";

import type { CollectionEntry, Ruleset } from "../../shared/types/osu";
import {
  ALL_IMPORT_RULESETS,
  IMPORT_RULESETS_STORAGE_KEY,
  filterEntriesByRuleset,
  matchesRuleset,
  readImportRulesets,
  writeImportRulesets,
} from "./importRuleset";

function entry(ruleset: Ruleset | null, id = ruleset ?? "legacy"): CollectionEntry {
  return {
    id,
    beatmap_id: null,
    beatmapset_id: 1,
    checksum: null,
    ruleset,
    difficulty_name: "Insane",
    title: "Duplicity Shade",
    artist: "HyuN",
    creator: "Mapper",
    resolved: true,
  };
}

const mixed: CollectionEntry[] = [
  entry("osu", "osu-1"),
  entry("mania", "mania-1"),
  entry("taiko", "taiko-1"),
  entry("fruits", "fruits-1"),
  entry(null, "legacy-1"),
];

afterEach(() => {
  window.localStorage.removeItem(IMPORT_RULESETS_STORAGE_KEY);
});

describe("matchesRuleset", () => {
  it("keeps entries with unknown ruleset under any selection", () => {
    expect(matchesRuleset(null, [])).toBe(true);
    expect(matchesRuleset(null, ["mania"])).toBe(true);
    expect(matchesRuleset(null, ALL_IMPORT_RULESETS)).toBe(true);
  });

  it("keeps only the selected mode plus unknown entries", () => {
    const filtered = filterEntriesByRuleset(mixed, ["mania"]);
    expect(filtered.map((item) => item.id).sort()).toEqual(["legacy-1", "mania-1"]);
  });

  it("returns an empty result for an empty selection", () => {
    // 空选择不在这里兜底：上层必须禁用主按钮，这里如实返回空。
    // null 条目按「任意子集都保留」的语义不在本断言范围内。
    const known = mixed.filter((item) => item.ruleset !== null);
    expect(filterEntriesByRuleset(known, [])).toEqual([]);
  });
});

describe("readImportRulesets", () => {
  it("falls back to all modes when storage is empty, corrupted, or fully invalid", () => {
    expect(readImportRulesets()).toEqual(ALL_IMPORT_RULESETS as Ruleset[]);

    window.localStorage.setItem(IMPORT_RULESETS_STORAGE_KEY, "not-json");
    expect(readImportRulesets()).toEqual(ALL_IMPORT_RULESETS as Ruleset[]);

    // 全部值都不合法 → 回退全选；部分合法 → 保留合法部分（尊重用户已做的选择）。
    window.localStorage.setItem(IMPORT_RULESETS_STORAGE_KEY, JSON.stringify(["bogus"]));
    expect(readImportRulesets()).toEqual(ALL_IMPORT_RULESETS as Ruleset[]);
    window.localStorage.setItem(IMPORT_RULESETS_STORAGE_KEY, JSON.stringify(["osu", "bogus"]));
    expect(readImportRulesets()).toEqual(["osu"]);
  });

  it("round-trips a partial selection through writeImportRulesets", () => {
    writeImportRulesets(["osu", "mania"]);
    expect(readImportRulesets()).toEqual(["osu", "mania"]);
  });
});
