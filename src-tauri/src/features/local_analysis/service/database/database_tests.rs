//! SQLite 索引存储的迁移、故障回退与谱面存在性判定测试。
use super::super::tests::{OSU_FIXTURE, fixture_service};
use super::*;

/// 在临时目录初始化本地数据库并挂载到服务。
fn attach(app: &Path, service: &LocalAnalysisService) -> Arc<LocalDatabaseService> {
    let database = Arc::new(LocalDatabaseService::new(app));
    database
        .initialize(&app.join("数据库 数据集").to_string_lossy())
        .unwrap();
    service.attach_database(Arc::clone(&database)).unwrap();
    database
}

/// 执行一次同步扫描（无进度回调、不取消）。
fn scan(service: &LocalAnalysisService) {
    service
        .run_scan(
            LocalClient::Stable,
            false,
            Arc::new(|_| {}),
            &AtomicBool::new(false),
        )
        .unwrap();
}

/// 旧 JSON 缓存不重扫即可迁入数据库，且重启后以数据库快照为准。
#[test]
fn migrates_legacy_cache_without_scanning_and_prefers_new_database_after_restart() {
    let (app, _stable, legacy, path) = fixture_service();
    fs::write(&path, OSU_FIXTURE.replace("BeatmapID:-1", "BeatmapID:42")).unwrap();
    scan(&legacy);
    let cache_path = super::super::data::index_path(&legacy.cache_dir, LocalClient::Stable);
    let original = fs::read(&cache_path).unwrap();
    let index_before = serde_json::to_value(
        legacy
            .current_index(LocalClient::Stable)
            .unwrap()
            .unwrap()
            .as_ref(),
    )
    .unwrap();
    let database = attach(app.path(), &legacy);
    legacy.load_cached_indexes();
    assert_eq!(
        legacy.library_storage_status().unwrap()[0].storage,
        "database"
    );
    assert_eq!(fs::read(&cache_path).unwrap(), original);
    database
        .with_database("verify_migration", |db| {
            let snapshot = library::load(&db.connection, "stable")?.unwrap();
            assert_eq!(
                snapshot.entries.len(),
                index_before["entries"].as_array().unwrap().len()
            );
            assert_eq!(
                db.connection
                    .query_row(
                        "SELECT COUNT(*) FROM beatmap_metadata WHERE beatmap_id=42",
                        [],
                        |row| row.get::<_, i32>(0)
                    )
                    .unwrap(),
                1
            );
            Ok(())
        })
        .unwrap();
    let restored = LocalAnalysisService::new(app.path()).unwrap();
    restored.attach_database(Arc::clone(&database)).unwrap();
    restored.load_cached_indexes();
    assert_eq!(
        serde_json::to_value(
            restored
                .current_index(LocalClient::Stable)
                .unwrap()
                .unwrap()
                .as_ref()
        )
        .unwrap(),
        index_before
    );
    fs::write(
        &path,
        OSU_FIXTURE
            .replace("BeatmapID:-1", "BeatmapID:42")
            .replace("Title:Fixture", "Title:Changed in database"),
    )
    .unwrap();
    scan(&restored);
    assert_eq!(
        fs::read(&cache_path).unwrap(),
        original,
        "DB writes do not rewrite the legacy index"
    );
    // Resource metadata remains readable even without reopening the physical .osu file.
    fs::remove_file(&path).unwrap();
    let restarted = LocalAnalysisService::new(app.path()).unwrap();
    restarted.attach_database(database).unwrap();
    restarted.load_cached_indexes();
    assert_eq!(
        restarted
            .query_beatmaps(BeatmapQuery::default())
            .unwrap()
            .items[0]
            .title,
        "Changed in database"
    );
    assert_eq!(
        restarted.library_storage_status().unwrap()[0].storage,
        "database"
    );
}

