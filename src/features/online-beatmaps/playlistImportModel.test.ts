import { describe, expect, it } from "vitest";

import type { OnlineBeatmapset } from "../../shared/types/osu";
import type { PlaylistEntry } from "./playlistModel";
import {
  ALL_DIFFICULTIES,
  acceptAllCandidates,
  attentionRows,
  chooseRowCandidate,
  createRows,
  entriesFromTracks,
  filterRows,
  markRowFailed,
  markRowSearching,
  applySearchResult,
  pendingCandidateRows,
  resolvePlaylistInput,
  searchProgress,
  summarizeRows,
  toggleRowSkipped,
  toCollectionCandidates,
  type PlaylistRow,
} from "./playlistImportModel";

function entry(title: string, artist: string, line = 1): PlaylistEntry {
  return { title, artist, line };
}

function beatmapset(
  id: number,
  title: string,
  artist: string,
  extra: Partial<OnlineBeatmapset> = {},
): OnlineBeatmapset {
  return { id, title, artist, creator: `mapper-${id}`, status: "ranked", ...extra };
}

const song = entry("Duplicity Shade", "Sennzai / HyuN", 12);

describe("resolvePlaylistInput", () => {
  it.each([
    ["分享Crab_time的歌单《OWC》： https://music.163.com/playlist?id=8671635818&userid=1812035726 (来自@网易云音乐)", "https://music.163.com/playlist?id=8671635818&userid=1812035726"],
    ["分享歌单：https://c6.y.qq.com/base/fcgi-bin/u?__=sd2eNDjTg9Zm（来自QQ音乐）", "https://c6.y.qq.com/base/fcgi-bin/u?__=sd2eNDjTg9Zm"],
    ["music.apple.com/cn/playlist/pl.u-2aoq8ZzHGl3AYpy", "https://music.apple.com/cn/playlist/pl.u-2aoq8ZzHGl3AYpy"],
    ["#/playlist?id=8671635818", "https://music.163.com/#/playlist?id=8671635818"],
    ["https://example.com/playlist/12345678", "https://example.com/playlist/12345678"],
  ])("sends a share link to backend source validation (%s)", (input, link) => {
    expect(resolvePlaylistInput(input)).toEqual({ kind: "link", link });
  });

  it("keeps numeric playlist ids on the NetEase entry point", () => {
    expect(resolvePlaylistInput(" 8671635818 ")).toEqual({ kind: "netease-id", playlistId: "8671635818" });
  });

  it("falls back to line parsing when the input is not a link", () => {
    const resolved = resolvePlaylistInput("OOPARTS - かめりあ\nRPG - Yooh");
    expect(resolved.kind).toBe("text");
    expect(resolved.kind === "text" && resolved.entries).toHaveLength(2);
  });

  it("reports empty input instead of inventing an entry", () => {
    expect(resolvePlaylistInput("   \n\n  ")).toEqual({ kind: "empty" });
  });
});

describe("entriesFromTracks", () => {
  it("numbers tracks by their position so the ui can point at a row", () => {
    expect(
      entriesFromTracks([
        { title: "A", artist: "a" },
        { title: "B", artist: "b" },
      ]),
    ).toEqual([
      { title: "A", artist: "a", line: 1 },
      { title: "B", artist: "b", line: 2 },
    ]);
  });
});

