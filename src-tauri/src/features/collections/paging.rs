//! 收藏夹的轻量分页查询：摘要列表 + 按修订号做乐观校验的条目分页，
//! 让前端无需序列化整份收藏夹快照即可浏览大收藏夹。
use super::{
    CollectionEntry, CollectionFolder, CollectionService, CollectionSource, CollectionSourceStatus,
};
use crate::{
    error::{CommandError, CommandResult},
    features::local_analysis::LocalClient,
    infrastructure::logging::{finish_span, global},
    state::AppState,
};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Manager};

/// 收藏夹摘要：不含条目列表，只带统计与一致性所需的 `revision`。
#[derive(Debug, Serialize)]
pub struct CollectionFolderSummary {
    pub id: String,
    pub name: String,
    pub creator: String,
    pub source: CollectionSource,
    pub read_only: bool,
    pub pending_write: bool,
    pub stable_sync: bool,
    pub client_presence: CollectionClientPresence,
    pub entry_count: usize,
    /// 缺失条目对应的谱面集（或 checksum）去重后的数量。
    pub missing_count: usize,
    /// 去重后的谱面集数量（忽略无效值 0）。
    pub beatmapset_count: usize,
    /// 收藏夹当前修订号，供后续分页读取时校验数据是否已变化。
    pub revision: u64,
}
/// 是否在客户端中发现同一收藏夹；只比较名称与难度 MD5 集合，忽略排序与 OPP 元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionPresence {
    Present,
    Different,
    Missing,
    Pending,
    Unchecked,
    Unavailable,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CollectionClientPresence {
    pub stable: CollectionPresence,
    pub lazer: CollectionPresence,
}

/// 摘要响应：全部收藏夹摘要 + 各来源状态。
#[derive(Debug, Serialize)]
pub struct CollectionSummaries {
    pub folders: Vec<CollectionFolderSummary>,
    pub sources: Vec<CollectionSourceStatus>,
}
/// 条目分页响应；`revision` 与请求时的值一致，前端可继续翻页。
#[derive(Debug, Serialize)]
pub struct CollectionEntryPage {
    pub items: Vec<CollectionEntry>,
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
    pub revision: u64,
}
/// 由收藏夹生成摘要：缺失数按谱面集/checksum 去重；
/// `pending_write` 仅对参与 Stable 同步的收藏夹展示。
fn summary(
    folder: &CollectionFolder,
    revision: u64,
    client_presence: CollectionClientPresence,
) -> CollectionFolderSummary {
    let missing_count = folder
        .entries
        .iter()
        .filter(|entry| !entry.resolved)
        .filter_map(|entry| {
            entry
                .beatmapset_id
                .map(|id| format!("id:{id}"))
                .or_else(|| entry.checksum.as_ref().map(|hash| format!("hash:{hash}")))
        })
        .collect::<HashSet<_>>()
        .len();
    CollectionFolderSummary {
        id: folder.id.clone(),
        name: folder.name.clone(),
        creator: folder.creator.clone(),
        source: folder.source.clone(),
        read_only: folder.read_only,
        pending_write: folder.pending_write && folder.participates_in_stable(),
        stable_sync: folder.stable_sync,
        client_presence,
        entry_count: folder.entries.len(),
        missing_count,
        beatmapset_count: folder
            .entries
            .iter()
            .filter_map(|entry| entry.beatmapset_id)
            .filter(|id| *id != 0)
            .collect::<HashSet<_>>()
            .len(),
        revision,
    }
}
type PresenceIndex = HashMap<String, Vec<Option<HashSet<String>>>>;

enum ClientSnapshot {
    Observed(PresenceIndex),
    Unchecked,
    Unavailable,
}

fn index_presence<'a>(
    folders: impl Iterator<Item = (&'a str, Option<HashSet<String>>)>,
) -> PresenceIndex {
    let mut index: PresenceIndex = HashMap::new();
    for (name, hashes) in folders {
        index.entry(name.to_owned()).or_default().push(hashes);
    }
    index
}

fn entry_hashes(folder: &CollectionFolder) -> Option<HashSet<String>> {
    folder
        .entries
        .iter()
        .map(|entry| {
            entry
                .checksum
                .as_deref()
                .filter(|hash| !hash.is_empty())
                .map(str::to_ascii_lowercase)
        })
        .collect()
}