/// 数据库快照元数据被篡改后，重启时能一次性自愈并回到数据库存储。
#[test]
fn mismatched_database_snapshot_is_rebuilt_once() {
    let (app, _stable, service, _path) = fixture_service();
    scan(&service);
    let database = attach(app.path(), &service);
    service.migrate_cached_indexes().unwrap();
    database
        .with_database("corrupt_snapshot_count", |db| {
            db.connection
                .execute(
                    "UPDATE library_snapshots SET entry_count = entry_count + 1",
                    [],
                )
                .unwrap();
            Ok(())
        })
        .unwrap();
    let cache_path = super::super::data::index_path(&service.cache_dir, LocalClient::Stable);
    let _ = fs::remove_file(&cache_path);
    let _ = fs::remove_file(cache_path.with_extension("json.bak"));

    let restarted = LocalAnalysisService::new(app.path()).unwrap();
    restarted.attach_database(Arc::clone(&database)).unwrap();
    restarted.load_cached_indexes();

    assert!(
        restarted
            .current_index(LocalClient::Stable)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        restarted.library_storage_status().unwrap()[0].storage,
        "database"
    );
    database
        .with_database("verify_repaired_snapshot", |db| {
            assert!(library::load(&db.connection, "stable")?.is_some());
            Ok(())
        })
        .unwrap();
}