describe("applySearchResult", () => {
  it("selects the closest set and keeps ranked alternatives for re-picking", () => {
    const rows = applySearchResult(createRows([song]), "entry-12", [
      beatmapset(1, "Duplicity Shade", "HyuN feat. Sennzai"),
      beatmapset(2, "Duplicity Shade (Extended)", "Sennzai"),
    ]);
    expect(rows[0].status).toBe("matched");
    expect(rows[0].selected?.beatmapset.id).toBe(1);
    expect(rows[0].candidates).toHaveLength(2);
    expect(rows[0].manual).toBe(false);
  });

  it("marks the row uncertain when candidates exist but none is confident", () => {
    const rows = applySearchResult(createRows([song]), "entry-12", [
      beatmapset(9, "Complete Unrelated Track", "Nobody", { favourite_count: 90000 }),
    ]);
    // 待定 ≠ 未找到：候选还在，只是分数不够，用户能手动选。
    expect(rows[0].status).toBe("uncertain");
    expect(rows[0].selected).toBeNull();
    expect(rows[0].candidates).toHaveLength(1);
  });

  it("marks the row unmatched when the search returns nothing at all", () => {
    const rows = applySearchResult(createRows([song]), "entry-12", []);
    expect(rows[0].status).toBe("unmatched");
    expect(rows[0].candidates).toHaveLength(0);
  });

  it("ignores sets that are not ranked even when the title matches exactly", () => {
    const rows = applySearchResult(createRows([song]), "entry-12", [
      beatmapset(3, "Duplicity Shade", "Sennzai", { status: "graveyard" }),
    ]);
    expect(rows[0].status).toBe("unmatched");
    expect(rows[0].candidates).toHaveLength(0);
  });

  it("keeps approved sets, because old uploads are still playable", () => {
    const rows = applySearchResult(createRows([song]), "entry-12", [
      beatmapset(4, "Duplicity Shade", "Sennzai", { status: "approved" }),
    ]);
    expect(rows[0].status).toBe("matched");
  });

  it("leaves other rows untouched", () => {
    const rows = applySearchResult(createRows([song, entry("RPG", "Yooh", 13)]), "entry-12", [
      beatmapset(1, "Duplicity Shade", "Sennzai"),
    ]);
    expect(rows[1].status).toBe("pending");
  });
});

describe("chooseRowCandidate", () => {
  const searched = () =>
    applySearchResult(createRows([song]), "entry-12", [
      beatmapset(1, "Duplicity Shade", "HyuN feat. Sennzai"),
      beatmapset(2, "Duplicity Shade", "Sennzai"),
    ]);

  it("lets the user override the automatic pick and flags it as manual", () => {
    const rows = chooseRowCandidate(searched(), "entry-12", 2);
    expect(rows[0].selected?.beatmapset.id).toBe(2);
    expect(rows[0].manual).toBe(true);
  });

  it("refuses a set that was never returned by the search", () => {
    const before = searched();
    const rows = chooseRowCandidate(before, "entry-12", 999);
    expect(rows[0]).toBe(before[0]);
  });

  it("clears the selection without dropping the candidates", () => {
    const rows = chooseRowCandidate(searched(), "entry-12", null);
    expect(rows[0].selected).toBeNull();
    // 清掉选择后候选仍在，所以回到"待定"而不是"未找到"。
    expect(rows[0].status).toBe("uncertain");
    expect(rows[0].candidates).toHaveLength(2);
  });
});

describe("summarizeRows", () => {
  const rows: PlaylistRow[] = [
    ...applySearchResult(createRows([song]), "entry-12", [
      beatmapset(1, "Duplicity Shade", "Sennzai"),
    ]),
    ...markRowFailed(createRows([entry("Ghost", "Nobody", 13)]), "entry-13", "网络错误"),
    ...applySearchResult(createRows([entry("Nope", "Nobody", 14)]), "entry-14", [
      beatmapset(7, "Something Else", "Other"),
    ]),
  ];

  it("counts each status separately", () => {
    expect(summarizeRows(rows)).toEqual({
      total: 3,
      pending: 0,
      searching: 0,
      matched: 1,
      uncertain: 1,
      unmatched: 0,
      failed: 1,
      skipped: 0,
      selected: 1,
    });
  });

  it("excludes skipped rows from the final selection count", () => {
    const skipped = toggleRowSkipped(rows, "entry-12");
    expect(summarizeRows(skipped).selected).toBe(0);
    expect(summarizeRows(skipped).skipped).toBe(1);
  });

  it("does not count a failed row as selected even after being skipped and restored", () => {
    const toggled = toggleRowSkipped(toggleRowSkipped(rows, "entry-13"), "entry-13");
    expect(summarizeRows(toggled).selected).toBe(1);
    expect(summarizeRows(toggled).skipped).toBe(0);
  });
});

