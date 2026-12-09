import { describe, expect, it } from "vitest";
import type { OnlineBeatmapset } from "../../shared/types/osu";
import {
  MATCH_CONFIDENCE_THRESHOLD,
  MAX_SEARCH_PLANS,
  buildPlaylistSearchPlans,
  dedupeBeatmapsets,
  durationPenalty,
  extractTitleSearchParts,
  matchScore,
  normalizeSongText,
  parsePlaylistId,
  parsePlaylistText,
  pickBestCandidate,
  rankCandidates,
  splitArtists,
} from "./playlistModel";

/** 构造最小可用的谱面集，测试只关心匹配相关的字段。 */
function beatmapset(
  overrides: Partial<OnlineBeatmapset> & Pick<OnlineBeatmapset, "id">,
): OnlineBeatmapset {
  return {
    artist: "Artist",
    title: "Title",
    creator: "Mapper",
    status: "ranked",
    ...overrides,
  } as OnlineBeatmapset;
}

describe("playlist text parsing", () => {
  it("strips leading indexes and splits title from artist", () => {
    const entries = parsePlaylistText(
      ["1. of Ambrosia - Frums", "2、RPG — Yooh", "3) Catch the Glory - D-D-Dice"].join(
        "\n",
      ),
    );
    expect(entries.map((entry) => [entry.title, entry.artist])).toEqual([
      ["of Ambrosia", "Frums"],
      ["RPG", "Yooh"],
      ["Catch the Glory", "D-D-Dice"],
    ]);
  });

  it("keeps the original line number and skips blank lines", () => {
    const entries = parsePlaylistText("\nRPG - Yooh\n\n\nof Ambrosia - Frums\n");
    expect(entries.map((entry) => entry.line)).toEqual([2, 5]);
  });

  it("accepts tab separated rows and title-only rows", () => {
    const entries = parsePlaylistText("RPG\tYooh\nSolo Title\n");
    expect(entries[0].artist).toBe("Yooh");
    expect(entries[1]).toMatchObject({ title: "Solo Title", artist: "" });
  });
});

describe("playlist id parsing", () => {
  it("reads the id from the common link shapes", () => {
    expect(parsePlaylistId("https://music.163.com/playlist?id=8671635818")).toBe(
      "8671635818",
    );
    expect(
      parsePlaylistId("https://music.163.com/#/playlist?id=8671635818"),
    ).toBe("8671635818");
    expect(parsePlaylistId("https://music.163.com/playlist/8671635818")).toBe(
      "8671635818",
    );
    expect(
      parsePlaylistId("https://y.music.163.com/m/playlist?id=8671635818&userid=1"),
    ).toBe("8671635818");
  });

  it("reads the id out of a share message without picking up userid", () => {
    const share =
      "分享Crab_time的歌单《OSU! World Cup 定制Tiebreaker》: https://music.163.com/playlist?id=8671635818&userid=1812035726 (来自@网易云音乐)";
    expect(parsePlaylistId(share)).toBe("8671635818");
  });

  it("accepts a bare numeric id", () => {
    expect(parsePlaylistId("  8671635818  ")).toBe("8671635818");
  });

  it("returns null for plain playlist text so callers fall back to text mode", () => {
    expect(parsePlaylistId("of Ambrosia - Frums")).toBeNull();
    expect(parsePlaylistId("https://music.163.com/")).toBeNull();
    expect(parsePlaylistId("")).toBeNull();
  });
});

describe("artist splitting", () => {
  it("splits the separators that appear in real playlists", () => {
    expect(splitArtists("BilliumMoto / Silentroom / Se-U-Ra")).toEqual([
      "BilliumMoto",
      "Silentroom",
      "Se-U-Ra",
    ]);
    expect(splitArtists("HyuN feat. Sennzai")).toEqual(["HyuN", "Sennzai"]);
    expect(splitArtists("onumi & Akira Complex")).toEqual([
      "onumi",
      "Akira Complex",
    ]);
    expect(splitArtists("D-D-Dice vs. siromaru")).toEqual([
      "D-D-Dice",
      "siromaru",
    ]);
  });

  it("does not split a plain single artist", () => {
    expect(splitArtists("Frums")).toEqual(["Frums"]);
    expect(splitArtists("")).toEqual([]);
  });

  it("keeps the artist filter to the primary artist so the query is not over-constrained", () => {
    const [first] = buildPlaylistSearchPlans(
      {
        title: "Purple Palace",
        artist: "BilliumMoto / Silentroom / Se-U-Ra",
        line: 1,
      },
      "osu",
    );
    expect(first.query.artist).toBe("BilliumMoto");
  });
});