/// 单条 JSON 载荷损坏（历史版本把 NaN/Infinity 序列化为 `null`）时，重启恢复
/// 应跳过该条目、记录诊断并立即回写快照自愈，其余条目不受影响。
#[test]
fn corrupted_entry_is_skipped_and_database_self_heals_on_restart() {
    let (app, _stable, service, _path) = fixture_service();
    scan(&service);
    let database = attach(app.path(), &service);
    service.migrate_cached_indexes().unwrap();

    let entry_count_before = database
        .with_database("count_entries_before_corruption", |db| {
            Ok(db
                .connection
                .query_row("SELECT COUNT(*) FROM resource_entries", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap())
        })
        .unwrap()
        .expect("database attached");

    // 把某条谱面的 bpm 改成 null，并把载荷哈希同步改写为损坏内容——
    // 复现"哈希校验通过但反序列化失败"的历史损坏形态。
    database
        .with_database("corrupt_entry_payload", |db| {
            let (key, json): (String, String) = db.connection.query_row(
                "SELECT entry_key, payload_json FROM resource_entries WHERE payload_json LIKE '%\"bpm\"%' LIMIT 1",
                [],
                |row| Ok((row.get(0).unwrap(), row.get(1).unwrap())),
            ).unwrap();
            let corrupted = json.replace("\"bpm\":", "\"bpm\":null,\"bpm_orig\":");
            assert_ne!(corrupted, json, "fixture entry must contain a bpm field");
            db.connection.execute(
                "UPDATE resource_entries SET payload_json=?1, payload_hash=?2 WHERE entry_key=?3",
                rusqlite::params![corrupted, sha256(corrupted.as_bytes()), key],
            ).unwrap();
            Ok(())
        })
        .unwrap();
    let cache_path = super::super::data::index_path(&service.cache_dir, LocalClient::Stable);
    let _ = fs::remove_file(&cache_path);
    let _ = fs::remove_file(cache_path.with_extension("json.bak"));

    let restarted = LocalAnalysisService::new(app.path()).unwrap();
    restarted.attach_database(Arc::clone(&database)).unwrap();
    restarted.load_cached_indexes();

    let index = restarted
        .current_index(LocalClient::Stable)
        .unwrap()
        .expect("其余条目仍应恢复出完整索引");
    assert_eq!(index.entries.len() as i64, entry_count_before - 1);
    assert_eq!(index.summary.completeness, Completeness::Partial);
    assert_eq!(index.summary.diagnostic_count, index.diagnostics.len());
    assert_eq!(
        index.summary.beatmap_count,
        index
            .entries
            .iter()
            .filter(|entry| matches!(entry.data, IndexedData::Beatmap { .. }))
            .count()
    );
    assert!(
        restarted.index_load_status().unwrap().clients[&LocalClient::Stable]
            .restore_error
            .is_some()
    );
    assert!(
        index
            .diagnostics
            .iter()
            .any(|item| item.code == "INDEX_ENTRY_CORRUPTED")
    );
    assert_eq!(
        restarted.library_storage_status().unwrap()[0].storage,
        "database"
    );
    // 自愈：坏行已从快照中清除。
    database
        .with_database("verify_healed_snapshot", |db| {
            let remaining: i64 = db
                .connection
                .query_row("SELECT COUNT(*) FROM resource_entries", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(remaining, entry_count_before - 1);
            Ok(())
        })
        .unwrap();
}

/// SQL 写入失败时回退 JSON 缓存，恢复写入后可重新迁回数据库。
#[test]
fn failed_sql_write_falls_back_and_old_database_cannot_win_on_restart() {
    let (app, _stable, service, path) = fixture_service();
    scan(&service);
    let database = attach(app.path(), &service);
    service.load_cached_indexes();
    database.with_database("inject_write_failure", |db| {
        db.connection.execute_batch("CREATE TRIGGER fail_write BEFORE UPDATE ON resource_entries BEGIN SELECT RAISE(ABORT,'injected failure'); END;").unwrap();
        Ok(())
    }).unwrap();
    fs::write(
        &path,
        OSU_FIXTURE.replace("Title:Fixture", "Title:Updated while database cannot write"),
    )
    .unwrap();
    scan(&service);
    let report = service.library_storage_status().unwrap();
    assert_eq!(report[0].storage, "json");
    assert!(report[0].error.is_some());
    let restarted = LocalAnalysisService::new(app.path()).unwrap();
    restarted.attach_database(Arc::clone(&database)).unwrap();
    restarted.load_cached_indexes();
    assert_eq!(
        restarted
            .query_beatmaps(BeatmapQuery::default())
            .unwrap()
            .items[0]
            .title,
        "Updated while database cannot write"
    );
    assert_eq!(
        restarted.library_storage_status().unwrap()[0].storage,
        "json"
    );
    database
        .with_database("remove_write_failure", |db| {
            db.connection
                .execute_batch("DROP TRIGGER fail_write")
                .unwrap();
            Ok(())
        })
        .unwrap();
    assert_eq!(
        restarted.migrate_cached_indexes().unwrap()[0].storage,
        "database"
    );
    let final_restart = LocalAnalysisService::new(app.path()).unwrap();
    final_restart.attach_database(database).unwrap();
    final_restart.load_cached_indexes();
    assert_eq!(
        final_restart.library_storage_status().unwrap()[0].storage,
        "database"
    );
    assert_eq!(
        final_restart
            .query_beatmaps(BeatmapQuery::default())
            .unwrap()
            .items[0]
            .title,
        "Updated while database cannot write"
    );
}

/// 数据库离线时不回退到过期的 JSON，恢复后仍以最新数据库数据为准。
#[test]
fn missing_latest_database_does_not_restore_stale_json() {
    let (app, _stable, service, path) = fixture_service();
    scan(&service);
    let database = attach(app.path(), &service);
    service.load_cached_indexes();
    fs::write(
        &path,
        OSU_FIXTURE.replace("Title:Fixture", "Title:Latest database revision"),
    )
    .unwrap();
    scan(&service);
    database.shutdown();
    let original = app.path().join("数据库 数据集");
    let offline = app.path().join("offline-database");
    fs::rename(&original, &offline).unwrap();
    let reopened_db = Arc::new(LocalDatabaseService::new(app.path()));
    let restarted = LocalAnalysisService::new(app.path()).unwrap();
    restarted.attach_database(Arc::clone(&reopened_db)).unwrap();
    restarted.load_cached_indexes();
    assert!(
        restarted
            .current_index(LocalClient::Stable)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        restarted
            .beatmap_presence(vec![42], Some(LocalClient::Stable))
            .unwrap()[0]
            .status,
        LocalPresenceState::Unknown
    );
    fs::rename(&offline, &original).unwrap();
    reopened_db.retry().unwrap();
    assert_eq!(
        restarted.migrate_cached_indexes().unwrap()[0].storage,
        "database"
    );
    assert_eq!(
        restarted
            .query_beatmaps(BeatmapQuery::default())
            .unwrap()
            .items[0]
            .title,
        "Latest database revision"
    );
}

/// 数据库往返保留 Lazer 文件清单与重复条目，存在性查询可跨客户端命中。
#[test]
fn database_roundtrip_keeps_lazer_resource_manifest_skins_and_duplicate_maps() {
    let (app, _stable, service, path) = fixture_service();
    fs::write(&path, OSU_FIXTURE.replace("BeatmapID:-1", "BeatmapID:42")).unwrap();
    fs::copy(&path, path.with_file_name("duplicate.osu")).unwrap();
    scan(&service);
    let database = attach(app.path(), &service);
    let lazer = app.path().join("lazer 数据");
    fs::create_dir_all(lazer.join("files")).unwrap();
    fs::write(lazer.join("client.realm"), []).unwrap();
    let source = service.set_source(LocalClient::Lazer, &lazer).unwrap();
    let mut index = (*service.current_index(LocalClient::Stable).unwrap().unwrap()).clone();
    index.source_root = source.data_root.unwrap();
    index.summary.source_root = index.source_root.clone();
    index.summary.client = LocalClient::Lazer;
    for entry in &mut index.entries {
        entry.lazer_files = Some(vec![lazer_realm::LazerRealmFile {
            filename: "audio.mp3".into(),
            hash: "blob-hash".into(),
            size: 123,
        }]);
        if let IndexedData::Beatmap { summary, detail } = &mut entry.data {
            summary.resource.client = LocalClient::Lazer;
            summary.resource.logical_path = Some("realm/path".into());
            detail.summary = summary.clone();
        }
    }
    let expected = serde_json::to_value(&index).unwrap();
    service
        .store_and_publish(LocalClient::Lazer, index)
        .unwrap();
    service.migrate_cached_indexes().unwrap();
    let restarted = LocalAnalysisService::new(app.path()).unwrap();
    restarted.attach_database(Arc::clone(&database)).unwrap();
    restarted.load_cached_indexes();
    assert_eq!(
        serde_json::to_value(
            restarted
                .current_index(LocalClient::Lazer)
                .unwrap()
                .unwrap()
                .as_ref()
        )
        .unwrap(),
        expected
    );
    let result = restarted.beatmap_presence(vec![42], None).unwrap();
    assert_eq!(
        result[0].clients,
        vec![LocalClient::Stable, LocalClient::Lazer]
    );
    assert_eq!(
        restarted
            .beatmap_presence(vec![42], Some(LocalClient::Lazer))
            .unwrap()[0]
            .clients,
        vec![LocalClient::Lazer]
    );
    database
        .with_database("verify_duplicates", |db| {
            assert_eq!(
                db.connection
                    .query_row(
                        "SELECT COUNT(*) FROM beatmap_metadata WHERE beatmap_id=42",
                        [],
                        |r| r.get::<_, i32>(0)
                    )
                    .unwrap(),
                4
            );
            Ok(())
        })
        .unwrap();
}

/// 逐文件解析诊断（如单个损坏 .osu）只影响该文件本身，不应推翻其余条目
/// 的缺失判定：完整性仍为 complete 时未命中依旧判 `Missing` 而非 `Unknown`。
#[test]
fn presence_stays_decisive_with_per_file_parse_diagnostics() {
    let (app, _stable, service, path) = fixture_service();
    fs::write(&path, OSU_FIXTURE.replace("BeatmapID:-1", "BeatmapID:42")).unwrap();
    let _database = attach(app.path(), &service);
    scan(&service);
    service.load_cached_indexes();
    let mut index = (*service.current_index(LocalClient::Stable).unwrap().unwrap()).clone();
    index.diagnostics.push(ScanDiagnostic {
        code: "BEATMAP_PARSE_ERROR".into(),
        message: "谱面没有可识别的 HitObject".into(),
        logical_path: Some("broken.osu".into()),
        resource_id: None,
    });
    service
        .store_and_publish(LocalClient::Stable, index)
        .unwrap();
    let result = service
        .beatmap_presence(vec![42, 99], Some(LocalClient::Stable))
        .unwrap();
    assert_eq!(result[0].status, LocalPresenceState::Present);
    assert_eq!(result[1].status, LocalPresenceState::Missing);
}

/// 部分扫描、扫描中、来源离线与来源变更都必须给出 `Unknown` 而非误判缺失。
#[test]
fn presence_distinguishes_partial_pending_unavailable_and_changed_sources() {
    let (app, stable, service, path) = fixture_service();
    fs::write(&path, OSU_FIXTURE.replace("BeatmapID:-1", "BeatmapID:42")).unwrap();
    let _database = attach(app.path(), &service);
    scan(&service);
    service.load_cached_indexes();
    let result = service
        .beatmap_presence(vec![42, 99, 42, -1], Some(LocalClient::Stable))
        .unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].status, LocalPresenceState::Present);
    assert_eq!(result[1].status, LocalPresenceState::Missing);
    // A formerly automatic second source disappearing must not prove absence.
    let old_lazer = service.current_index(LocalClient::Stable).unwrap().unwrap();
    service
        .indexes
        .write()
        .unwrap()
        .insert(LocalClient::Lazer, old_lazer);
    assert_eq!(
        service.beatmap_presence(vec![99], None).unwrap()[0].status,
        LocalPresenceState::Unknown
    );
    service.indexes.write().unwrap().remove(&LocalClient::Lazer);
    service.update_client_status(LocalClient::Stable, |s| s.phase = "pending".into());
    assert_eq!(
        service
            .beatmap_presence(vec![99], Some(LocalClient::Stable))
            .unwrap()[0]
            .status,
        LocalPresenceState::Unknown
    );
    service.update_client_status(LocalClient::Stable, |s| s.phase = "watching".into());
    let mut index = (*service.current_index(LocalClient::Stable).unwrap().unwrap()).clone();
    index.summary.completeness = Completeness::Partial;
    service
        .store_and_publish(LocalClient::Stable, index)
        .unwrap();
    assert_eq!(
        service
            .beatmap_presence(vec![99], Some(LocalClient::Stable))
            .unwrap()[0]
            .status,
        LocalPresenceState::Unknown
    );
    fs::rename(
        stable.path().join("Songs"),
        stable.path().join("OfflineSongs"),
    )
    .unwrap();
    assert_eq!(
        service
            .beatmap_presence(vec![42], Some(LocalClient::Stable))
            .unwrap()[0]
            .status,
        LocalPresenceState::Unknown
    );
    let new_root = app.path().join("new-source");
    fs::create_dir_all(new_root.join("Songs")).unwrap();
    fs::write(new_root.join("osu!.exe"), []).unwrap();
    service.set_source(LocalClient::Stable, &new_root).unwrap();
    assert_eq!(
        service
            .beatmap_presence(vec![42], Some(LocalClient::Stable))
            .unwrap()[0]
            .status,
        LocalPresenceState::Unknown
    );
    assert!(service.beatmap_presence(vec![1; 1001], None).is_err());
}

