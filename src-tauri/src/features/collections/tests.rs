//! collections 功能的集成测试：Stable/Lazer 刷新前置条件、collection.db 编解码、
//! 分享码往返、导入元数据解析、本地缓存失效与数据迁移行为。
use std::{
    collections::{BTreeMap, HashMap},
    fs,
};

use md5::{Digest, Md5};

use super::*;
use super::{
    downloads::parse_archive_beatmap,
    service::{LocalPresenceCacheEntry, cached_local_presence, candidate_to_entry},
    share::{SharePayload, decode_share, encode_share},
    stable::{
        StableCollection, StableDb, encode_stable_db, parse_stable_db, stable_collection_entry,
    },
};

/// lazer 数据目录损坏（client.realm 非法）时刷新应失败，且不改动已保存的
/// 收藏数据。显式覆盖为合法形态目录，屏蔽开发机上的 lazer 自动探测。
#[tokio::test]
async fn lazer_refresh_reports_invalid_realm_without_changing_collections() {
    let directory = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("client.realm"), b"broken realm").unwrap();
    fs::create_dir(source.path().join("files")).unwrap();
    let state = crate::state::AppState::new(directory.path()).unwrap();
    state
        .local_analysis
        .set_source(
            crate::features::local_analysis::LocalClient::Lazer,
            source.path(),
        )
        .unwrap();
    state.collections.create("keep", "test").unwrap();
    let before = fs::read(directory.path().join("collections.json")).unwrap();
    let error = stable::refresh_impl(crate::features::local_analysis::LocalClient::Lazer, &state)
        .await
        .expect_err("broken realm must not appear to be a successful refresh");
    assert_eq!(error.code, "COLLECTION_PARSE_FAILED");
    assert_eq!(
        fs::read(directory.path().join("collections.json")).unwrap(),
        before
    );
}

/// lazer 来源在数据目录有效时可本地读取且只读。
#[test]
fn lazer_collection_source_is_available_and_read_only() {
    let directory = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("client.realm"), []).unwrap();
    fs::create_dir(source.path().join("files")).unwrap();
    let state = crate::state::AppState::new(directory.path()).unwrap();
    state
        .local_analysis
        .set_source(
            crate::features::local_analysis::LocalClient::Lazer,
            source.path(),
        )
        .unwrap();
    let lazer = stable::source_statuses(&state)
        .into_iter()
        .find(|s| s.client == crate::features::local_analysis::LocalClient::Lazer)
        .unwrap();
    assert!(lazer.available);
    assert!(lazer.read_only);
    assert!(lazer.message.contains("只读"));
}

/// 构造最小可用的本地谱面摘要，供 lazer 收藏夹解析测试命中本地索引。
fn lazer_local_summary() -> crate::features::local_analysis::LocalBeatmapSummary {
    use crate::domain::Ruleset;
    use crate::features::local_analysis::{LocalBeatmapSummary, LocalResourceRef};
    LocalBeatmapSummary {
        resource: LocalResourceRef {
            resource_id: "lazer:fixture".into(),
            client: crate::features::local_analysis::LocalClient::Lazer,
            content_hash: "cafe".into(),
            logical_path: Some("fixture.osu".into()),
        },
        set_key: "online:2588665".into(),
        set_grouping_inferred: false,
        beatmap_id: Some(5775199),
        beatmap_set_id: Some(2588665),
        title: "tree".into(),
        title_unicode: "tree".into(),
        artist: "artist".into(),
        artist_unicode: "artist".into(),
        creator: "mapper".into(),
        difficulty_name: "Another".into(),
        ruleset: Ruleset::Osu,
        format_version: 14,
        stars: Some(5.25),
        max_pp: Some(300.0),
        max_combo: Some(900),
        bpm: 180.0,
        length_ms: 120_000.0,
        object_count: 800,
        cs: 4.0,
        ar: 9.2,
        od: 8.0,
        hp: 6.0,
        average_nps: 4.0,
        peak_nps: 6.0,
        modified_at: None,
        analysis_status: "ready".into(),
    }
}

/// lazer 收藏镜像：命中本地索引的条目带全元数据，未命中的沿用旧条目或生成占位；
/// 文件夹只读、不参与 stable 同步，ID 与条目跨刷新保持稳定。
#[test]
fn build_lazer_folders_resolves_entries_and_marks_read_only() {
    let realm_collections = vec![
        crate::features::local_analysis::lazer_realm::LazerRealmCollection {
            id: "abc123".into(),
            name: "favourites".into(),
            md5_hashes: vec!["FEDCBA".into(), "012345".into(), "UNKNOWN".into()],
            last_modified: Some("2026-01-02T03:04:05+00:00".into()),
        },
    ];
    let mut resolved = BTreeMap::new();
    resolved.insert("fedcba".into(), lazer_local_summary());
    let mut previous_by_id = HashMap::new();
    previous_by_id.insert(
        "lazer:abc123".into(),
        vec![CollectionEntry {
            id: "keep".into(),
            beatmap_id: Some(42),
            beatmapset_id: Some(7),
            checksum: Some("012345".into()),
            ruleset: Some("osu".into()),
            difficulty_name: "Old".into(),
            title: "Known song".into(),
            artist: "Known artist".into(),
            creator: "Known mapper".into(),
            resolved: true,
        }],
    );

    let folders = lazer::build_lazer_folders(
        &realm_collections,
        &resolved,
        &previous_by_id,
        "2026-02-03T00:00:00+00:00",
    );

    assert_eq!(folders.len(), 1);
    let folder = &folders[0];
    assert_eq!(folder.id, "lazer:abc123");
    assert_eq!(folder.name, "favourites");
    assert_eq!(folder.source, CollectionSource::Lazer);
    assert!(folder.read_only);
    assert!(!folder.participates_in_stable());
    assert_eq!(folder.updated_at, "2026-01-02T03:04:05+00:00");
    assert_eq!(folder.entries.len(), 3);
    // 本地命中：填全元数据并标记已解析。
    let hit = &folder.entries[0];
    assert_eq!(hit.beatmap_id, Some(5775199));
    assert_eq!(hit.title, "tree");
    assert!(hit.resolved);
    // 未命中但旧条目存在：沿用旧条目并刷新校验和大小写。
    let preserved = &folder.entries[1];
    assert_eq!(preserved.id, "keep");
    assert_eq!(preserved.title, "Known song");
    assert_eq!(preserved.checksum.as_deref(), Some("012345"));
    // 两者皆无：生成占位条目。
    let placeholder = &folder.entries[2];
    assert!(!placeholder.resolved);
    assert_eq!(placeholder.checksum.as_deref(), Some("unknown"));
}
/// collection.db 二进制编解码需保留 Unicode 收藏名。
#[test]
fn stable_db_round_trip_unicode() {
    let db = StableDb {
        version: 20200101,
        folders: vec![StableCollection {
            name: "测试合集".into(),
            checksums: vec!["abc".into()],
        }],
    };
    assert_eq!(
        parse_stable_db(&encode_stable_db(&db).unwrap())
            .unwrap()
            .folders[0]
            .name,
        "测试合集"
    );
}
/// 本地索引过期时刷新应沿用既有条目的元数据，仅更新 checksum。
#[test]
fn stable_refresh_preserves_known_entry_when_local_index_is_stale() {
    let previous = CollectionEntry {
        id: "entry-1".into(),
        beatmap_id: Some(123),
        beatmapset_id: Some(456),
        checksum: Some("ABCDEF".into()),
        ruleset: Some("osu".into()),
        difficulty_name: "Insane".into(),
        title: "Known song".into(),
        artist: "Known artist".into(),
        creator: "Known mapper".into(),
        resolved: true,
    };

    let refreshed = stable_collection_entry("abcdef".into(), None, Some(&previous));

    assert_eq!(refreshed.id, previous.id);
    assert_eq!(refreshed.title, previous.title);
    assert_eq!(refreshed.checksum.as_deref(), Some("abcdef"));
    assert!(refreshed.resolved);
}
/// 分享码编解码往返应保留基本信息。
#[test]
fn share_round_trip() {
    let payload = SharePayload {
        version: 1,
        name: "A".into(),
        creator: "B".into(),
        created_at: "x".into(),
        exported_at: "y".into(),
        entries: Vec::new(),
    };
    assert_eq!(
        decode_share(&encode_share(&payload).unwrap()).unwrap().name,
        "A"
    );
}
/// 紧凑格式下线上条目仅靠谱面/难度 ID 即可往返还原。
#[test]
fn compact_share_preserves_online_difficulty_ids() {
    let entry = CollectionEntry {
        id: "local".into(),
        beatmap_id: Some(1_234_567),
        beatmapset_id: Some(765_432),
        checksum: None,
        ruleset: Some("osu".into()),
        difficulty_name: "Ignored in compact form".into(),
        title: "Large repeated display data is omitted".into(),
        artist: "Artist".into(),
        creator: "Mapper".into(),
        resolved: true,
    };
    let payload = SharePayload {
        version: 1,
        name: "Massive list".into(),
        creator: "OPP".into(),
        created_at: "x".into(),
        exported_at: "y".into(),
        entries: vec![entry],
    };
    let decoded = decode_share(&encode_share(&payload).unwrap()).unwrap();
    assert_eq!(decoded.entries[0].beatmap_id, Some(1_234_567));
    assert_eq!(decoded.entries[0].beatmapset_id, Some(765_432));
}