describe("normalization", () => {
  it("drops bracket annotations, punctuation and case", () => {
    expect(normalizeSongText("of Ambrosia (TV Size)")).toBe("of ambrosia");
    expect(normalizeSongText("ΩΩPARTS")).toBe("ωωparts");
    expect(normalizeSongText("RPG!!")).toBe("rpg");
  });
});

describe("match scoring", () => {
  it("scores an exact title and artist as a full match", () => {
    expect(
      matchScore(
        { title: "of Ambrosia", artist: "Frums", line: 1 },
        beatmapset({ id: 1, artist: "Frums", title: "of Ambrosia" }),
      ),
    ).toBe(1);
  });

  it("matches through the unicode title when the romanized one differs", () => {
    // 网易云写 ΩΩPARTS，osu! 的 title 是 OOPARTS，但 title_unicode 保留了原题名。
    const score = matchScore(
      { title: "ΩΩPARTS", artist: "かめりあ", line: 1 },
      beatmapset({
        id: 2,
        artist: "Camellia",
        artist_unicode: "かめりあ",
        title: "OOPARTS",
        title_unicode: "ΩΩPARTS",
      }),
    );
    expect(score).toBe(1);
  });

  it("matches when the two sides use different artist separators", () => {
    const score = matchScore(
      { title: "Duplicity Shade", artist: "Sennzai / HyuN", line: 1 },
      beatmapset({
        id: 3,
        artist: "HyuN feat. Sennzai",
        title: "Duplicity Shade",
      }),
    );
    expect(score).toBe(1);
  });

  it("still scores title-only entries", () => {
    expect(
      matchScore(
        { title: "RPG", artist: "", line: 1 },
        beatmapset({ id: 4, artist: "Yooh", title: "RPG" }),
      ),
    ).toBe(1);
  });
});

describe("candidate ranking", () => {
  it("orders by score and honours the limit", () => {
    const ranked = rankCandidates(
      { title: "RPG", artist: "Yooh", line: 1 },
      [
        beatmapset({ id: 1, title: "Unrelated Song", artist: "Nobody" }),
        beatmapset({ id: 2, title: "RPG", artist: "Yooh" }),
        beatmapset({ id: 3, title: "RPG", artist: "Yooh" }),
      ],
      2,
    );
    expect(ranked).toHaveLength(2);
    expect(ranked.every((item) => item.beatmapset.title === "RPG")).toBe(true);
    // 同分时用 id 升序，保证刷新后顺序稳定。
    expect(ranked.map((item) => item.beatmapset.id)).toEqual([2, 3]);
  });
});