fn presence(
    snapshot: &ClientSnapshot,
    name: &str,
    hashes: Option<&HashSet<String>>,
    pending: bool,
) -> CollectionPresence {
    match snapshot {
        ClientSnapshot::Observed(index) => match index.get(name) {
            Some(candidates)
                if hashes.is_some_and(|hashes| {
                    candidates
                        .iter()
                        .any(|entry| entry.as_ref() == Some(hashes))
                }) =>
            {
                CollectionPresence::Present
            }
            Some(candidates) if hashes.is_none() || candidates.iter().any(Option::is_none) => {
                CollectionPresence::Unchecked
            }
            Some(_) => CollectionPresence::Different,
            None if pending => CollectionPresence::Pending,
            None => CollectionPresence::Missing,
        },
        ClientSnapshot::Unchecked => CollectionPresence::Unchecked,
        ClientSnapshot::Unavailable => CollectionPresence::Unavailable,
    }
}

// Stable's origin tag and synchronization flag are not proof that it currently contains a folder.
// Read just collection.db: no game scan, merge or write is performed for this badge.
fn stable_snapshot(path: Option<&Path>) -> ClientSnapshot {
    let Some(path) = path else {
        return ClientSnapshot::Unavailable;
    };
    let db = match fs::read(path) {
        Ok(bytes) => match super::stable::parse_stable_db(&bytes) {
            Ok(db) => db,
            Err(_) => return ClientSnapshot::Unchecked,
        },
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && path.parent().is_some_and(Path::is_dir) =>
        {
            return ClientSnapshot::Observed(HashMap::new());
        }
        Err(_) => return ClientSnapshot::Unchecked,
    };
    ClientSnapshot::Observed(index_presence(db.folders.iter().map(|folder| {
        let hashes = folder
            .checksums
            .iter()
            .map(|hash| (!hash.is_empty()).then(|| hash.to_ascii_lowercase()))
            .collect();
        (folder.name.as_str(), hashes)
    })))
}

fn lazer_snapshot(
    path: Option<&Path>,
    last_read_path: Option<&Path>,
    folders: &[CollectionFolder],
) -> ClientSnapshot {
    match path {
        None => ClientSnapshot::Unavailable,
        Some(path) if path.metadata().is_ok_and(|metadata| metadata.is_file()) => {
            if Some(path) != last_read_path {
                return ClientSnapshot::Unchecked;
            }
            ClientSnapshot::Observed(index_presence(
                folders
                    .iter()
                    .filter(|folder| folder.source == CollectionSource::Lazer)
                    .map(|folder| (folder.name.as_str(), entry_hashes(folder))),
            ))
        }
        Some(_) => ClientSnapshot::Unchecked,
    }
}

impl CollectionService {
    /// 生成全部收藏夹摘要；修订号取自全局计数器在各自文件夹上的映射值。
    fn summaries(
        &self,
        sources: Vec<CollectionSourceStatus>,
        stable: ClientSnapshot,
        lazer_path: Option<PathBuf>,
    ) -> CommandResult<CollectionSummaries> {
        let file = self.value.lock()?;
        let lazer = lazer_snapshot(
            lazer_path.as_deref(),
            file.lazer_snapshot_path.as_deref(),
            &file.folders,
        );
        Ok(CollectionSummaries {
            folders: file
                .folders
                .iter()
                .map(|folder| {
                    let hashes = entry_hashes(folder);
                    let presence = CollectionClientPresence {
                        stable: presence(
                            &stable,
                            &folder.name,
                            hashes.as_ref(),
                            folder.pending_write && folder.participates_in_stable(),
                        ),
                        lazer: presence(&lazer, &folder.name, hashes.as_ref(), false),
                    };
                    summary(
                        folder,
                        *file.revisions.get(&folder.id).unwrap_or(&0),
                        presence,
                    )
                })
                .collect(),
            sources,
        })
    }
    /// 读取一页条目。请求的 `revision` 与当前值不一致时返回
    /// `COLLECTION_REVISION_CHANGED`，强制前端重新加载摘要。
    /// `limit` 钳制到 [1,100]，越界 `offset` 自然返回空页。
    pub(super) fn entry_page(
        &self,
        folder_id: &str,
        offset: usize,
        limit: usize,
        revision: u64,
        custom_order: bool,
    ) -> CommandResult<CollectionEntryPage> {
        let notebook = custom_order
            .then(|| self.notebooks.get(folder_id))
            .transpose()?;
        let file = self.value.lock()?;
        let folder = file
            .folders
            .iter()
            .find(|folder| folder.id == folder_id)
            .ok_or_else(|| CommandError::new("COLLECTION_NOT_FOUND", "未找到收藏夹"))?;
        let current = *file.revisions.get(folder_id).unwrap_or(&0);
        if current != revision {
            return Err(CommandError::new(
                "COLLECTION_REVISION_CHANGED",
                "收藏夹已更新，请重新加载",
            ));
        }
        let limit = limit.clamp(1, 100);
        let items = match notebook {
            Some(notebook) => notebook
                .ordered_entries(&folder.entries)
                .into_iter()
                .skip(offset)
                .take(limit)
                .cloned()
                .collect(),
            None => folder
                .entries
                .iter()
                .skip(offset)
                .take(limit)
                .cloned()
                .collect(),
        };
        Ok(CollectionEntryPage {
            items,
            total: folder.entries.len(),
            offset,
            limit,
            revision: current,
        })
    }
}