/// 下载的 .osu 元数据应产出完整候选（含内容 MD5 checksum 与 Unicode 标题）。
#[test]
fn downloaded_beatmap_metadata_supplies_collection_checksum() {
    let bytes = br#"osu file format v14

[General]
Mode:3

[Metadata]
Title:Test Song
TitleUnicode:Unicode Title
Artist:Test Artist
Creator:Mapper
Version:Another
BeatmapID:456
BeatmapSetID:123
"#;
    let (beatmap_id, parsed) = parse_archive_beatmap(bytes);
    assert_eq!(beatmap_id, Some(456));
    assert_eq!(parsed.beatmapset_id, Some(123));
    assert_eq!(parsed.ruleset.as_deref(), Some("mania"));
    assert_eq!(parsed.title, "Unicode Title");
    assert_eq!(parsed.difficulty_name, "Another");
    assert_eq!(parsed.checksum, format!("{:x}", Md5::digest(bytes)));
}

/// 2014 前的老 .osu 元数据没有任何 ID 字段：难度 ID 解析为 None，
/// 但标题/难度名/MD5 仍可用于条目回填。
#[test]
fn legacy_beatmap_without_ids_still_supplies_title_and_checksum() {
    let bytes = br#"osu file format v5

[Metadata]
Title:Mythologia's End
Artist:Hatsune Miku
Creator:val0108
Version:Myth0108ia
"#;
    let (beatmap_id, parsed) = parse_archive_beatmap(bytes);
    assert_eq!(beatmap_id, None);
    assert_eq!(parsed.beatmapset_id, None);
    assert_eq!(parsed.title, "Mythologia's End");
    assert_eq!(parsed.difficulty_name, "Myth0108ia");
    assert_eq!(parsed.checksum, format!("{:x}", Md5::digest(bytes)));
}

/// 仅有线上 checksum 的候选不得被误标为本地已解析。
#[test]
fn online_checksum_does_not_claim_the_beatmap_is_local() {
    let online = candidate_to_entry(CollectionCandidate {
        beatmap_id: Some(5775199),
        beatmapset_id: Some(2588665),
        checksum: Some("05b5b08930762a1952f37db991e16c62".into()),
        ruleset: Some("osu".into()),
        difficulty_name: "test".into(),
        title: "tree".into(),
        artist: "artist".into(),
        creator: "mapper".into(),
        local_client: None,
        local_resource_id: None,
    });
    assert!(!online.resolved);
}

/// 批量插入按 beatmap_id → 校验和 → 谱面集 ID 三级去重：
/// 难度条目登记难度 ID 与校验和，占位条目只按谱面集 ID 匹配占位条目。
#[test]
fn add_entries_bulk_deduplicates_across_key_tiers() {
    let directory = tempfile::tempdir().unwrap();
    let state = crate::state::AppState::new(directory.path()).unwrap();
    let folder = state.collections.create("恢复", "test").unwrap();
    let candidate =
        |beatmap_id: Option<i32>, checksum: Option<&str>, set_id: Option<i32>, difficulty: &str| {
            CollectionCandidate {
                beatmap_id,
                beatmapset_id: set_id,
                checksum: checksum.map(str::to_string),
                ruleset: None,
                difficulty_name: difficulty.into(),
                title: "T".into(),
                artist: "A".into(),
                creator: "C".into(),
                local_client: None,
                local_resource_id: None,
            }
        };
    let added = state
        .collections
        .add_entries_bulk(
            &folder.id,
            vec![
                candidate(Some(1), Some("AAA"), Some(10), "Easy"),
                candidate(Some(1), None, Some(10), "重复：按 beatmap_id"),
                candidate(None, Some("aaa"), Some(10), "重复：按校验和忽略大小写"),
                candidate(None, None, Some(11), "占位条目"),
                candidate(None, None, Some(11), "重复：按谱面集 ID 的占位条目"),
                candidate(Some(2), None, Some(10), "Another"),
            ],
        )
        .unwrap();
    assert_eq!(added, 3);
    assert_eq!(
        state.collections.folder(&folder.id).unwrap().entries.len(),
        3
    );
    // 对已有条目再次批量插入：占位与难度各命中一级，仅新的占位集合计入。
    assert_eq!(
        state
            .collections
            .add_entries_bulk(
                &folder.id,
                vec![
                    candidate(None, None, Some(11), "再次占位"),
                    candidate(Some(2), None, Some(10), "再次难度"),
                    candidate(None, None, Some(12), "新的占位集合"),
                ],
            )
            .unwrap(),
        1
    );
}

/// 本地存在性缓存以扫描批次为界，新扫描开始后旧结果作废。
#[test]
fn local_presence_cache_expires_after_a_new_scan() {
    let mut cache = HashMap::new();
    cache.insert(
        "abc".into(),
        LocalPresenceCacheEntry {
            present: true,
            scan_at: Some("scan-1".into()),
        },
    );
    assert_eq!(
        cached_local_presence(&cache, "abc", &Some("scan-1".into())),
        Some(true)
    );
    assert_eq!(
        cached_local_presence(&cache, "abc", &Some("scan-2".into())),
        None
    );
}