#[test]
fn failed_task_and_failed_client_are_distinct_and_recoverable() {
    let (app, _stable, service, _path) = fixture_service();
    scan(&service);
    fs::write(service.cache_dir.join("lazer-index.json"), "broken").unwrap();
    let fresh = LocalAnalysisService::new(app.path()).unwrap();
    fresh.restore_failed(CommandError::new("TASK_PANICKED", "task failed"));
    assert_eq!(
        fresh.index_load_status().unwrap().phase,
        LocalIndexLoadPhase::Error
    );
    fresh.load_cached_indexes();
    let status = fresh.index_load_status().unwrap();
    assert_eq!(status.phase, LocalIndexLoadPhase::Ready);
    let stable = &status.clients[&LocalClient::Stable];
    assert!(stable.last_scan_at.is_some() && stable.restore_error.is_none());
    assert!(status.clients[&LocalClient::Lazer].restore_error.is_some());
    fs::remove_file(service.cache_dir.join("lazer-index.json")).unwrap();
    fresh.load_cached_indexes();
    assert!(
        fresh.index_load_status().unwrap().clients[&LocalClient::Lazer]
            .restore_error
            .is_none()
    );
}

#[test]
fn watcher_consumes_queued_change_after_failure_and_recovers_only_scanned_client() {
    let (_app, _stable, service, _) = fixture_service();
    let (send, events) = mpsc::sync_channel(1);
    send.send(()).unwrap();
    assert_eq!(
        service.next_change(&events, Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
    service.restore_failed(CommandError::new("TASK_QUEUE_FULL", "queue full"));
    service.next_change(&events, Duration::ZERO).unwrap();
    let client = LocalClient::Stable;
    service.scan(client, false, Arc::new(|_| {})).unwrap();
    let status = service.index_load_status().unwrap();
    assert_eq!(status.phase, LocalIndexLoadPhase::Ready);
    assert!(status.error.is_none());
    assert!(status.clients[&client].restore_error.is_none());
    assert!(status.clients[&client].last_scan_at.is_some());
    assert!(status.clients[&LocalClient::Lazer].restore_error.is_some());
    service.report_storage_error(client, library::changed());
    assert_eq!(service.index_load_status().unwrap(), status);
    assert_eq!(
        service.beatmap_presence(vec![999], None).unwrap()[0].status,
        LocalPresenceState::Unknown
    );
    assert_eq!(
        service.beatmap_presence(vec![999], Some(client)).unwrap()[0].status,
        LocalPresenceState::Missing
    );
    send.send(()).unwrap();
    service.next_change(&events, Duration::ZERO).unwrap();
}

#[test]
fn failed_scan_does_not_prevent_manual_retry() {
    let (_app, _stable, service, _) = fixture_service();
    let client = LocalClient::Stable;
    service.restore_failed(CommandError::new("TASK_PANICKED", "worker failed"));
    let error = service
        .scan(client, true, Arc::new(|_| panic!("failed callback")))
        .unwrap_err();
    assert_eq!(error.code, "TASK_PANICKED");
    assert!(!service.restored());
    service.scan(client, true, Arc::new(|_| {})).unwrap();
    assert!(service.restored());
    assert!(
        service.index_load_status().unwrap().clients[&client]
            .restore_error
            .is_none()
    );
}

#[test]
fn source_aba_and_same_uuid_retry_reject_inflight_scans() {
    let (app, stable, service, _) = fixture_service();
    let db = attach(app.path(), &service);
    scan(&service);
    let client = LocalClient::Stable;
    let previous = service.current_index(client).unwrap().unwrap();
    let second = app.path().join("second");
    fs::create_dir_all(second.join("Songs")).unwrap();
    fs::write(second.join("osu!.exe"), []).unwrap();
    let service = Arc::new(service);
    for reopen in [true, false] {
        let pause = Arc::new(std::sync::Barrier::new(2));
        let worker = service.clone();
        let barrier = pause.clone();
        let handle = thread::spawn(move || {
            worker.scan(
                client,
                true,
                Arc::new(move |progress| {
                    if progress.phase == "finalizing" && progress.percent == 99.0 {
                        barrier.wait();
                        barrier.wait();
                    }
                }),
            )
        });
        pause.wait();
        if reopen {
            db.retry().unwrap();
        } else {
            service.set_source(client, &second).unwrap();
            service.set_source(client, stable.path()).unwrap();
        }
        pause.wait();
        assert_eq!(
            handle.join().unwrap().unwrap_err().code,
            "LOCAL_INDEX_CHANGED"
        );
        assert!(Arc::ptr_eq(
            &previous,
            &service.current_index(client).unwrap().unwrap()
        ));
        assert_eq!(
            service.expected_revision(client).unwrap().as_ref(),
            Some(&previous.summary.scanned_at)
        );
    }
}

#[test]
fn double_write_failure_preserves_revision_and_matching_json_backup() {
    let (app, _stable, service, _) = fixture_service();
    let client = LocalClient::Stable;
    scan(&service);
    let previous = service.current_index(client).unwrap().unwrap();
    let db = attach(app.path(), &service);
    db.with_database("read_only", |db| {
        db.connection.execute_batch("PRAGMA query_only=ON").unwrap();
        Ok(())
    })
    .unwrap();
    fs::create_dir(service.cache_dir.join("stable-index.json.tmp")).unwrap();
    let mut candidate = (*previous).clone();
    candidate.summary.scanned_at = "2099-01-01T00:00:00Z".into();
    assert!(
        service
            .store_and_publish(client, candidate.clone())
            .is_err()
    );
    assert_eq!(
        service.expected_revision(client).unwrap().as_ref(),
        Some(&previous.summary.scanned_at)
    );
    assert!(Arc::ptr_eq(
        &previous,
        &service.current_index(client).unwrap().unwrap()
    ));
    let primary = data::index_path(&service.cache_dir, client);
    fs::copy(&primary, primary.with_extension("json.bak")).unwrap();
    fs::write(&primary, serde_json::to_vec(&candidate).unwrap()).unwrap();
    let fresh = LocalAnalysisService::new(app.path()).unwrap();
    fresh.load_cached_indexes();
    assert_eq!(
        fresh
            .current_index(client)
            .unwrap()
            .unwrap()
            .summary
            .scanned_at,
        previous.summary.scanned_at
    );
}

#[test]
fn stale_repair_cannot_replace_new_revision_or_commit_after_shutdown() {
    let (app, _stable, service, _) = fixture_service();
    let db = attach(app.path(), &service);
    scan(&service);
    let client = LocalClient::Stable;
    let index = service.current_index(client).unwrap().unwrap();
    let session = db.session().unwrap();
    session
        .with_database("change_revision", |db| {
            db.connection
                .execute("UPDATE library_snapshots SET revision='newer'", [])
                .unwrap();
            Ok(())
        })
        .unwrap();
    let result = service.save_database(
        client,
        &index,
        Some(&session),
        Some(Some(&index.summary.scanned_at)),
    );
    assert_eq!(result.unwrap_err().code, "LOCAL_INDEX_CHANGED");
    drop(session);
    let epoch = service.scan_epoch(client).unwrap();
    service.shutdown();
    assert!(
        service
            .commit_scan(client, (*index).clone(), epoch)
            .is_err()
    );
    db.with_database("verify", |db| {
        assert_eq!(
            library::revision(&db.connection, "stable")?.as_deref(),
            Some("newer")
        );
        Ok(())
    })
    .unwrap();
}