/// 列出全部收藏夹摘要（含各来源状态），在阻塞 IO 线程上执行。
#[tauri::command]
pub async fn list_collection_summaries(app: AppHandle) -> CommandResult<CollectionSummaries> {
    crate::infrastructure::tasks::blocking_io("list_collection_summaries", move || {
        let state = app.state::<AppState>();
        let sources = super::stable::source_statuses(&state);
        let available = |client| {
            sources
                .iter()
                .any(|source| source.client == client && source.available)
        };
        let stable_path = available(LocalClient::Stable)
            .then(|| super::stable::stable_path(&state).ok())
            .flatten();
        let lazer_path = available(LocalClient::Lazer)
            .then(|| super::lazer::lazer_realm_path(&state).ok())
            .flatten();
        let stable = stable_snapshot(stable_path.as_deref());
        state.collections.summaries(sources, stable, lazer_path)
    })
    .await?
}
/// 按 `offset`/`limit` 分页读取指定收藏夹的条目，须携带摘要返回的 `revision`。
#[tauri::command]
pub async fn query_collection_entries(
    app: AppHandle,
    folder_id: String,
    offset: usize,
    limit: usize,
    revision: u64,
    custom_order: Option<bool>,
) -> CommandResult<CollectionEntryPage> {
    crate::infrastructure::tasks::blocking_io("query_collection_entries", move || {
        app.state::<AppState>().collections.entry_page(
            &folder_id,
            offset,
            limit,
            revision,
            custom_order.unwrap_or(false),
        )
    })
    .await?
}

/// 仅调整 OPP 浏览器的排序，游戏收藏与图位保持原样。
#[tauri::command]
pub async fn move_collection_entry(
    app: AppHandle,
    folder_id: String,
    entry_id: String,
    from: usize,
    to: usize,
) -> CommandResult<()> {
    crate::infrastructure::tasks::blocking_io("move_collection_entry", move || {
        let span = global().map(|log| log.operation("collections", "move_collection_entry"));
        let collections = &app.state::<AppState>().collections;
        let result = collections.folder(&folder_id).and_then(|folder| {
            collections
                .notebooks
                .move_entry(&folder_id, &folder.entries, &entry_id, from, to)
        });
        finish_span(span, result)
    })
    .await?
}