describe("best candidate picking", () => {
  const entry = { title: "RPG", artist: "Yooh", line: 1 };

  it("prefers the most favourited version when the matches are equally good", () => {
    const picked = pickBestCandidate(entry, [
      beatmapset({ id: 1, artist: "Yooh", title: "RPG", favourite_count: 5 }),
      beatmapset({ id: 2, artist: "Yooh", title: "RPG", favourite_count: 900 }),
    ]);
    expect(picked?.beatmapset.id).toBe(2);
  });

  it("refuses a popular map that is only a loose text match", () => {
    // 前者标题完全一致，后者只是包含关系且分数明显更低。
    const picked = pickBestCandidate(entry, [
      beatmapset({ id: 1, artist: "Yooh", title: "RPG", favourite_count: 10 }),
      beatmapset({
        id: 2,
        artist: "Yooh",
        title: "RPG Extended Mix",
        favourite_count: 99999,
      }),
    ]);
    expect(picked?.beatmapset.id).toBe(1);
  });

  it("returns null when nothing clears the confidence threshold", () => {
    expect(
      pickBestCandidate(entry, [
        beatmapset({ id: 1, title: "Totally Different", artist: "Nobody" }),
      ]),
    ).toBeNull();
  });

  it("returns null for an empty candidate list", () => {
    expect(pickBestCandidate(entry, [])).toBeNull();
  });

  it("keeps approved maps but drops non-ranked ones by default", () => {
    const picked = pickBestCandidate(entry, [
      beatmapset({ id: 1, artist: "Yooh", title: "RPG", status: "loved" }),
      beatmapset({ id: 2, artist: "Yooh", title: "RPG", status: "approved" }),
    ]);
    expect(picked?.beatmapset.id).toBe(2);
  });

  it("can look outside ranked maps when asked", () => {
    const picked = pickBestCandidate(
      entry,
      [beatmapset({ id: 1, artist: "Yooh", title: "RPG", status: "loved" })],
      { rankedOnly: false },
    );
    expect(picked?.beatmapset.id).toBe(1);
  });

  it("rejects a contained title when the artist does not agree", () => {
    // 0.7（包含关系）× 0.75 = 0.525：旧阈值 0.45 会放它进来，实测这类几乎都是错的。
    const weak = pickBestCandidate(entry, [
      beatmapset({ id: 1, title: "RPG Something Else", artist: "Nobody" }),
    ]);
    expect(weak).toBeNull();
  });

  it("rejects a title that only shares a few words, even when the artist matches", () => {
    // 实测反馈：50% 左右的匹配绝大多数是错的，歌手对上也不足以救回一个不相干的标题。
    const weak = pickBestCandidate(
      { title: "RPG Another World", artist: "Yooh", line: 1 },
      [beatmapset({ id: 1, title: "RPG Ultimate Mix", artist: "Yooh" })],
    );
    expect(weak).toBeNull();
  });

  it("keeps a contained title when the artist agrees", () => {
    const picked = pickBestCandidate(entry, [
      beatmapset({ id: 1, title: "RPG Extended Mix", artist: "Yooh" }),
    ]);
    // 0.7 × 0.75 + 1.0 × 0.25 = 0.775
    expect(picked?.score).toBeGreaterThanOrEqual(MATCH_CONFIDENCE_THRESHOLD);
  });

  it("does not auto-accept an exact title when the artist is completely different", () => {
    // 同名不同曲：标题罗马字后完全一样，实际是两位不同艺人的不同作品。
    // 0.75 × 0.6 = 0.45，低于自动收录阈值，退化成「待确认」。
    const picked = pickBestCandidate(entry, [
      beatmapset({ id: 1, title: "RPG", artist: "Someone Else Entirely" }),
    ]);
    expect(picked).toBeNull();
  });

  it("keeps the candidate available for manual picking even when rejected", () => {
    const other = beatmapset({ id: 1, title: "REFLECTION", artist: "東京女子流" });
    const ranked = rankCandidates(
      { title: "REFLECTION", artist: "Batsu / Rekanan", line: 1 },
      [other],
    );
    // 不自动收录，但仍要给用户一个可以手选的候选，否则「未找到」里什么都没有。
    expect(ranked).toHaveLength(1);
    expect(ranked[0].score).toBeCloseTo(0.45, 5);
  });
});

describe("duration and artist penalties", () => {
  const makeSet = (lengths: number[]) => beatmapset({
    id: 9,
    title: "RPG",
    artist: "Yooh",
    beatmaps: lengths.map((length, index) => ({
      id: 90 + index,
      beatmapset_id: 9,
      difficulty_rating: 4 + index,
      mode: "osu",
      status: "ranked",
      total_length: length,
      version: `Diff ${index}`,
    })),
  });

  it("ignores duration when the entry has none", () => {
    expect(durationPenalty(undefined, makeSet([200]))).toBe(1);
  });

  it("does not punish a match within the platform jitter window", () => {
    // 3:20 的曲子，谱面 200 秒，差 0。
    expect(durationPenalty(200_000, makeSet([200]))).toBe(1);
    expect(durationPenalty(213_000, makeSet([200]))).toBe(1);
  });

  it("penalises a clip-sized difference but still keeps the song", () => {
    // 歌单原曲（260s）比谱面（200s）长 60s（常见 TV Size / Cut Ver.），非对称温和衰减 0.88。
    expect(durationPenalty(260_000, makeSet([200]))).toBeCloseTo(0.88, 5);
  });

  it("punishes a difference that suggests another song entirely", () => {
    // 原曲 400s vs 谱面 200s（差 200s > 160s）降至 0.3；反之原曲 90s vs 谱面 240s（谱面反长 150s）陡降到 0.2。
    expect(durationPenalty(400_000, makeSet([200]))).toBeCloseTo(0.3, 5);
    expect(durationPenalty(90_000, makeSet([240]))).toBeCloseTo(0.2, 5);
  });

  it("compares against the closest difficulty, so a TV Size map still matches the full song", () => {
    // 谱面集同时有 90 秒的 TV Size 与 240 秒的完整版。
    expect(durationPenalty(85_000, makeSet([90, 240]))).toBe(1);
    expect(durationPenalty(240_000, makeSet([90, 240]))).toBe(1);
  });

  it("multiplies both penalties instead of letting one cancel the other", () => {
    const set = makeSet([200]);
    const score = matchScore(
      // 标题全等、歌手零匹配、时长差 60 秒
      { title: "RPG", artist: "Batsu", line: 1, durationMs: 260_000 },
      set,
    );
    // 0.75 × 0.6（歌手）× 0.88（非对称剪辑版时长）
    expect(score).toBeCloseTo(0.396, 4);
  });
});