describe("searchProgress", () => {
  it("only counts rows that already produced a result", () => {
    const rows = [
      ...createRows([entry("A", "a", 1)]),
      ...markRowSearching(createRows([entry("B", "b", 2)]), "entry-2"),
      ...applySearchResult(createRows([entry("C", "c", 3)]), "entry-3", []),
    ];
    expect(searchProgress(rows)).toEqual({ done: 1, total: 3 });
  });
});

describe("filterRows", () => {
  const rows: PlaylistRow[] = [
    ...applySearchResult(createRows([song]), "entry-12", [
      beatmapset(1, "Duplicity Shade", "Sennzai"),
    ]),
    // 有候选但分数不够 → 待定
    ...applySearchResult(createRows([entry("Nope", "Nobody", 13)]), "entry-13", [
      beatmapset(7, "Something Else", "Other"),
    ]),
    // 一个候选都没有 → 未找到
    ...applySearchResult(createRows([entry("Empty", "Nobody", 16)]), "entry-16", []),
    ...markRowFailed(createRows([entry("Ghost", "Nobody", 14)]), "entry-14", "超时"),
    ...toggleRowSkipped(
      applySearchResult(createRows([entry("Skipped", "Artist", 15)]), "entry-15", [
        beatmapset(9, "Skipped", "Artist"),
      ]),
      "entry-15",
    ),
  ];

  it("returns every row for the default view", () => {
    expect(filterRows(rows, "all")).toHaveLength(5);
  });

  it("narrows to a single kind without changing the rows themselves", () => {
    expect(filterRows(rows, "selected").map((row) => row.key)).toEqual(["entry-12"]);
    expect(filterRows(rows, "uncertain").map((row) => row.key)).toEqual(["entry-13"]);
    expect(filterRows(rows, "unmatched").map((row) => row.key)).toEqual(["entry-16"]);
    expect(filterRows(rows, "failed").map((row) => row.key)).toEqual(["entry-14"]);
    expect(filterRows(rows, "skipped").map((row) => row.key)).toEqual(["entry-15"]);
  });

  it("keeps uncertain apart from unmatched, because one needs a click and the other needs a new search", () => {
    expect(filterRows(rows, "uncertain").every((row) => row.candidates.length > 0)).toBe(true);
    expect(filterRows(rows, "unmatched").every((row) => row.candidates.length === 0)).toBe(true);
  });

  it("keeps failed and unmatched apart, because they need different fixes", () => {
    const unmatched = filterRows(rows, "unmatched");
    expect(unmatched.some((row) => row.status === "failed")).toBe(false);
    expect(filterRows(rows, "failed").every((row) => row.status === "failed")).toBe(true);
  });

  it("hides excluded rows from the selected view so the count matches what will be written", () => {
    const excluded = toggleRowSkipped(
      applySearchResult(createRows([song]), "entry-12", [beatmapset(1, "Duplicity Shade", "Sennzai")]),
      "entry-12",
    );
    expect(filterRows(excluded, "selected")).toHaveLength(0);
    expect(filterRows(excluded, "skipped")).toHaveLength(1);
  });
});