// 分页行为的测试：并发编辑持久化、失败编辑不发布、过期修订号被拒绝。
#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::collections::stable::{StableCollection, StableDb, encode_stable_db};

    fn fixture_entry(checksum: Option<&str>) -> CollectionEntry {
        CollectionEntry {
            id: checksum.unwrap_or("online-only").to_owned(),
            checksum: checksum.map(str::to_owned),
            beatmap_id: None,
            beatmapset_id: None,
            ruleset: None,
            difficulty_name: String::new(),
            title: String::new(),
            artist: String::new(),
            creator: String::new(),
            resolved: false,
        }
    }

    #[test]
    fn opp_folder_stays_the_same_card_after_stable_write_back() {
        let root = tempfile::tempdir().unwrap();
        let stable_path = root.path().join("collection.db");
        let service = CollectionService::new(root.path()).unwrap();
        let folder = service.create("Practice", "OPP").unwrap();
        service
            .update(|file| {
                file.folders[0].entries =
                    vec![fixture_entry(Some("00AB")), fixture_entry(Some("00CD"))];
                Ok(())
            })
            .unwrap();
        let summaries = || {
            service
                .summaries(vec![], stable_snapshot(Some(&stable_path)), None)
                .unwrap()
        };
        let before = &summaries().folders[0];
        assert_eq!(before.client_presence.stable, CollectionPresence::Pending);
        assert_eq!(
            before.client_presence.lazer,
            CollectionPresence::Unavailable
        );

        let disk = StableDb {
            version: 20200101,
            folders: vec![StableCollection {
                name: folder.name,
                checksums: vec!["00cd".into(), "00ab".into(), "00cd".into()],
            }],
        };
        fs::write(&stable_path, encode_stable_db(&disk).unwrap()).unwrap();
        let after = summaries();
        assert_eq!(after.folders.len(), 1);
        assert_eq!(after.folders[0].id, folder.id);
        assert_eq!(after.folders[0].source, CollectionSource::Opp);
        assert_eq!(
            after.folders[0].client_presence.stable,
            CollectionPresence::Present
        );

        service
            .update(|file| {
                file.folders[0].entries.push(fixture_entry(None));
                Ok(())
            })
            .unwrap();
        assert_eq!(
            summaries().folders[0].client_presence.stable,
            CollectionPresence::Unchecked
        );
        fs::write(&stable_path, b"invalid").unwrap();
        assert_eq!(
            summaries().folders[0].client_presence.stable,
            CollectionPresence::Unchecked
        );
    }

    #[test]
    fn lazer_presence_is_content_aware_and_only_uses_last_read_path() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("client.realm");
        let other_path = root.path().join("alternate.realm");
        fs::write(&path, []).unwrap();
        fs::write(&other_path, []).unwrap();
        let service = CollectionService::new(root.path()).unwrap();
        service.create("Shared name", "").unwrap();
        service
            .update(|file| {
                file.folders[0].entries = vec![fixture_entry(Some("abc"))];
                let mut lazer = file.folders[0].clone();
                lazer.id = "lazer:1".into();
                lazer.entries = vec![fixture_entry(Some("different"))];
                lazer.source = CollectionSource::Lazer;
                lazer.read_only = true;
                lazer.stable_sync = false;
                file.folders.push(lazer);
                Ok(())
            })
            .unwrap();
        let summaries = |service: &CollectionService, path: &Path| {
            service
                .summaries(vec![], ClientSnapshot::Unavailable, Some(path.to_owned()))
                .unwrap()
        };
        assert_eq!(
            summaries(&service, &path).folders[0].client_presence.lazer,
            CollectionPresence::Unchecked
        );

        service
            .update(|file| {
                file.lazer_snapshot_path = Some(path.clone());
                Ok(())
            })
            .unwrap();
        let reopened = CollectionService::new(root.path()).unwrap();
        let observed = summaries(&reopened, &path);
        assert_eq!(observed.folders.len(), 2);
        assert_eq!(
            observed.folders[0].client_presence.lazer,
            CollectionPresence::Different
        );
        assert_eq!(
            observed.folders[1].client_presence.lazer,
            CollectionPresence::Present
        );
        assert!(observed.folders[1].read_only);
        assert_eq!(
            summaries(&reopened, &other_path).folders[0]
                .client_presence
                .lazer,
            CollectionPresence::Unchecked
        );

        reopened
            .update(|file| {
                file.folders[1].entries = vec![fixture_entry(Some("ABC"))];
                Ok(())
            })
            .unwrap();
        assert_eq!(
            summaries(&reopened, &path).folders[0].client_presence.lazer,
            CollectionPresence::Present
        );
        reopened
            .update(|file| {
                file.folders
                    .retain(|folder| folder.source != CollectionSource::Lazer);
                Ok(())
            })
            .unwrap();
        assert_eq!(
            summaries(&reopened, &path).folders[0].client_presence.lazer,
            CollectionPresence::Missing
        );
    }

    #[test]
    #[ignore = "release performance measurement"]
    fn performance_collection_payloads() {
        for size in [0, 1_000, 10_000] {
            let dir = tempfile::tempdir().unwrap();
            let service = CollectionService::new(dir.path()).unwrap();
            let folder = service.create("Fixture", "benchmark").unwrap();
            service
                .update(|file| {
                    file.folders[0].entries = (0..size)
                        .map(|id| CollectionEntry {
                            id: id.to_string(),
                            beatmap_id: Some(id),
                            beatmapset_id: Some(id / 4),
                            checksum: None,
                            ruleset: Some("osu".into()),
                            difficulty_name: "Hard".into(),
                            title: format!("Song {id}"),
                            artist: "Artist".into(),
                            creator: "Mapper".into(),
                            resolved: true,
                        })
                        .collect();
                    Ok(())
                })
                .unwrap();
            let summaries = service
                .summaries(vec![], ClientSnapshot::Unavailable, None)
                .unwrap();
            let page = service
                .entry_page(&folder.id, 0, 12, summaries.folders[0].revision, false)
                .unwrap();
            let full_bytes = serde_json::to_vec(&service.snapshot(vec![]).unwrap())
                .unwrap()
                .len();
            let paged_bytes = serde_json::to_vec(&summaries).unwrap().len()
                + serde_json::to_vec(&page).unwrap().len();
            let mut before = Vec::new();
            let mut after = Vec::new();
            for iteration in 0..35 {
                for optimized in if iteration % 2 == 0 {
                    [false, true]
                } else {
                    [true, false]
                } {
                    let start = std::time::Instant::now();
                    if optimized {
                        let summaries = service
                            .summaries(vec![], ClientSnapshot::Unavailable, None)
                            .unwrap();
                        let page = service
                            .entry_page(&folder.id, 0, 12, summaries.folders[0].revision, false)
                            .unwrap();
                        std::hint::black_box(serde_json::to_vec(&(summaries, page)).unwrap());
                    } else {
                        std::hint::black_box(
                            serde_json::to_vec(&service.snapshot(vec![]).unwrap()).unwrap(),
                        );
                    }
                    if iteration >= 5 {
                        if optimized {
                            after.push(start.elapsed().as_micros());
                        } else {
                            before.push(start.elapsed().as_micros());
                        }
                    }
                }
            }
            before.sort_unstable();
            after.sort_unstable();
            println!(
                "PERF {}",
                serde_json::json!({"scenario": "collections", "size": size, "samples": 30, "full_bytes": full_bytes, "paged_bytes": paged_bytes,
                "median_us": after[15], "p95_us": after[28], "reference_median_us": before[15], "reference_p95_us": before[28]})
            );
        }
    }

    #[test]
    fn concurrent_folder_edits_survive_reload() {
        let dir = tempfile::tempdir().unwrap();
        let service = CollectionService::new(dir.path()).unwrap();
        let first = service.create("first", "").unwrap();
        let second = service.create("second", "").unwrap();
        std::thread::scope(|scope| {
            for folder in [&first, &second] {
                let service = &service;
                scope.spawn(move || {
                    for version in 0..8 {
                        service
                            .rename(&folder.id, &format!("{}-{version}", folder.id))
                            .unwrap();
                    }
                });
            }
        });
        let restored = CollectionService::new(dir.path()).unwrap();
        for folder in [&first, &second] {
            assert_eq!(
                restored.folder(&folder.id).unwrap().name,
                format!("{}-7", folder.id)
            );
        }
    }

    #[test]
    fn failed_edit_does_not_publish_and_lazy_load_precedes_first_write() {
        let dir = tempfile::tempdir().unwrap();
        let original = CollectionService::new(dir.path()).unwrap();
        let folder = original.create("saved", "").unwrap();
        let service = CollectionService::new(dir.path()).unwrap();
        // First edit loads and migrates before writing, preserving the existing folder.
        service.rename(&folder.id, "loaded").unwrap();
        let shard = std::fs::read_dir(dir.path().join("collections-data"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::create_dir(shard.with_extension("json.tmp")).unwrap();
        assert!(service.rename(&folder.id, "must not publish").is_err());
        assert_eq!(service.folder(&folder.id).unwrap().name, "loaded");
        assert_eq!(
            CollectionService::new(dir.path())
                .unwrap()
                .folder(&folder.id)
                .unwrap()
                .name,
            "loaded"
        );
    }

    #[test]
    fn rejects_stale_pages_without_invalidating_unrelated_folders() {
        let dir = tempfile::tempdir().unwrap();
        let service = CollectionService::new(dir.path()).unwrap();
        let a = service.create("A", "").unwrap();
        let b = service.create("B", "").unwrap();
        let before = service
            .summaries(vec![], ClientSnapshot::Unavailable, None)
            .unwrap();
        let revision_a = before
            .folders
            .iter()
            .find(|folder| folder.id == a.id)
            .unwrap()
            .revision;
        let revision_b = before
            .folders
            .iter()
            .find(|folder| folder.id == b.id)
            .unwrap()
            .revision;
        service.rename(&a.id, "renamed").unwrap();
        assert_eq!(
            service
                .entry_page(&a.id, 0, 12, revision_a, false)
                .unwrap_err()
                .code,
            "COLLECTION_REVISION_CHANGED"
        );
        assert!(
            service
                .entry_page(&b.id, 100, 12, revision_b, false)
                .unwrap()
                .items
                .is_empty()
        );
        let reopened = CollectionService::new(dir.path()).unwrap();
        assert_eq!(reopened.folder(&a.id).unwrap().name, "renamed");
    }
}

/// 先刷新指定客户端来源的收藏数据，再返回最新摘要（一步到位的入口）。
#[tauri::command]
pub async fn refresh_collection_summaries(
    app: AppHandle,
    client: crate::features::local_analysis::LocalClient,
) -> CommandResult<CollectionSummaries> {
    super::stable::refresh_impl(client, &app.state::<AppState>()).await?;
    list_collection_summaries(app).await
}