describe("playlist search plans", () => {
  it("uses field filters instead of free text so unrelated maps are never recalled", () => {
    const [first] = buildPlaylistSearchPlans(
      { title: "RPG", artist: "Yooh", line: 1 },
      "osu",
    );
    expect(first.label).toBe("title+artist");
    expect(first.query).toMatchObject({
      // 自由文本必须留空：`q=RPG Yooh` 会把任何含这两个词的谱面召回。
      query: "",
      title: "RPG",
      artist: "Yooh",
      status: "leaderboard",
      sort: "relevance_desc",
      ruleset: "osu",
    });
  });

  it("strips version brackets before searching, because osu! titles do not carry them", () => {
    const [first] = buildPlaylistSearchPlans(
      { title: "RPG (TV Size)", artist: "Yooh", line: 1 },
      "osu",
    );
    expect(first.query.title).toBe("RPG");
  });

  it("adds a unicode pass only for non-ascii titles", () => {
    const ascii = buildPlaylistSearchPlans(
      { title: "RPG", artist: "Yooh", line: 1 },
      "osu",
    );
    expect(ascii.map((plan) => plan.label)).toEqual(["title+artist", "title-only"]);

    const japanese = buildPlaylistSearchPlans(
      { title: "打上花火", artist: "DAOKO", line: 1 },
      "osu",
    );
    expect(japanese.map((plan) => plan.label)).toEqual([
      "title+artist",
      "title-unicode",
      "title-only",
    ]);
    expect(japanese[1].query).toMatchObject({ title: "", title_unicode: "打上花火" });
  });

  it("falls back to a title-only search when the artist field cannot match", () => {
    const plans = buildPlaylistSearchPlans(
      { title: "Duplicity Shade", artist: "Sennzai / HyuN", line: 1 },
      "osu",
    );
    const last = plans[plans.length - 1];
    expect(last).toMatchObject({ label: "title-only" });
    expect(last.query.artist).toBe("");
  });

  it("returns no plan when the entry has no usable title", () => {
    expect(buildPlaylistSearchPlans({ title: "  ", artist: "Yooh", line: 1 }, "osu")).toEqual([]);
  });

  it("supports multi-mode null ruleset, status scopes, single-variable aliases within cap, and default-off free text", () => {
    const plans = buildPlaylistSearchPlans(
      {
        title: "紅蓮華",
        artist: "織部里沙",
        line: 1,
        titleAliases: ["Gurenge"],
        artistAliases: ["LiSA"],
      },
      null,
      { statusScope: "ranked" },
    );
    expect(plans.length).toBeLessThanOrEqual(MAX_SEARCH_PLANS);
    expect(plans.every((plan) => plan.query.ruleset === null && plan.query.status === "ranked")).toBe(true);
    expect(plans.map((plan) => plan.label)).toContain("title+artist-alias");
    expect(plans.map((plan) => plan.label)).toContain("title-alias+artist");
    expect(plans.map((plan) => plan.label)).not.toContain("free-text");

    const withFallback = buildPlaylistSearchPlans(
      { title: "RPG", artist: "Yooh", line: 1 },
      "mania",
      { statusScope: "any", allowFreeTextFallback: true },
    );
    const lastFallback = withFallback[withFallback.length - 1];
    expect(lastFallback?.label).toBe("free-text");
    expect(lastFallback?.query.query).toBe("RPG Yooh");
  });
});