/// 收藏数据应迁移为按文件夹分片的原子存储，主文件不再包含条目明细。
#[test]
fn collections_are_migrated_to_atomic_folder_shards() {
    let directory = tempfile::tempdir().expect("app data");
    let service = CollectionService::new(directory.path()).expect("service");
    let folder = service
        .create("Large library", "tester")
        .expect("create folder");
    let second = service.create("Second", "tester").expect("second folder");
    let metadata = fs::read_to_string(directory.path().join("collections.json")).expect("metadata");
    assert!(!metadata.contains("Large library"));
    assert_eq!(
        fs::read_dir(directory.path().join("collections-data"))
            .expect("shards")
            .count(),
        2
    );

    let reloaded = CollectionService::new(directory.path()).expect("reload");
    let snapshot = reloaded.snapshot(Vec::new()).expect("snapshot");
    assert_eq!(snapshot.folders, vec![folder, second]);
}

/// OPP 图池收藏默认不写入 collection.db，显式开启同步后才参与。
#[test]
fn opp_only_pools_are_excluded_from_stable_bytes_until_explicitly_enabled() {
    let directory = tempfile::tempdir().unwrap();
    let service = CollectionService::new(directory.path()).unwrap();
    let ordinary = service.create("Ordinary", "user").unwrap();
    let pool = service
        .replace_tournament_pool(
            "tournament:opp:https://example.com/pool",
            "Pool",
            vec![CollectionCandidate {
                beatmap_id: Some(10),
                beatmapset_id: Some(20),
                checksum: Some("abc".into()),
                ruleset: Some("osu".into()),
                difficulty_name: "Hard".into(),
                title: "Song".into(),
                artist: "Artist".into(),
                creator: "Mapper".into(),
                local_client: None,
                local_resource_id: None,
            }],
            None,
        )
        .unwrap();
    service.rename(&pool.id, "My pool").unwrap();
    assert!(!service.folder(&pool.id).unwrap().pending_write);
    let db = stable::stable_db_for_write(&service.value.lock().unwrap()).0;
    let written = parse_stable_db(&encode_stable_db(&db).unwrap()).unwrap();
    assert_eq!(written.folders.len(), 1);
    assert_eq!(written.folders[0].name, ordinary.name);
    service.enable_stable_sync(&pool.id).unwrap();
    assert!(service.folder(&pool.id).unwrap().pending_write);
    let db = stable::stable_db_for_write(&service.value.lock().unwrap()).0;
    let written = parse_stable_db(&encode_stable_db(&db).unwrap()).unwrap();
    assert_eq!(written.folders.len(), 2);
    assert_eq!(written.folders[1].checksums, vec!["abc"]);
    drop(service);
    let reloaded = CollectionService::new(directory.path()).unwrap();
    assert!(reloaded.folder(&pool.id).unwrap().stable_sync);
}

/// 反序列化缺失 `stable_sync`/`pool` 字段的旧数据时保持既有同步行为。
#[test]
fn legacy_collections_default_to_existing_sync_behavior() {
    let directory = tempfile::tempdir().unwrap();
    let service = CollectionService::new(directory.path()).unwrap();
    let folder = service.create("Legacy", "user").unwrap();
    let mut value = serde_json::to_value(folder).unwrap();
    value.as_object_mut().unwrap().remove("stable_sync");
    value.as_object_mut().unwrap().remove("pool");
    let legacy: CollectionFolder = serde_json::from_value(value).unwrap();
    assert!(legacy.participates_in_stable());
    assert!(legacy.pool.is_none());
}

/// 同名收藏夹写回时必须合并为单个条目：osu! 按名称加载收藏夹，
/// collection.db 出现重名会在重复项处中断并丢弃它及其后的全部收藏夹。
#[test]
fn stable_write_merges_duplicate_collection_names() {
    let directory = tempfile::tempdir().unwrap();
    let service = CollectionService::new(directory.path()).unwrap();
    let make_pool = |beatmap_id: i32, checksum: &str| CollectionCandidate {
        beatmap_id: Some(beatmap_id),
        beatmapset_id: Some(beatmap_id + 100),
        checksum: Some(checksum.into()),
        ruleset: Some("osu".into()),
        difficulty_name: "Hard".into(),
        title: "Song".into(),
        artist: "Artist".into(),
        creator: "Mapper".into(),
        local_client: None,
        local_resource_id: None,
    };
    let first = service
        .replace_tournament_pool(
            "tournament:opp:https://example.com/a",
            "Dup",
            vec![make_pool(1, "aaaa1111aaaa1111aaaa1111aaaa1111")],
            None,
        )
        .unwrap();
    let second = service
        .replace_tournament_pool(
            "tournament:opp:https://example.com/b",
            "Dup",
            vec![
                make_pool(2, "bbbb2222bbbb2222bbbb2222bbbb2222"),
                make_pool(3, "aaaa1111aaaa1111aaaa1111aaaa1111"),
            ],
            None,
        )
        .unwrap();
    let tail = service.create("Tail", "user").unwrap();
    service.enable_stable_sync(&first.id).unwrap();
    service.enable_stable_sync(&second.id).unwrap();
    let db = stable::stable_db_for_write(&service.value.lock().unwrap()).0;
    let written = parse_stable_db(&encode_stable_db(&db).unwrap()).unwrap();
    assert_eq!(written.folders.len(), 2);
    assert_eq!(written.folders[0].name, "Dup");
    // 并集去重且保持首次出现顺序，重复条目不计入 skipped。
    assert_eq!(
        written.folders[0].checksums,
        vec![
            "aaaa1111aaaa1111aaaa1111aaaa1111",
            "bbbb2222bbbb2222bbbb2222bbbb2222"
        ]
    );
    // 重名之后的收藏夹仍然完整写出，不再被游戏侧连带丢弃。
    assert_eq!(written.folders[1].name, tail.name);
    let _ = &second;
}

/// 参与stable 同步的收藏夹之间禁止重名（创建与重命名都校验），
/// 与 lazer 只读镜像同名不受限制。
#[test]
fn collection_names_must_be_unique_for_stable_sync() {
    let directory = tempfile::tempdir().unwrap();
    let service = CollectionService::new(directory.path()).unwrap();
    let folder = service.create("Mirror", "user").unwrap();
    let error = service.create("Mirror", "user").unwrap_err();
    assert_eq!(error.code, "INVALID_COLLECTION_NAME");
    let other = service.create("Other", "user").unwrap();
    let error = service.rename(&other.id, "Mirror").unwrap_err();
    assert_eq!(error.code, "INVALID_COLLECTION_NAME");
    // 重命名为自身当前名称不应被误判为冲突。
    service.rename(&folder.id, "Mirror").unwrap();
    // lazer 只读镜像不参与 collection.db 写回，允许同名。
    let lazer = service.create("Lazer twin", "user").unwrap();
    {
        let mut file = service.value.lock().unwrap();
        let mirror = file.folders.iter_mut().find(|f| f.id == lazer.id).unwrap();
        mirror.source = CollectionSource::Lazer;
        mirror.read_only = true;
    }
    service.create("Lazer twin", "user").unwrap();
}

