//! Compatibility adapter between the analysis index and row-based SQLite storage.
//!
//! 索引持久化适配层：优先把 `LocalIndex` 写入 SQLite（条目以 JSON 加
//! SHA-256 校验落库，谱面额外物化查询列），JSON 缓存仅作兜底；
//! 修订号小文件用于防止重启后旧数据库快照覆盖较新的 JSON 数据。
use super::super::models::{LocalBeatmapPresence, LocalLibraryStorageStatus, LocalPresenceState};
use super::*;
use crate::features::local_database::{DatabaseSession, LocalDatabaseService};
use crate::infrastructure::{local_database::library, logging::finish_span};

#[cfg(test)]
mod database_tests;

/// 内部共享状态（锁中毒等）不可用时统一返回的错误。
pub(super) fn state_error() -> CommandError {
    CommandError::new("LOCAL_INDEX_STATE_ERROR", "本地索引状态已损坏")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ScanEpoch {
    source: u64,
    database: Option<u64>,
}
impl ScanEpoch {
    pub(super) fn new(
        client: LocalClient,
        sources: &BTreeMap<LocalClient, u64>,
        session: Option<&DatabaseSession>,
    ) -> Self {
        Self {
            source: sources.get(&client).copied().unwrap_or_default(),
            database: session.map(|s| s.generation),
        }
    }
}

fn newer_snapshot(stored: Option<&str>, candidate: &str) -> bool {
    let Some(stored) = stored.filter(|s| *s != candidate) else {
        return false;
    };
    match (
        chrono::DateTime::parse_from_rfc3339(stored),
        chrono::DateTime::parse_from_rfc3339(candidate),
    ) {
        (Ok(a), Ok(b)) => a > b,
        _ => true,
    }
}

impl LocalAnalysisService {
    /// 记录存储层错误日志，并把该客户端的存储报告置为"未扫描"。
    pub(super) fn report_storage_error(&self, client: LocalClient, error: CommandError) {
        if error.code == "LOCAL_INDEX_CHANGED"
            && self.current_index(client).ok().flatten().is_some()
        {
            // 已发布的新结果拥有自己的状态，不让过期恢复覆盖它。
            return;
        }
        if let Some(log) = global() {
            let mut span = log.operation("local_analysis.storage", "restore_index");
            span.finish_error(&error);
        }
        self.report(client, None, "unscanned", Some(error.message));
    }
    /// 注入本地 SQLite 数据库服务；未注入时持久化只落在 JSON 兜底缓存。
    pub(crate) fn attach_database(&self, database: Arc<LocalDatabaseService>) -> CommandResult<()> {
        let _guard = self.persistence.lock().map_err(|_| state_error())?;
        let mut target = self.database.write().map_err(|_| state_error())?;
        if target.is_some() {
            return Err(library::changed());
        }
        *target = Some(database);
        Ok(())
    }

    /// 取当前附加的数据库句柄副本；可能为 `None`。
    pub(super) fn database(&self) -> CommandResult<Option<Arc<LocalDatabaseService>>> {
        Ok(self.database.read().map_err(|_| state_error())?.clone())
    }

    /// 读取 `<client>-index-revision.json` 中记录的最新快照修订号；
    /// 主文件缺失（Windows 替换中断）时回退读 `.bak`，两者皆无则为 `None`。
    /// 该修订号用于阻止旧数据库快照在 JSON 兜底之后"复活"。
    fn expected_revision(&self, client: LocalClient) -> CommandResult<Option<String>> {
        let span = global().map(|log| log.operation("local_analysis.storage", "read_revision"));
        let path = self.cache_dir.join(format!("{client}-index-revision.json"));
        let result = match fs::read_to_string(&path) {
            Ok(value) => Ok(Some(serde_json::from_str(&value)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // A interrupted Windows replace may leave only the backup.
                match fs::read_to_string(path.with_extension("json.bak")) {
                    Ok(value) => Ok(Some(serde_json::from_str(&value)?)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(error.into()),
                }
            }
            Err(error) => Err(error.into()),
        };
        finish_span(span, result)
    }

    /// 原子写入修订号：先写临时文件并 `sync_all` 落盘，旧文件转存为备份后
    /// 替换；替换失败时回滚备份。
    fn record_revision(&self, client: LocalClient, revision: &str) -> CommandResult<()> {
        let path = self.cache_dir.join(format!("{client}-index-revision.json"));
        let tmp = path.with_extension("json.tmp");
        let backup = path.with_extension("json.bak");
        let span = global().map(|log| log.operation("local_analysis.storage", "write_revision"));
        finish_span(
            span,
            (|| {
                use std::io::Write;
                let mut file = fs::File::create(&tmp)?;
                file.write_all(&serde_json::to_vec(revision)?)?;
                file.sync_all()?;
                drop(file);
                if path.exists() {
                    if backup.exists() {
                        fs::remove_file(&backup)?;
                    }
                    fs::rename(&path, &backup)?;
                }
                if let Err(error) = fs::rename(&tmp, &path) {
                    if backup.exists() {
                        let _ = fs::rename(&backup, &path);
                    }
                    return Err(error.into());
                }
                if backup.exists() {
                    let _ = fs::remove_file(backup);
                }
                Ok(())
            })(),
        )
    }

    /// 更新指定客户端的存储状态报告（`database` / `json` / `unscanned`）。
    fn report(
        &self,
        client: LocalClient,
        index: Option<&LocalIndex>,
        storage: &str,
        error: Option<String>,
    ) {
        self.update_client_status(client, |s| {
            s.restore_error = match index {
                None => error.clone(),
                Some(index) => index
                    .diagnostics
                    .iter()
                    .find(|d| d.code == "INDEX_ENTRY_CORRUPTED")
                    .map(|d| d.message.clone()),
            };
        });
        if let Ok(mut reports) = self.storage_reports.write() {
            reports.insert(
                client,
                LocalLibraryStorageStatus {
                    client,
                    storage: storage.into(),
                    revision: index.map(|i| i.summary.scanned_at.clone()),
                    entry_count: index.map_or(0, |i| i.entries.len()),
                    beatmap_count: index.map_or(0, |i| i.summary.beatmap_count),
                    error,
                },
            );
        }
    }

    /// 已拥有整份快照，此处不持有 SQLite 连接锁。
    fn decode_snapshot(
        client: LocalClient,
        snapshot: library::Snapshot,
        expected: Option<&String>,
    ) -> CommandResult<(LocalIndex, bool)> {
        // 快照版本、难度算法或修订号与本地期望不一致时拒绝该快照。
        if snapshot.schema != INDEX_SCHEMA
            || snapshot.algorithm != DIFFICULTY_ALGORITHM
            || expected.is_some_and(|revision| revision != &snapshot.revision)
        {
            return Err(CommandError::new(
                "LOCAL_INDEX_INCOMPATIBLE",
                "数据库索引版本不匹配，将尝试兼容的 JSON 索引；必要时请重新扫描",
            ));
        }
        let summary: LocalLibrarySummary = serde_json::from_str(&snapshot.summary_json)?;
        // 逐条校验 SHA-256 与条目键：哈希不匹配仍是数据库级损坏（整体拒绝）；
        // 单条 JSON 反序列化失败（旧版本曾把 NaN/Infinity 序列化为 null 等）
        // 只跳过该条目并记录诊断，避免一行坏数据报废整个快照。
        let mut corrupted_entries = 0usize;
        let mut entries = Vec::with_capacity(snapshot.entries.len());
        let snapshot_entry_count = snapshot.entries.len();
        for entry in snapshot.entries {
            if sha256(entry.json.as_bytes()) != entry.hash {
                return Err(CommandError::new(
                    "DATABASE_INDEX_INVALID",
                    "索引条目校验失败",
                ));
            }
            let value = match serde_json::from_str::<IndexedEntry>(&entry.json) {
                Ok(value) if value.key == entry.key => value,
                Ok(_) => {
                    corrupted_entries += 1;
                    continue;
                }
                Err(error) => {
                    corrupted_entries += 1;
                    if let Some(log) = global() {
                        log.log(
                            "WARN",
                            "local_analysis.storage",
                            format!("跳过无法反序列化的索引条目 {}：{error}", entry.key),
                        );
                    }
                    continue;
                }
            };
            entries.push(value);
        }
        if snapshot_entry_count > 0 && corrupted_entries == snapshot_entry_count {
            return Err(CommandError::new(
                "DATABASE_INDEX_INVALID",
                "索引条目全部损坏",
            ));
        }
        if summary.client != client
            || summary.source_root != snapshot.root
            || summary.scanned_at != snapshot.revision
        {
            return Err(CommandError::new(
                "DATABASE_INDEX_INVALID",
                "索引来源或版本不匹配",
            ));
        }
        let mut index = LocalIndex {
            schema: snapshot.schema,
            difficulty_algorithm: snapshot.algorithm,
            source_root: snapshot.root,
            summary,
            diagnostics: serde_json::from_str(&snapshot.diagnostics_json)?,
            entries,
            search_fields: Vec::new(),
            resource_lookup: BTreeMap::new(),
            beatmap_id_lookup: BTreeMap::new(),
            set_id_lookup: BTreeSet::new(),
            beatmap_md5_lookup: BTreeMap::new(),
            beatmap_sets: BTreeMap::new(),
            beatmap_orders: BTreeMap::new(),
            skin_orders: BTreeMap::new(),
        };
        index.rebuild_runtime_indexes();
        if corrupted_entries > 0 {
            // 修复期间跳过的条目要显式告知：写进诊断并在存储状态里可见。
            index.diagnostics.push(diagnostic(
                "INDEX_ENTRY_CORRUPTED",
                format!("{corrupted_entries} 个索引条目损坏已跳过，重新扫描后自动修复"),
                None,
            ));
            // 按实际保留的条目重算统计，但不能生成新的扫描修订。
            let mut repaired = build_summary(
                client,
                &index.source_root,
                &index.entries,
                index.summary.source_file_count,
                index.summary.source_bytes,
                index.diagnostics.len(),
            );
            repaired.scanned_at = index.summary.scanned_at;
            repaired.completeness = Completeness::Partial;
            index.summary = repaired;
        }
        Ok((index, corrupted_entries > 0))
    }

    /// 调用者持有 persistence 与同一数据库代次的共享会话直到发布。
    pub(super) fn restore_library(
        &self,
        client: LocalClient,
        session: Option<&DatabaseSession>,
    ) -> CommandResult<Option<LocalIndex>> {
        let expected = self.expected_revision(client)?;
        let mut warning = None;
        let mut revision = None;
        if let Some(database) = session {
            let loaded = database
                .with_database("load_library_snapshot", |db| {
                    revision = library::revision(&db.connection, &client.to_string())?;
                    library::load(&db.connection, &client.to_string())
                })
                .and_then(|snapshot| {
                    let Some(snapshot) = snapshot.flatten() else {
                        return Ok(None);
                    };
                    if revision.as_ref() != Some(&snapshot.revision) {
                        return Err(library::changed());
                    }
                    let span = global().map(|log| {
                        log.operation("local_analysis.storage", "decode_library_snapshot")
                    });
                    finish_span(
                        span,
                        Self::decode_snapshot(client, snapshot, expected.as_ref()),
                    )
                    .map(Some)
                });
            if database
                .with_database("verify_library_revision", |db| {
                    library::revision(&db.connection, &client.to_string())
                })
                .ok()
                .flatten()
                .flatten()
                != revision
                || self.expected_revision(client)? != expected
            {
                return Err(library::changed());
            }
            if expected
                .as_ref()
                .is_some_and(|r| newer_snapshot(revision.as_deref(), r))
            {
                return Err(library::changed());
            }
            match loaded {
                Ok(Some((index, repair))) => {
                    let mut warning = index
                        .diagnostics
                        .iter()
                        .find(|d| d.code == "INDEX_ENTRY_CORRUPTED")
                        .map(|d| d.message.clone());
                    if repair {
                        match self.save_database(client, &index, session, Some(revision.as_deref()))
                        {
                            Ok(true) => self.record_revision(client, &index.summary.scanned_at)?,
                            Err(error) if error.code == "LOCAL_INDEX_CHANGED" => return Err(error),
                            Err(error) => warning = Some(error.message),
                            _ => {}
                        }
                    }
                    self.report(client, Some(&index), "database", warning);
                    return Ok(Some(index));
                }
                Err(error) if error.code == "LOCAL_INDEX_CHANGED" => return Err(error),
                Err(error) => {
                    if matches!(
                        error.code.as_str(),
                        "DATABASE_INDEX_INVALID" | "LOCAL_INDEX_INCOMPATIBLE"
                    ) && let Ok(mut clients) = self.repair_clients.lock()
                    {
                        clients.insert(client);
                    }
                    warning = Some(error.message);
                }
                _ => {}
            }
        }
        let span = global().map(|log| log.operation("local_analysis.storage", "load_legacy_index"));
        // JSON 兜底仅在无修订记录，或其修订号恰为最新记录时可用，
        // 防止过期的 JSON 盖过更新的数据库快照。
        let index = load_index(&self.cache_dir, client, expected.as_deref());
        finish_span(span, Ok(()))?;
        if let Some(index) = &index {
            if newer_snapshot(revision.as_deref(), &index.summary.scanned_at)
                || self.expected_revision(client)? != expected
            {
                return Err(library::changed());
            }
            // A valid legacy JSON snapshot is enough to recover the database;
            // do not force a filesystem scan when that fallback succeeded.
            if let Ok(mut clients) = self.repair_clients.lock() {
                clients.remove(&client);
            }
            // Migrate only compatible cached data. No source scan or resource reads.
            match self.save_database(client, index, session, Some(revision.as_deref())) {
                Err(error) if error.code == "LOCAL_INDEX_CHANGED" => return Err(error),
                Ok(true) => {
                    self.record_revision(client, &index.summary.scanned_at)?;
                    self.report(client, Some(index), "database", None);
                }
                Ok(false) => self.report(client, Some(index), "json", warning),
                Err(error) => self.report(client, Some(index), "json", Some(error.message)),
            }
        } else {
            if warning.is_none()
                && (expected.is_some()
                    || data::index_path(&self.cache_dir, client).exists()
                    || data::index_path(&self.cache_dir, client)
                        .with_extension("json.bak")
                        .exists())
            {
                warning = Some("找不到兼容的最新索引，请重新扫描".into());
            }
            self.report(client, None, "unscanned", warning);
        }
        Ok(index)
    }

    /// 把索引写入 SQLite 快照；未附加数据库时返回 `false`，由调用方兜底。
    fn save_database(
        &self,
        client: LocalClient,
        index: &LocalIndex,
        session: Option<&DatabaseSession>,
        expected: Option<Option<&str>>,
    ) -> CommandResult<bool> {
        let Some(database) = session else {
            return Ok(false);
        };
        database
            .with_database("save_library_snapshot", |db| {
                let entries = index
                    .entries
                    .iter()
                    .map(|entry| {
                        // 条目主体以 JSON 加 SHA-256 落库；谱面额外物化查询列，
                        // 供 `beatmap_presence` 等场景 SQL 直读。
                        let json = serde_json::to_string(entry)?;
                        let beatmap = if let IndexedData::Beatmap { summary, .. } = &entry.data {
                            Some(library::Beatmap {
                                physical_path: entry.physical_path.to_string_lossy().into(),
                                logical_path: summary.resource.logical_path.clone(),
                                bytes: i64::try_from(entry.stamp.bytes).map_err(|_| {
                                    CommandError::new(
                                        "INDEX_SIZE_OVERFLOW",
                                        "文件大小超出数据库范围",
                                    )
                                })?,
                                modified_ms: i64::try_from(entry.stamp.modified_ms).map_err(
                                    |_| {
                                        CommandError::new(
                                            "INDEX_TIME_OVERFLOW",
                                            "文件时间超出数据库范围",
                                        )
                                    },
                                )?,
                                content_hash: entry.content_hash.clone(),
                                md5: entry.beatmap_md5.clone(),
                                id: summary.beatmap_id,
                                set_id: summary.beatmap_set_id,
                                ruleset: summary.ruleset.to_string(),
                                title: summary.title.clone(),
                                title_unicode: summary.title_unicode.clone(),
                                artist: summary.artist.clone(),
                                artist_unicode: summary.artist_unicode.clone(),
                                creator: summary.creator.clone(),
                                difficulty: summary.difficulty_name.clone(),
                            })
                        } else {
                            None
                        };
                        Ok(library::Entry {
                            key: entry.key.clone(),
                            hash: sha256(json.as_bytes()),
                            json,
                            beatmap,
                        })
                    })
                    .collect::<CommandResult<Vec<_>>>()?;
                library::save_checked(
                    &mut db.connection,
                    &library::Snapshot {
                        client: client.to_string(),
                        root: index.source_root.clone(),
                        schema: index.schema,
                        algorithm: index.difficulty_algorithm.clone(),
                        summary_json: serde_json::to_string(&index.summary)?,
                        diagnostics_json: serde_json::to_string(&index.diagnostics)?,
                        revision: index.summary.scanned_at.clone(),
                        completeness: match index.summary.completeness {
                            Completeness::Complete => "complete",
                            Completeness::Partial => "partial",
                        }
                        .into(),
                        entries,
                    },
                    expected,
                )
            })
            .map(|value| value.is_some())
    }

    pub(super) fn scan_epoch(&self, client: LocalClient) -> CommandResult<ScanEpoch> {
        let sources = self.persistence.lock().map_err(|_| state_error())?;
        let db = self.database()?;
        let session = db.as_ref().map(|db| db.session()).transpose()?;
        Ok(ScanEpoch::new(client, &sources, session.as_deref()))
    }

    #[cfg(test)]
    pub(super) fn store_and_publish(
        &self,
        client: LocalClient,
        index: LocalIndex,
    ) -> CommandResult<()> {
        self.commit_scan(client, index, self.scan_epoch(client)?)
    }

    /// 扫描完成后的统一落盘入口（持有持久化锁串行化）：先记修订号再写
    /// 数据库，数据库不可用或写失败时落 JSON 兜底，最后发布新索引供查询。
    pub(super) fn commit_scan(
        &self,
        client: LocalClient,
        index: LocalIndex,
        epoch: ScanEpoch,
    ) -> CommandResult<()> {
        let sources = self.persistence.lock().map_err(|_| state_error())?;
        let db = self.database()?;
        let session = db.as_ref().map(|db| db.session()).transpose()?;
        if self.stopping.load(AtomicOrdering::Acquire)
            || epoch != ScanEpoch::new(client, &sources, session.as_deref())
            || !source_matches(&self.sources.resolve(client)?, &index.source_root)
        {
            return Err(library::changed());
        }
        let previous = self.expected_revision(client)?;
        // The small intent file prevents an older DB snapshot winning after JSON fallback.
        self.record_revision(client, &index.summary.scanned_at)?;
        let saved = self.save_database(client, &index, session.as_deref(), None);
        match saved {
            Ok(true) => self.report(client, Some(&index), "database", None),
            other => {
                let span = global()
                    .map(|log| log.operation("local_analysis.storage", "save_legacy_index"));
                if let Err(error) =
                    finish_span(span, persist_index(&self.cache_dir, client, &index))
                {
                    // 两个目标均未提交，撤销意图，保留最后一个可恢复的修订。
                    let span = global()
                        .map(|log| log.operation("local_analysis.storage", "rollback_revision"));
                    let rollback = match previous {
                        Some(previous) => self.record_revision(client, &previous),
                        None => fs::remove_file(
                            self.cache_dir.join(format!("{client}-index-revision.json")),
                        )
                        .map_err(Into::into),
                    };
                    finish_span(span, rollback)?;
                    return Err(error);
                }
                self.report(client, Some(&index), "json", other.err().map(|e| e.message));
            }
        }
        let revision = index.summary.scanned_at.clone();
        self.indexes
            .write()
            .map_err(|_| state_error())?
            .insert(client, Arc::new(index));
        self.published(client, revision);
        Ok(())
    }

    /// 返回两个客户端的存储状态报告；尚无记录的客户端按"未扫描"填充。
    pub fn library_storage_status(&self) -> CommandResult<Vec<LocalLibraryStorageStatus>> {
        let reports = self.storage_reports.read().map_err(|_| state_error())?;
        Ok([LocalClient::Stable, LocalClient::Lazer]
            .into_iter()
            .map(|client| {
                reports
                    .get(&client)
                    .cloned()
                    .unwrap_or(LocalLibraryStorageStatus {
                        client,
                        storage: "unscanned".into(),
                        revision: None,
                        entry_count: 0,
                        beatmap_count: 0,
                        error: None,
                    })
            })
            .collect())
    }

    /// 迁移入口：先为缺失索引的客户端做缓存恢复（不触发文件扫描），再把
    /// 内存中的全部索引同步到数据库，最后返回最新存储状态。
    pub fn migrate_cached_indexes(&self) -> CommandResult<Vec<LocalLibraryStorageStatus>> {
        let _guard = self.persistence.lock().map_err(|_| state_error())?;
        if self.is_stopping() {
            return Err(state_error());
        }
        let db = self.database()?;
        let session = db.as_ref().map(|db| db.session()).transpose()?;
        // Recovery may bring back a DB whose latest snapshot had no JSON fallback.
        // Restore missing clients before syncing; never replace an already loaded newer scan.
        for client in [LocalClient::Stable, LocalClient::Lazer] {
            if self.current_index(client)?.is_none() {
                match self.restore_library(client, session.as_deref()) {
                    Ok(Some(index)) => {
                        let revision = index.summary.scanned_at.clone();
                        self.indexes
                            .write()
                            .map_err(|_| state_error())?
                            .insert(client, Arc::new(index));
                        self.published(client, revision);
                    }
                    Ok(None) => {}
                    Err(error) => self.report_storage_error(client, error),
                }
            }
        }
        let indexes = self.indexes.read().map_err(|_| state_error())?.clone();
        for (client, index) in indexes {
            let stored = session
                .as_ref()
                .map(|db| {
                    db.with_database("migration_revision", |db| {
                        library::revision(&db.connection, &client.to_string())
                    })
                })
                .transpose()?
                .flatten()
                .flatten();
            let expected = self.expected_revision(client)?;
            if expected
                .as_ref()
                .is_some_and(|r| r != &index.summary.scanned_at)
                || newer_snapshot(stored.as_deref(), &index.summary.scanned_at)
            {
                self.report_storage_error(client, library::changed());
                continue;
            }
            if stored.as_ref() == Some(&index.summary.scanned_at)
                && self
                    .storage_reports
                    .read()
                    .map_err(|_| state_error())?
                    .get(&client)
                    .is_some_and(|r| r.storage == "database" && r.error.is_none())
            {
                continue;
            }
            match self.save_database(client, &index, session.as_deref(), Some(stored.as_deref())) {
                Ok(true) => {
                    self.record_revision(client, &index.summary.scanned_at)?;
                    self.report(client, Some(&index), "database", None);
                }
                Ok(false) => self.report(
                    client,
                    Some(&index),
                    "json",
                    Some("请先初始化本地数据库".into()),
                ),
                Err(error) => self.report(client, Some(&index), "json", Some(error.message)),
            }
        }
        self.library_storage_status()
    }

    /// 查询一批在线谱面 ID 的本地存在性（单次至多 1000 个，忽略非正 ID）。
    /// 只要任一相关客户端的索引缺失、不完整或来源已变化，未命中的结论
    /// 只能是 `Unknown`，避免把"不确定"误报成 `Missing`。
    pub fn beatmap_presence(
        &self,
        ids: Vec<i32>,
        client: Option<LocalClient>,
    ) -> CommandResult<Vec<LocalBeatmapPresence>> {
        if ids.len() > 1000 {
            return Err(CommandError::new(
                "LOCAL_PRESENCE_LIMIT",
                "每次最多查询 1000 张谱面",
            ));
        }
        let ids = ids
            .into_iter()
            .filter(|id| *id > 0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let status = self.index_load_status()?;
        // known：相关客户端的索引是否全部可信；usable：是否至少有一个可用索引。
        let mut known = status.phase == LocalIndexLoadPhase::Ready;
        let mut usable = false;
        let mut found = BTreeMap::<i32, Vec<LocalClient>>::new();
        for source_client in [LocalClient::Stable, LocalClient::Lazer]
            .into_iter()
            .filter(|c| client.is_none_or(|selected| selected == *c))
        {
            if status
                .clients
                .get(&source_client)
                .is_some_and(|s| s.restore_error.is_some())
            {
                known = false;
            }
            let source = self.sources.resolve(source_client)?;
            let cached = self.current_index(source_client)?;
            if source.status.data_root.is_none() && source.status.configured_path.is_none() {
                // An automatically detected installation may have gone offline.
                // A previously indexed client cannot be treated as never installed.
                if cached.is_some() {
                    known = false;
                }
                continue;
            }
            let Some(index) = cached.filter(|index| source_matches(&source, &index.source_root))
            else {
                known = false;
                continue;
            };
            usable = true;
            let phase = status
                .clients
                .get(&source_client)
                .map(|s| s.phase.as_str())
                .unwrap_or("idle");
            // 逐文件诊断（解析失败等）只影响对应文件本身的条目，不影响其余
            // 条目 ID 的可信度：绝大多数谱面成功入索引时，未命中仍可判定
            // Missing。真正全局不可信的是扫描未完整完成或客户端级异常。
            if index.summary.completeness != Completeness::Complete
                || matches!(phase, "pending" | "scanning" | "error")
            {
                known = false;
            }
            // 优先 SQL 直查；数据库不可用或查询失败时回退内存查找表。
            let present = self
                .database()?
                .and_then(|db| {
                    db.with_database("query_beatmap_presence", |database| {
                        library::present_ids(
                            &database.connection,
                            &source_client.to_string(),
                            &index.source_root,
                            &index.summary.scanned_at,
                            &ids,
                        )
                    })
                    .ok()
                    .flatten()
                    .flatten()
                })
                .unwrap_or_else(|| {
                    ids.iter()
                        .filter(|id| index.beatmap_id_lookup.contains_key(id))
                        .copied()
                        .collect()
                });
            for id in present {
                found.entry(id).or_default().push(source_client);
            }
        }
        // 只有"索引全部可信且至少完成过一次扫描"时，未命中才判定为 Missing。
        Ok(ids
            .into_iter()
            .map(|beatmap_id| {
                let clients = found.remove(&beatmap_id).unwrap_or_default();
                LocalBeatmapPresence {
                    beatmap_id,
                    status: if !clients.is_empty() {
                        LocalPresenceState::Present
                    } else if known && usable {
                        LocalPresenceState::Missing
                    } else {
                        LocalPresenceState::Unknown
                    },
                    clients,
                }
            })
            .collect())
    }
}