describe("title cleaning, short-word guard, CJK bigram, and status priority", () => {
  it("strips whitelisted suffixes, extracts feat artists, splits cross-script slash, and guards non-noise", () => {
    expect(extractTitleSearchParts("Blue Zenith - 2020 Remaster")).toEqual({
      primary: "Blue Zenith",
      aliases: [],
      featuredArtists: [],
    });
    expect(extractTitleSearchParts("Duplicity Shade feat. Sennzai")).toEqual({
      primary: "Duplicity Shade",
      aliases: [],
      featuredArtists: ["Sennzai"],
    });
    expect(extractTitleSearchParts("打上花火 / Uchiage Hanabi")).toEqual({
      primary: "打上花火",
      aliases: ["Uchiage Hanabi"],
      featuredArtists: [],
    });
    expect(extractTitleSearchParts("千本桜 (Senbonzakura)")).toEqual({
      primary: "千本桜",
      aliases: ["Senbonzakura"],
      featuredArtists: [],
    });
    expect(extractTitleSearchParts("AC/DC - Chapter II").primary).toBe("AC/DC - Chapter II");
    expect(extractTitleSearchParts("Ｂｌｕｅ　Ｚｅｎｉｔｈ").primary).toBe("Blue Zenith");
  });

  it("blocks ultra-short Latin titles from false-positive includes matches", () => {
    const score = matchScore(
      { title: "Go", artist: "Artist", line: 1 },
      beatmapset({ id: 1, title: "Go Beyond The Endless Horizon", artist: "Artist" }),
    );
    expect(score).toBe(0);
  });

  it("scores near-identical CJK titles via character bigrams instead of collapsing to zero", () => {
    const score = matchScore(
      { title: "最終鬼畜妹フランドール", artist: "ビートまりお", line: 1 },
      beatmapset({ id: 1, title: "最終鬼畜妹フランドールS", artist: "ビートまりお" }),
    );
    expect(score).toBeGreaterThanOrEqual(MATCH_CONFIDENCE_THRESHOLD);
  });

  it("cross-matches NetEase title and artist aliases without artist mismatch penalty", () => {
    const score = matchScore(
      {
        title: "红莲华",
        artist: "织部里沙",
        line: 1,
        titleAliases: ["Gurenge"],
        artistAliases: ["LiSA"],
      },
      beatmapset({ id: 1, title: "Gurenge", artist: "LiSA" }),
    );
    expect(score).toBe(1);
  });

  it("accepts Loved maps by default in leaderboard scope while keeping Ranked ahead in tie bands", () => {
    const lovedOnly = pickBestCandidate(
      { title: "Fields Of Despair", artist: "DragonForce", line: 1 },
      [beatmapset({ id: 10, title: "Fields Of Despair", artist: "DragonForce", status: "loved", favourite_count: 5000 })],
    );
    expect(lovedOnly?.beatmapset.id).toBe(10);

    const tie = pickBestCandidate(
      { title: "Fields Of Despair", artist: "DragonForce", line: 1 },
      [
        beatmapset({ id: 10, title: "Fields Of Despair", artist: "DragonForce", status: "loved", favourite_count: 9000 }),
        beatmapset({ id: 11, title: "Fields Of Despair", artist: "DragonForce", status: "ranked", favourite_count: 200 }),
      ],
    );
    expect(tie?.beatmapset.id).toBe(11);

    const rankedOnly = pickBestCandidate(
      { title: "Fields Of Despair", artist: "DragonForce", line: 1 },
      [beatmapset({ id: 10, title: "Fields Of Despair", artist: "DragonForce", status: "loved" })],
      { statusScope: "ranked" },
    );
    expect(rankedOnly).toBeNull();
  });

  it("dedupes beatmapsets by id while preserving order", () => {
    const sets = dedupeBeatmapsets([
      beatmapset({ id: 2 }),
      beatmapset({ id: 1 }),
      beatmapset({ id: 2 }),
    ]);
    expect(sets.map((s) => s.id)).toEqual([2, 1]);
  });
});