/// 「读取 Stable」差异预览与镜像应用：游戏侧新增导入、同名更新以游戏侧为准；
/// 游戏侧已删除的 Stable 来源与已写回过的 OPP 收藏夹随之删除（删除传播），
/// 从未写回的 OPP 收藏夹保留；无校验和的在线条目不参与比对且应用后保留。
#[tokio::test]
async fn stable_refresh_preview_and_apply_mirror_game_side() {
    let directory = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    // stable 目录需包含 Songs 才能通过来源识别。
    fs::create_dir(source.path().join("Songs")).unwrap();
    let state = crate::state::AppState::new(directory.path()).unwrap();
    state
        .local_analysis
        .set_source(
            crate::features::local_analysis::LocalClient::Stable,
            source.path(),
        )
        .unwrap();
    let make_candidate = |beatmap_id: i32, checksum: Option<&str>| CollectionCandidate {
        beatmap_id: Some(beatmap_id),
        beatmapset_id: Some(beatmap_id + 100),
        checksum: checksum.map(str::to_string),
        ruleset: Some("osu".into()),
        difficulty_name: "Hard".into(),
        title: "Song".into(),
        artist: "Artist".into(),
        creator: "Mapper".into(),
        local_client: None,
        local_resource_id: None,
    };

    // OPP 侧：Shared 含本地条目与在线添加条目（无校验和）；
    // WrittenBefore 模拟“已写回过”（pending_write 已清除），NeverWritten 从未写回。
    let shared = state.collections.create("Shared", "user").unwrap();
    state
        .collections
        .add_entries(
            &shared.id,
            vec![
                make_candidate(1, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")),
                make_candidate(99, None),
            ],
        )
        .unwrap();
    let written = state.collections.create("WrittenBefore", "user").unwrap();
    state.collections.create("NeverWritten", "user").unwrap();
    {
        let mut file = state.collections.value.lock().unwrap();
        let folder = file
            .folders
            .iter_mut()
            .find(|folder| folder.id == written.id)
            .unwrap();
        folder.pending_write = false;
    }

    // 游戏侧：新增 FromGame、Shared 比 OPP 多一个难度；两个 OPP 新建夹均已删除。
    fs::write(
        source.path().join("collection.db"),
        encode_stable_db(&StableDb {
            version: 20200101,
            folders: vec![
                StableCollection {
                    name: "FromGame".into(),
                    checksums: vec!["cccc3333cccc3333cccc3333cccc3333".into()],
                },
                StableCollection {
                    name: "Shared".into(),
                    checksums: vec![
                        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                        "bbbb2222bbbb2222bbbb2222bbbb2222".into(),
                    ],
                },
            ],
        })
        .unwrap(),
    )
    .unwrap();

    let collections = std::sync::Arc::clone(&state.collections);
    let preview =
        stable::preview_stable_refresh(&source.path().join("collection.db"), &collections).unwrap();
    assert!(preview.has_changes);
    assert_eq!(
        preview
            .additions
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["FromGame"]
    );
    assert_eq!(preview.updates.len(), 1);
    assert_eq!(preview.updates[0].name, "Shared");
    // 在线条目（beatmap 99，无校验和）不计入差异，只报游戏侧新增的 bbbb…。
    assert_eq!(preview.updates[0].entries_added, 1);
    assert_eq!(preview.updates[0].entries_removed, 0);
    assert!(preview.updates[0].pending_overwrite);
    assert_eq!(
        preview
            .removals
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["WrittenBefore"]
    );
    assert_eq!(
        preview
            .preserved
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["NeverWritten"]
    );
    // 预览只读：内部状态不被改动。
    assert!(state.collections.folder(&written.id).is_ok());

    stable::refresh_impl(crate::features::local_analysis::LocalClient::Stable, &state)
        .await
        .unwrap();
    {
        let file = state.collections.value.lock().unwrap();
        let by_name = |name: &str| {
            file.folders
                .iter()
                .find(|folder| folder.name == name)
                .unwrap_or_else(|| panic!("missing folder {name}"))
        };
        let from_game = by_name("FromGame");
        assert_eq!(from_game.source, CollectionSource::Stable);
        assert_eq!(from_game.entries.len(), 1);
        assert!(!from_game.pending_write);
        let shared = by_name("Shared");
        // 游戏侧两个校验和 + 保留的在线条目，仍处于待写回状态。
        assert_eq!(shared.entries.len(), 3);
        assert!(
            shared
                .entries
                .iter()
                .any(|entry| entry.checksum.as_deref() == Some("bbbb2222bbbb2222bbbb2222bbbb2222"))
        );
        assert!(
            shared
                .entries
                .iter()
                .any(|entry| entry.beatmap_id == Some(99) && entry.checksum.is_none())
        );
        assert!(shared.pending_write);
        assert!(
            file.folders
                .iter()
                .all(|folder| folder.name != "WrittenBefore"),
            "已写回过的收藏夹应随游戏侧删除"
        );
        assert!(by_name("NeverWritten").pending_write);
        assert!(file.stable_fingerprint.is_some());
    }

    // 应用后再次预览：除“保留”项外无差异，不视为游戏侧变化。
    let preview =
        stable::preview_stable_refresh(&source.path().join("collection.db"), &collections).unwrap();
    assert!(!preview.has_changes);
    assert_eq!(
        preview
            .preserved
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["NeverWritten"]
    );
}

/// 构造含给定收藏夹的 collection.db 并写入 stable 来源目录。
fn write_stable_db_file(source: &std::path::Path, folders: Vec<StableCollection>) {
    fs::write(
        source.join("collection.db"),
        encode_stable_db(&StableDb {
            version: 20200101,
            folders,
        })
        .unwrap(),
    )
    .unwrap();
}

/// 读取 stable 来源目录中 collection.db 的收藏夹名称（按出现顺序）。
fn stable_db_names(source: &std::path::Path) -> Vec<String> {
    parse_stable_db(&fs::read(source.join("collection.db")).unwrap())
        .unwrap()
        .folders
        .into_iter()
        .map(|folder| folder.name)
        .collect()
}

/// 准备好 stable 来源（含 Songs）并完成一次读取导入的应用状态。
async fn stable_state_with_db(
    directory: &std::path::Path,
    source: &std::path::Path,
    folders: Vec<StableCollection>,
) -> crate::state::AppState {
    fs::create_dir(source.join("Songs")).unwrap();
    let state = crate::state::AppState::new(directory).unwrap();
    state
        .local_analysis
        .set_source(crate::features::local_analysis::LocalClient::Stable, source)
        .unwrap();
    write_stable_db_file(source, folders);
    stable::refresh_impl(crate::features::local_analysis::LocalClient::Stable, &state)
        .await
        .unwrap();
    state
}

/// 游戏未运行时，删除参与同步的收藏夹立即重写 collection.db：
/// OPP 与游戏侧同步移除，待落库名单清空。
#[tokio::test]
async fn delete_collection_propagates_to_stable_db_when_game_closed() {
    let directory = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let state = stable_state_with_db(
        directory.path(),
        source.path(),
        vec![
            StableCollection {
                name: "Keep".into(),
                checksums: vec!["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()],
            },
            StableCollection {
                name: "Doomed".into(),
                checksums: vec!["bbbb2222bbbb2222bbbb2222bbbb2222".into()],
            },
        ],
    )
    .await;
    let doomed = state
        .collections
        .value
        .lock()
        .unwrap()
        .folders
        .iter()
        .find(|folder| folder.name == "Doomed")
        .map(|folder| folder.id.clone())
        .unwrap();

    let result = stable::delete_collection_impl(&doomed, &state).unwrap();
    assert_eq!(result.name, "Doomed");
    assert!(result.stable_removed);
    assert!(!result.deferred);
    assert_eq!(result.written_folders, 1);
    assert_eq!(stable_db_names(source.path()), ["Keep"]);
    {
        let file = state.collections.value.lock().unwrap();
        assert!(file.pending_stable_deletions.is_empty());
        assert!(file.folders.iter().all(|folder| folder.name != "Doomed"));
    }
}

/// 指纹冲突（osu! 退出时回写了文件）时删除先合并游戏侧再重试：
/// 游戏侧新增照常导入，已删名字不复活。
#[tokio::test]
async fn delete_collection_merges_game_side_on_conflict_without_resurrecting() {
    let directory = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let state = stable_state_with_db(
        directory.path(),
        source.path(),
        vec![
            StableCollection {
                name: "Keep".into(),
                checksums: vec!["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()],
            },
            StableCollection {
                name: "Doomed".into(),
                checksums: vec!["bbbb2222bbbb2222bbbb2222bbbb2222".into()],
            },
        ],
    )
    .await;
    let doomed = state
        .collections
        .value
        .lock()
        .unwrap()
        .folders
        .iter()
        .find(|folder| folder.name == "Doomed")
        .map(|folder| folder.id.clone())
        .unwrap();
    // 模拟游戏退出时回写：文件在 OPP 外被修改（多出 External），指纹过期。
    write_stable_db_file(
        source.path(),
        vec![
            StableCollection {
                name: "Keep".into(),
                checksums: vec!["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()],
            },
            StableCollection {
                name: "Doomed".into(),
                checksums: vec!["bbbb2222bbbb2222bbbb2222bbbb2222".into()],
            },
            StableCollection {
                name: "External".into(),
                checksums: vec!["cccc3333cccc3333cccc3333cccc3333".into()],
            },
        ],
    );

    let result = stable::delete_collection_impl(&doomed, &state).unwrap();
    assert!(result.stable_removed);
    // 游戏侧新增被合并进来，已删名字没有复活。
    assert_eq!(stable_db_names(source.path()), ["Keep", "External"]);
    let file = state.collections.value.lock().unwrap();
    assert!(file.pending_stable_deletions.is_empty());
    assert!(file.folders.iter().any(|folder| folder.name == "External"));
    assert!(file.folders.iter().all(|folder| folder.name != "Doomed"));
}

/// 待落库名单未清空前，游戏侧读取不得复活已删收藏；写回后名单清空。
#[tokio::test]
async fn pending_deletions_block_refresh_resurrection_until_written() {
    let directory = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let state = stable_state_with_db(
        directory.path(),
        source.path(),
        vec![StableCollection {
            name: "Doomed".into(),
            checksums: vec!["bbbb2222bbbb2222bbbb2222bbbb2222".into()],
        }],
    )
    .await;
    let doomed = state
        .collections
        .value
        .lock()
        .unwrap()
        .folders
        .iter()
        .find(|folder| folder.name == "Doomed")
        .map(|folder| folder.id.clone())
        .unwrap();
    // 模拟 osu! 运行中的删除：只本地记录，尚未落库。
    state.collections.delete(&doomed).unwrap();
    assert_eq!(
        state
            .collections
            .value
            .lock()
            .unwrap()
            .pending_stable_deletions,
        ["Doomed"]
    );

    // 游戏侧仍有该收藏，读取时必须跳过（不作为新增导入）。
    stable::refresh_impl(crate::features::local_analysis::LocalClient::Stable, &state)
        .await
        .unwrap();
    assert!(
        state
            .collections
            .value
            .lock()
            .unwrap()
            .folders
            .iter()
            .all(|folder| folder.name != "Doomed")
    );
    // 预览同样不把它算作游戏侧新增。
    let collections = std::sync::Arc::clone(&state.collections);
    let preview =
        stable::preview_stable_refresh(&source.path().join("collection.db"), &collections).unwrap();
    assert!(!preview.has_changes);

    stable::write_stable_db(&state).unwrap();
    assert!(stable_db_names(source.path()).is_empty());
    assert!(
        state
            .collections
            .value
            .lock()
            .unwrap()
            .pending_stable_deletions
            .is_empty()
    );
}

/// 不参与 Stable 同步的收藏夹（图池等）删除时只动本地，不记待落库名单。
#[test]
fn deleting_non_synced_pool_records_no_pending_stable_deletion() {
    let directory = tempfile::tempdir().unwrap();
    let state = crate::state::AppState::new(directory.path()).unwrap();
    let pool = state
        .collections
        .replace_tournament_pool(
            "tournament:opp:https://example.com/pool",
            "Pool",
            vec![CollectionCandidate {
                beatmap_id: Some(10),
                beatmapset_id: Some(20),
                checksum: Some("abc".into()),
                ruleset: Some("osu".into()),
                difficulty_name: "Hard".into(),
                title: "Song".into(),
                artist: "Artist".into(),
                creator: "Mapper".into(),
                local_client: None,
                local_resource_id: None,
            }],
            None,
        )
        .unwrap();
    state.collections.delete(&pool.id).unwrap();
    assert!(
        state
            .collections
            .value
            .lock()
            .unwrap()
            .pending_stable_deletions
            .is_empty()
    );
}

/// 导出给 lazer：目录里必须同时有可解析的 collection.db 与空的 osu!.import.cfg，
/// 后者是 lazer setup wizard 的检查凭证（缺失或非文件都会被拒）。
#[test]
fn lazer_export_writes_importable_directory() {
    let directory = tempfile::tempdir().unwrap();
    let service = CollectionService::new(directory.path()).unwrap();
    let folder = service.create("Lazer 导出", "user").unwrap();
    service.enable_stable_sync(&folder.id).unwrap();
    let target = directory.path().join("lazer-import");
    fs::create_dir_all(&target).unwrap();

    let db = stable::stable_db_for_write(&service.value.lock().unwrap()).0;
    assert_eq!(db.folders.len(), 1);
    stable::write_lazer_import_files(&db, &target).unwrap();

    // 两个 cfg 名字都被社区实现用过，缺任一都可能过不了 lazer 的目录检查。
    for name in ["osu!.import.cfg", "osu!.user.cfg"] {
        let marker = target.join(name);
        assert!(marker.is_file(), "缺少 {name} 时 lazer 不会接受该目录");
        assert_eq!(
            fs::metadata(&marker).unwrap().len(),
            0,
            "{name} 必须是空文件"
        );
    }

    let parsed = parse_stable_db(&fs::read(target.join("collection.db")).unwrap()).unwrap();
    assert_eq!(parsed.folders.len(), 1);
    assert_eq!(parsed.folders[0].name, folder.name);
}

/// 命令层的空目录前置校验：空白参数必须报 `INVALID_DIRECTORY`，有效路径去掉首尾空格。
#[test]
fn lazer_export_rejects_blank_directory() {
    let error = stable::resolve_lazer_export_dir("   ").unwrap_err();
    assert_eq!(error.code, "INVALID_DIRECTORY");
    assert_eq!(
        stable::resolve_lazer_export_dir(" D:\\osu\\export ").unwrap(),
        std::path::PathBuf::from("D:\\osu\\export")
    );
}

/// 导出 lazer 时只写入所选收藏夹：未选中的不出现，校验和也只来自选中项。
#[test]
fn lazer_export_keeps_only_selected_folders() {
    let directory = tempfile::tempdir().unwrap();
    let service = CollectionService::new(directory.path()).unwrap();
    let kept = service.create("保留", "user").unwrap();
    let dropped = service.create("丢弃", "user").unwrap();
    service.enable_stable_sync(&kept.id).unwrap();
    service.enable_stable_sync(&dropped.id).unwrap();

    let (db, skipped_entries, checksums) = stable::selected_stable_db(
        &service.value.lock().unwrap(),
        std::slice::from_ref(&kept.id),
    );
    assert_eq!(db.folders.len(), 1);
    assert_eq!(db.folders[0].name, "保留");
    assert_eq!(skipped_entries, 0);
    assert!(checksums.is_empty());
}

/// 导出目录的 Songs 复制要保留相对结构：.osu 与音频必须同目录，lazer 才能直接游玩。
#[test]
fn copy_directory_preserves_nested_files() {
    let source = tempfile::tempdir().unwrap();
    fs::create_dir_all(source.path().join("sub")).unwrap();
    fs::write(source.path().join("chart.osu"), b"osu file format v14\n").unwrap();
    fs::write(source.path().join("sub/audio.mp3"), b"id3").unwrap();

    let target_root = tempfile::tempdir().unwrap();
    let target = target_root.path().join("Songs/123 Artist - Title");
    stable::copy_directory(source.path(), &target).unwrap();

    assert_eq!(
        fs::read(target.join("chart.osu")).unwrap(),
        b"osu file format v14\n"
    );
    assert_eq!(fs::read(target.join("sub/audio.mp3")).unwrap(), b"id3");
}

/// 压缩比防炸弹校验只拦展开后 ≥ 4 MB 的异常大文件：20 KB 文本 .osu 压成 90 字节
/// 不应被误杀，而 10 MB 压成 10 KB 的真炸弹必须被拦截。
#[test]
fn compression_ratio_check_allows_small_text_files_and_blocks_bombs() {
    let guard = crate::tools::archive_guard::is_suspicious_compression_ratio;
    assert!(!guard(0, 0));
    assert!(guard(1024, 0));
    assert!(!guard(20 * 1024, 90));
    assert!(guard(10 * 1024 * 1024, 10 * 1024));
}

/// 补齐模式筛选：缺省或全选 4 模式不过滤；未知模式的老条目保留；指定子集仅放行命中模式。
#[test]
fn collection_download_ruleset_filter_preserves_unknown_entries() {
    use crate::domain::Ruleset;
    assert!(downloads::entry_matches_rulesets(Some("osu"), None));
    assert!(downloads::entry_matches_rulesets(
        None,
        Some(&[Ruleset::Mania])
    ));
    assert!(downloads::entry_matches_rulesets(
        Some("mania"),
        Some(&[Ruleset::Mania])
    ));
    assert!(downloads::entry_matches_rulesets(
        Some("catch"),
        Some(&[Ruleset::Fruits])
    ));
    assert!(!downloads::entry_matches_rulesets(
        Some("osu"),
        Some(&[Ruleset::Mania])
    ));
}

/// 导出目录指向真实 osu!stable 或 osu!lazer 安装目录时必须拒绝，避免覆盖原库。
#[test]
fn lazer_export_rejects_game_installation_directory() {
    let stable_dir = tempfile::tempdir().unwrap();
    fs::write(stable_dir.path().join("osu!.exe"), b"stub").unwrap();
    let error =
        stable::resolve_lazer_export_dir(&stable_dir.path().display().to_string()).unwrap_err();
    assert_eq!(error.code, "INVALID_DIRECTORY");

    let lazer_dir = tempfile::tempdir().unwrap();
    fs::write(lazer_dir.path().join("client.realm"), b"stub").unwrap();
    let error =
        stable::resolve_lazer_export_dir(&lazer_dir.path().display().to_string()).unwrap_err();
    assert_eq!(error.code, "INVALID_DIRECTORY");
}

/// lazer 导出带入刚下载的 `.osz`：解压进导出目录 `Songs/`、回填收藏夹条目的精确 MD5
/// 供 `collection.db` 写入，且不把 Stable 本地 `resolved` 误标为已安装。
#[test]
fn lazer_export_extracts_archives_and_backfills_checksums_without_marking_stable_resolved() {
    let workspace = tempfile::tempdir().unwrap();
    let service = CollectionService::new(workspace.path()).unwrap();
    let folder = service.create("网易云歌单", "user").unwrap();
    service.enable_stable_sync(&folder.id).unwrap();
    service
        .add_entries(
            &folder.id,
            vec![CollectionCandidate {
                beatmap_id: Some(501),
                beatmapset_id: Some(500),
                checksum: None,
                ruleset: Some("osu".into()),
                difficulty_name: "Insane".into(),
                title: "Song Title".into(),
                artist: "Artist".into(),
                creator: "Mapper".into(),
                local_client: None,
                local_resource_id: None,
            }],
        )
        .unwrap();

    // 构造真实 .osz 压缩包（含 .osu 与音频）
    let osz_path = workspace.path().join("500 Artist - Song Title.osz");
    let osu_bytes = b"osu file format v14\n[General]\nMode:0\n[Metadata]\nTitle:Song Title\nArtist:Artist\nCreator:Mapper\nVersion:Insane\nBeatmapID:501\nBeatmapSetID:500\n";
    {
        let file = fs::File::create(&osz_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("chart.osu", options).unwrap();
        std::io::Write::write_all(&mut zip, osu_bytes).unwrap();
        zip.start_file("audio.mp3", options).unwrap();
        std::io::Write::write_all(&mut zip, b"fake-mp3").unwrap();
        zip.finish().unwrap();
    }

    let export_dir = workspace.path().join("lazer-bundle");
    let songs_root = export_dir.join("Songs");
    let previous_set = songs_root.join("500 Artist - Song Title");
    fs::create_dir_all(&previous_set).unwrap();
    fs::write(previous_set.join("old.osu"), b"previous version").unwrap();
    let invalid = workspace.path().join("invalid.osz");
    fs::write(&invalid, b"invalid archive").unwrap();

    let extracted = downloads::extract_archives_for_bundle(
        &songs_root,
        &[
            invalid.display().to_string(),
            osz_path.display().to_string(),
        ],
    )
    .unwrap();
    assert_eq!(extracted.extracted_sets, 1);
    assert_eq!(extracted.failures.len(), 1);
    assert!(osz_path.exists(), "supplied archives are user-owned");
    assert_eq!(
        fs::read(previous_set.join("old.osu")).unwrap(),
        b"previous version"
    );
    let extracted_set = fs::read_dir(&songs_root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.join("chart.osu").is_file())
        .unwrap();
    assert_eq!(
        fs::read(extracted_set.join("chart.osu")).unwrap(),
        osu_bytes
    );
    assert!(extracted_set.join("audio.mp3").is_file());

    let selected = std::collections::HashSet::from([folder.id.clone()]);
    service
        .update(|file| {
            let (resolved, unresolved) = downloads::apply_downloaded_maps(
                file,
                &selected,
                &extracted.downloaded,
                &extracted.legacy_maps,
                false,
            );
            assert_eq!(resolved, 1);
            assert_eq!(unresolved, 0);
            Ok(())
        })
        .unwrap();

    let file = service.value.lock().unwrap();
    let entry = &file.folders[0].entries[0];
    assert!(
        !entry.resolved,
        "仅解压进 lazer 导出包时不应误标 Stable 已安装"
    );
    let expected_md5 = entry.checksum.clone().expect("应已回填精确 MD5");

    let (db, skipped, checksums) =
        stable::selected_stable_db(&file, std::slice::from_ref(&folder.id));
    assert_eq!(skipped, 0);
    assert!(checksums.contains(&expected_md5));
    stable::write_lazer_import_files(&db, &export_dir).unwrap();
    let parsed = parse_stable_db(&fs::read(export_dir.join("collection.db")).unwrap()).unwrap();
    assert_eq!(parsed.folders[0].checksums, vec![expected_md5]);
}

#[test]
fn cleanup_extracted_archive_preserves_archives_outside_the_managed_cache() {
    let workspace = tempfile::tempdir().unwrap();
    let cache_dir = workspace.path().join(".opp-stable-cache");
    fs::create_dir(&cache_dir).unwrap();
    let temp_osz = cache_dir.join("123 Artist - Song.osz");
    fs::write(&temp_osz, b"zip").unwrap();
    assert!(downloads::cleanup_extracted_archive(&temp_osz, &cache_dir));
    assert!(!temp_osz.exists());
    assert!(
        cache_dir.is_dir(),
        "subsequent download batches use the cache"
    );

    let other_dir = workspace.path().join("Desktop").join(".opp-stable-cache");
    fs::create_dir_all(&other_dir).unwrap();
    let other_osz = other_dir.join("456 Artist - Track.osz");
    let note = cache_dir.join("notes.txt");
    fs::write(&note, b"keep").unwrap();
    fs::write(&other_osz, b"zip").unwrap();
    assert!(!downloads::cleanup_extracted_archive(&note, &cache_dir));
    assert!(!downloads::cleanup_extracted_archive(
        &other_osz, &cache_dir
    ));
    assert!(note.is_file());
    assert!(other_osz.is_file());
}

#[test]
fn lazer_export_creates_a_unique_directory_without_overwriting_parent_files() {
    let parent = tempfile::tempdir().unwrap();
    let original = parent.path().join("collection.db");
    fs::write(&original, b"original collection database").unwrap();
    let first = lazer_export::create_export_directory(parent.path()).unwrap();
    let second = lazer_export::create_export_directory(parent.path()).unwrap();
    assert_ne!(first.path(), second.path());
    let db = StableDb {
        version: 20200101,
        folders: vec![],
    };
    stable::write_lazer_import_files(&db, first.path()).unwrap();
    assert!(stable::write_lazer_import_files(&db, first.path()).is_err());
    assert_eq!(
        fs::read(&original).unwrap(),
        b"original collection database"
    );
}

#[tokio::test]
async fn stable_rebuild_survives_restart_and_runs_on_deferred_write() {
    let data = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let state = stable_state_with_db(data.path(), source.path(), vec![]).await;
    let path = source.path().join("321 Track.osz");
    let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    archive
        .start_file("test.osu", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(
        &mut archive,
        b"osu file format v14\n[Metadata]\nTitle:Track\nBeatmapID:123\nBeatmapSetID:321\n",
    )
    .unwrap();
    archive.finish().unwrap();
    let stable_db = source.path().join("osu!.db");
    fs::write(&stable_db, b"previous beatmap index").unwrap();
    let installed = downloads::install_downloads(
        vec![],
        vec![path.to_string_lossy().into_owned()],
        true,
        true,
        &state,
        &std::sync::atomic::AtomicBool::new(false),
        &|_, _, _, _| {},
    )
    .unwrap();
    assert_eq!(installed.extracted_sets, 1);
    assert!(path.is_file());
    assert!(stable_db.is_file());
    drop(state);

    let restored = crate::state::AppState::new(data.path()).unwrap();
    stable::write_stable_for_download(&restored, false, false).unwrap();
    assert!(!stable_db.exists());
    assert_eq!(
        fs::read(source.path().join("osu!.db.opp-bak")).unwrap(),
        b"previous beatmap index"
    );
    assert!(
        restored
            .collections
            .value
            .lock()
            .unwrap()
            .pending_stable_rebuilds
            .is_empty()
    );
}

/// 触发 osu!stable 重建索引前把原 `osu!.db` 安全改名为 `osu!.db.opp-bak`。
#[test]
fn stage_osu_db_for_rebuild_moves_db_to_backup() {
    let stable_root = tempfile::tempdir().unwrap();
    assert!(!stable::stage_osu_db_for_rebuild(stable_root.path()).unwrap());

    let db = stable_root.path().join("osu!.db");
    let bak = stable_root.path().join("osu!.db.opp-bak");
    fs::write(&db, b"v1-db-bytes").unwrap();
    assert!(stable::stage_osu_db_for_rebuild(stable_root.path()).unwrap());
    assert!(!db.exists());
    assert_eq!(fs::read(&bak).unwrap(), b"v1-db-bytes");

    // 第二次触发时应平滑替换旧备份而不报错。
    fs::write(&db, b"v2-db-bytes").unwrap();
    assert!(stable::stage_osu_db_for_rebuild(stable_root.path()).unwrap());
    assert_eq!(fs::read(&bak).unwrap(), b"v2-db-bytes");
}

/// 导出给 lazer 是独立离线导入包：用户显式勾选的赛事图池（`stable_sync = false`）
/// 与 `source = Lazer` 收藏夹必须正常写入 `collection.db`，不能被静默丢弃；
/// 而写回真实 Stable 的 `stable_db_for_write` 仍必须严格排除这两类收藏夹。
#[test]
fn lazer_export_includes_non_synced_pools_and_lazer_folders_when_selected() {
    let directory = tempfile::tempdir().unwrap();
    let service = CollectionService::new(directory.path()).unwrap();
    let pool = service
        .replace_tournament_pool(
            "tournament:opp:https://example.com/lazer-export-pool",
            "赛事图池",
            vec![CollectionCandidate {
                beatmap_id: Some(10),
                beatmapset_id: Some(20),
                checksum: Some("11111111111111111111111111111111".into()),
                ruleset: Some("osu".into()),
                difficulty_name: "Hard".into(),
                title: "Pool Song".into(),
                artist: "Artist".into(),
                creator: "Mapper".into(),
                local_client: None,
                local_resource_id: None,
            }],
            None,
        )
        .unwrap();
    let lazer_mirror = service.create("lazer 跨机迁移", "user").unwrap();
    service
        .add_entries(
            &lazer_mirror.id,
            vec![CollectionCandidate {
                beatmap_id: Some(11),
                beatmapset_id: Some(21),
                checksum: Some("22222222222222222222222222222222".into()),
                ruleset: Some("mania".into()),
                difficulty_name: "4K".into(),
                title: "Lazer Song".into(),
                artist: "Artist".into(),
                creator: "Mapper".into(),
                local_client: None,
                local_resource_id: None,
            }],
        )
        .unwrap();
    service
        .update(|file| {
            let folder = file
                .folders
                .iter_mut()
                .find(|folder| folder.id == lazer_mirror.id)
                .unwrap();
            folder.source = CollectionSource::Lazer;
            folder.read_only = true;
            folder.stable_sync = false;
            Ok(())
        })
        .unwrap();

    let file = service.value.lock().unwrap();
    // 写回真实 Stable 时两者都不应进入 collection.db。
    let (write_db, _) = stable::stable_db_for_write(&file);
    assert!(write_db.folders.is_empty());

    // 导出给 lazer 时按显式勾选原样写入，不静默丢夹。
    let (export_db, skipped, checksums) =
        stable::selected_stable_db(&file, &[pool.id.clone(), lazer_mirror.id.clone()]);
    assert_eq!(skipped, 0);
    assert_eq!(export_db.folders.len(), 2);
    assert_eq!(export_db.folders[0].name, "赛事图池");
    assert_eq!(export_db.folders[1].name, "lazer 跨机迁移");
    assert!(checksums.contains("11111111111111111111111111111111"));
    assert!(checksums.contains("22222222222222222222222222222222"));
}

/// 批量导入按实际解压字节的累计预算干净停止：预算耗尽后剩余曲包不处理、
/// 不留半成品目录；正常预算下全部导入；已解压谱面集在续传时被跳过。
#[tokio::test]
async fn import_batch_stops_cleanly_at_cumulative_budget() {
    let data = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let state = stable_state_with_db(data.path(), source.path(), vec![]).await;
    let make_osz = |set_id: i32| {
        let path = data.path().join(format!("{set_id} Set.osz"));
        let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        archive
            .start_file("chart.osu", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(
            &mut archive,
            format!("osu file format v14\n[Metadata]\nTitle:Set\nBeatmapID:{set_id}01\nBeatmapSetID:{set_id}\n").as_bytes(),
        )
        .unwrap();
        archive
            .start_file("audio.mp3", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut archive, b"fake-mp3-bytes").unwrap();
        archive.finish().unwrap();
        path.to_string_lossy().into_owned()
    };
    let paths = vec![make_osz(700001), make_osz(700002)];
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let songs = source.path().join("Songs");
    let song_names = || -> Vec<String> {
        fs::read_dir(&songs)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    };

    // 预算为 1 字节：任何包都放不下第一个文件，全部按单个失败记录，
    // 且不留下 .opp- 半成品目录。
    let (handled, failures) =
        downloads::import_archives_with_budget(&state, &paths, &cancel, 1).unwrap();
    assert_eq!(handled, 0);
    assert_eq!(failures.len(), 2);
    assert!(song_names().iter().all(|name| !name.starts_with(".opp-")));
    assert!(song_names().iter().all(|name| !name.starts_with("7000")));

    // 恰好差一个字节才够两包（每张 .osu 预读和解压各一次）。
    let chart_bytes =
        b"osu file format v14\n[Metadata]\nTitle:Set\nBeatmapID:70000101\nBeatmapSetID:700001\n"
            .len() as u64;
    let per_set = chart_bytes * 2 + b"fake-mp3-bytes".len() as u64;
    let (handled, failures) =
        downloads::import_archives_with_budget(&state, &paths, &cancel, per_set * 2 - 1).unwrap();
    assert_eq!(handled, 1);
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("700002"));
    let names = song_names();
    assert_eq!(names.len(), 1);
    assert!(names[0].starts_with("700001"));

    // 正常预算：两个曲包都导入成功。
    let (handled, failures) =
        downloads::import_archives_with_budget(&state, &paths, &cancel, 1024 * 1024).unwrap();
    assert_eq!(handled, 2);
    assert!(failures.is_empty());
    let names = song_names();
    assert!(names.iter().any(|name| name.starts_with("700001")));
    assert!(names.iter().any(|name| name.starts_with("700002")));

    // 预算为 0：未处理任何包即干净停止，且已导入内容不受影响。
    let (handled, failures) =
        downloads::import_archives_with_budget(&state, &paths, &cancel, 0).unwrap();
    assert_eq!(handled, 0);
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("累计展开体积上限"));
    let names_after = song_names();
    assert_eq!(names_after.len(), names.len());
}

#[tokio::test]
async fn import_batch_charges_failed_extraction_and_previews() {
    let data = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let state = stable_state_with_db(data.path(), source.path(), vec![]).await;
    let make_osz = |id: u32, entries: &[(&str, usize)]| {
        let path = data.path().join(format!("{id}.osz"));
        let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for &(name, size) in entries {
            archive
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut archive, &vec![b'a'; size]).unwrap();
        }
        archive.finish().unwrap();
        path.to_string_lossy().into_owned()
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let songs = source.path().join("Songs");
    // 首包在预读或解压中途失败，已读的 6 字节不能退还给需要 5 字节的次包。
    for entries in [[("a.osu", 6), ("b.osu", 5)], [("a.mp3", 6), ("b.mp3", 5)]] {
        let paths = [make_osz(701, &entries), make_osz(702, &[("c.mp3", 5)])];
        let (handled, failures) =
            downloads::import_archives_with_budget(&state, &paths, &cancel, 10).unwrap();
        assert_eq!(handled, 0);
        assert_eq!(failures.len(), 2);
        assert!(failures.iter().all(|error| error.contains("累计展开体积")));
        assert_eq!(fs::read_dir(&songs).unwrap().count(), 0);
    }
}

/// 篡改中央目录，分别验证少报大小和读完才发现的 CRC 错误都会扣除已读字节。
#[tokio::test]
async fn import_batch_charges_corrupt_entry_streams() {
    let data = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let state = stable_state_with_db(data.path(), source.path(), vec![]).await;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer
        .start_file("audio.mp3", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut writer, b"123456").unwrap();
    let valid = writer.finish().unwrap().into_inner();
    let header = valid
        .windows(4)
        .position(|window| window == b"PK\x01\x02")
        .unwrap();
    let bad = data.path().join("703.osz");
    let good = data.path().join("704.osz");
    fs::write(&good, &valid).unwrap();
    let paths = [
        bad.to_string_lossy().into_owned(),
        good.to_string_lossy().into_owned(),
    ];
    for offset in [24, 16] {
        let mut corrupt = valid.clone();
        if offset == 24 {
            // 声明为 5，实际读到第 6 字节时失败。
            corrupt[header + offset] = 5;
        } else {
            corrupt[header + offset] ^= 1;
        }
        fs::write(&bad, corrupt).unwrap();
        let (handled, failures) =
            downloads::import_archives_with_budget(&state, &paths, &cancel, 11).unwrap();
        assert_eq!(handled, 0);
        assert_eq!(failures.len(), 2);
        assert!(failures[1].contains("累计展开体积"));
        assert_eq!(
            fs::read_dir(source.path().join("Songs")).unwrap().count(),
            0
        );
    }
}