describe("difficulty scope", () => {
  /** 一张谱面集带三档难度，用来验证"全部"与"按星级"两种策略。 */
  const multi = (id = 1) =>
    beatmapset(id, "Duplicity Shade", "Sennzai", {
      beatmaps: [
        { id: id * 10, beatmapset_id: id, difficulty_rating: 2.0, mode: "osu", status: "ranked", total_length: 100, version: "Easy" },
        { id: id * 10 + 1, beatmapset_id: id, difficulty_rating: 5.2, mode: "osu", status: "ranked", total_length: 200, version: "Insane" },
        { id: id * 10 + 2, beatmapset_id: id, difficulty_rating: 7.8, mode: "osu", status: "ranked", total_length: 200, version: "Extra" },
      ],
    });

  const rowsWith = (sets: ReturnType<typeof multi>[]) => {
    const rows = createRows([song]);
    return applySearchResult(rows, "entry-12", sets);
  };

  it("collects every difficulty by default", () => {
    const rows = rowsWith([multi()]);
    expect(toCollectionCandidates(rows, "osu")).toHaveLength(3);
    expect(toCollectionCandidates(rows, "osu", ALL_DIFFICULTIES)).toHaveLength(3);
  });

  it("keeps only the difficulties inside the star range", () => {
    const rows = rowsWith([multi()]);
    const picked = toCollectionCandidates(rows, "osu", { mode: "range", min: 4, max: 6 });
    expect(picked.map((item) => item.difficulty_name)).toEqual(["Insane"]);
  });

  it("drops a set entirely when none of its difficulties fall in range", () => {
    const rows = rowsWith([multi()]);
    const picked = toCollectionCandidates(rows, "osu", { mode: "range", min: 9, max: 10 });
    expect(picked).toHaveLength(0);
  });

  it("ignores the range when the mode is all", () => {
    const rows = rowsWith([multi()]);
    // 区间很窄但 mode=all，应当全部收下——这是「一键全收」方案的含义。
    const picked = toCollectionCandidates(rows, "osu", { mode: "all", min: 9, max: 10 });
    expect(picked).toHaveLength(3);
  });

  it("compares difficulties at osu's two-decimal precision", () => {
    const rows = rowsWith([
      beatmapset(3, "Duplicity Shade", "Sennzai", {
        beatmaps: [
          { id: 30, beatmapset_id: 3, difficulty_rating: 5.23, mode: "osu", status: "ranked", total_length: 200, version: "Precise" },
        ],
      }),
    ]);
    // 边界值本身要包含在区间内，5.24 起就排除。
    expect(toCollectionCandidates(rows, "osu", { mode: "range", min: 5.23, max: 5.23 })).toHaveLength(1);
    expect(toCollectionCandidates(rows, "osu", { mode: "range", min: 5.24, max: 6 })).toHaveLength(0);
  });

  it("keeps a set without difficulty data under all, but drops it under a range", () => {
    const rows = rowsWith([beatmapset(2, "Duplicity Shade", "Sennzai")]);
    expect(toCollectionCandidates(rows, "osu")).toHaveLength(1);
    // 没有 difficulty_rating 就无法判断是否符合区间，不能静默放行。
    expect(toCollectionCandidates(rows, "osu", { mode: "range", min: 4, max: 6 })).toHaveLength(0);
  });
});

describe("pending candidates", () => {
  const matched = (line: number) =>
    applySearchResult(createRows([entry("Hit", "Artist", line)]), `entry-${line}`, [
      beatmapset(1, "Hit", "Artist"),
    ]);
  const unmatched = (line: number) =>
    applySearchResult(createRows([entry("Miss", "Nobody", line)]), `entry-${line}`, [
      beatmapset(2, "Something Else", "Other"),
    ]);
  const failed = (line: number) =>
    markRowFailed(createRows([entry("Boom", "Nobody", line)]), `entry-${line}`, "超时");

  it("lists only rows that have candidates but no selection", () => {
    const rows = [...matched(1), ...unmatched(2), ...failed(3)];
    expect(pendingCandidateRows(rows).map((row) => row.key)).toEqual(["entry-2"]);
  });

  it("accepts the first candidate for those rows and flags them as manual", () => {
    const rows = acceptAllCandidates([...matched(1), ...unmatched(2), ...failed(3)]);
    const second = rows.find((row) => row.key === "entry-2");
    expect(second?.status).toBe("matched");
    expect(second?.selected?.beatmapset.id).toBe(2);
    expect(second?.manual).toBe(true);
    // 没有候选的行不受影响，不能凭空造出选择。
    expect(rows.find((row) => row.key === "entry-3")?.selected).toBeNull();
  });

  it("leaves excluded and already-selected rows alone", () => {
    const rows = toggleRowSkipped([...matched(1), ...unmatched(2)], "entry-2");
    const accepted = acceptAllCandidates(rows);
    expect(accepted.find((row) => row.key === "entry-2")?.selected).toBeNull();
    expect(accepted.find((row) => row.key === "entry-1")?.manual).toBe(false);
  });
});

describe("attentionRows", () => {  it("lists unmatched and failed rows but not the ones the user excluded", () => {
    const rows = [
      ...applySearchResult(createRows([song]), "entry-12", []),
      ...markRowFailed(createRows([entry("Ghost", "Nobody", 13)]), "entry-13", "超时"),
      ...applySearchResult(createRows([entry("Fine", "Artist", 14)]), "entry-14", [
        beatmapset(5, "Fine", "Artist"),
      ]),
    ];
    expect(attentionRows(rows).map((row) => row.key)).toEqual(["entry-12", "entry-13"]);
    expect(attentionRows(toggleRowSkipped(rows, "entry-13")).map((row) => row.key)).toEqual([
      "entry-12",
    ]);
  });
});

describe("toCollectionCandidates", () => {
  const withDifficulties = (id: number, title: string) =>
    beatmapset(id, title, "Sennzai", {
      title_unicode: `${title} 原题`,
      artist_unicode: "Sennzai 原唱",
      beatmaps: [
        { id: id * 10, beatmapset_id: id, difficulty_rating: 4, mode: "osu", status: "ranked", total_length: 120, version: "Insane" },
        { id: id * 10 + 1, beatmapset_id: id, difficulty_rating: 6, mode: "osu", status: "ranked", total_length: 120, version: "Extra" },
      ],
    });

  it("emits one entry per difficulty of each selected set", () => {
    const rows = applySearchResult(createRows([song]), "entry-12", [withDifficulties(1, "Duplicity Shade")]);
    const candidates = toCollectionCandidates(rows, "osu");
    expect(candidates.map((item) => item.beatmap_id)).toEqual([10, 11]);
    expect(candidates[0]).toMatchObject({
      beatmapset_id: 1,
      difficulty_name: "Insane",
      title: "Duplicity Shade 原题",
      artist: "Sennzai 原唱",
    });
  });

  it("writes a set twice when two songs map onto it only once", () => {
    const rows = [
      ...applySearchResult(createRows([song]), "entry-12", [withDifficulties(1, "Duplicity Shade")]),
      ...applySearchResult(createRows([entry("Dup", "Sennzai", 13)]), "entry-13", [
        withDifficulties(1, "Duplicity Shade"),
      ]),
    ];
    expect(toCollectionCandidates(rows, "osu")).toHaveLength(2);
  });

  it("skips rows the user excluded or that have no selection", () => {
    const matched = applySearchResult(createRows([song]), "entry-12", [withDifficulties(1, "Duplicity Shade")]);
    expect(toCollectionCandidates(toggleRowSkipped(matched, "entry-12"), "osu")).toHaveLength(0);
    expect(toCollectionCandidates(createRows([song]), "osu")).toHaveLength(0);
  });

  it("still emits a set-level entry when the search result has no difficulty list", () => {
    const rows = applySearchResult(createRows([song]), "entry-12", [beatmapset(2, "Duplicity Shade", "Sennzai")]);
    const candidates = toCollectionCandidates(rows, "mania");
    expect(candidates).toHaveLength(1);
    expect(candidates[0]).toMatchObject({ beatmap_id: null, beatmapset_id: 2, ruleset: "mania" });
  });

  it("deduplicates repeated beatmapsets and respects statusScope filtering", () => {
    const dup = beatmapset(5, "Duplicity Shade", "Sennzai", { status: "loved" });
    const rows = applySearchResult(createRows([song]), "entry-12", [dup, dup], { statusScope: "leaderboard" });
    expect(rows[0].status).toBe("matched");
    expect(rows[0].candidates).toHaveLength(1);

    const rankedOnly = applySearchResult(createRows([song]), "entry-12", [dup], { statusScope: "ranked" });
    expect(rankedOnly[0].status).toBe("unmatched");
  });

  it("forwards NetEase title and artist aliases from backend tracks", () => {
    const entries = entriesFromTracks([
      {
        title: "紅蓮華",
        artist: "織部里沙",
        duration_ms: 237_000,
        title_aliases: ["Gurenge"],
        artist_aliases: ["LiSA"],
      },
    ]);
    expect(entries[0]).toMatchObject({
      titleAliases: ["Gurenge"],
      artistAliases: ["LiSA"],
    });
  });
});
