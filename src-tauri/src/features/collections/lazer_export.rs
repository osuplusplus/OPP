//! Builds an independent Stable-format directory for the lazer setup wizard.

use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use md5::{Digest, Md5};
use serde::Deserialize;
use tauri::{AppHandle, Manager};
use tempfile::{Builder, TempDir};

use super::{
    LazerExportResult, downloads,
    stable::{
        copy_directory, resolve_lazer_export_dir, selected_stable_db, write_lazer_import_files,
    },
    task::emit_collection_progress,
};
use crate::{
    domain::Ruleset,
    error::{CommandError, CommandResult},
    features::{
        local_analysis::{LocalAnalysisService, LocalClient},
        online_beatmaps::{
            BeatmapDownloadItem, BeatmapDownloadRequest, MAX_BATCH_ITEMS,
            download_online_beatmapsets,
        },
    },
    infrastructure::{
        logging::{finish_span, global},
        tasks::blocking_io,
    },
    state::AppState,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LazerExportDownloadOptions {
    rulesets: Vec<Ruleset>,
    provider: String,
    include_video: bool,
    archive_directory: Option<String>,
}

#[tauri::command]
pub async fn export_lazer_bundle(
    directory: String,
    folder_ids: Vec<String>,
    archive_paths: Option<Vec<String>>,
    delete_archives: Option<bool>,
    download: Option<LazerExportDownloadOptions>,
    app: AppHandle,
) -> CommandResult<LazerExportResult> {
    let span = global().map(|logger| logger.operation("collections", "export_lazer_bundle"));
    let result = export_bundle(
        &app,
        directory,
        Arc::new(folder_ids),
        archive_paths.unwrap_or_default(),
        delete_archives.unwrap_or(true),
        download,
    )
    .await;
    finish_span(span, result)
}

async fn export_bundle(
    app: &AppHandle,
    directory: String,
    folder_ids: Arc<Vec<String>>,
    archive_paths: Vec<String>,
    delete_archives: bool,
    download: Option<LazerExportDownloadOptions>,
) -> CommandResult<LazerExportResult> {
    let state = app.state::<AppState>();
    let handle = app.clone();
    let selected_folders = Arc::clone(&folder_ids);
    let (staging, songs_root, copied_sets, local_checksums, mut extracted) =
        blocking_io("prepare_lazer_collection_export", move || {
            let root = resolve_lazer_export_dir(&directory)?;
            let staging = create_export_directory(&root)?;
            let songs_root = staging.path().join("Songs");
            fs::create_dir(&songs_root)?;
            let state = handle.state::<AppState>();
            let requested = {
                let file = state.collections.value.lock()?;
                selected_stable_db(&file, &selected_folders).2
            };
            let (copied_sets, local_checksums) =
                copy_local_beatmaps(&state.local_analysis, &songs_root, &requested);
            let extracted = downloads::extract_archives_for_bundle(&songs_root, &archive_paths)?;
            Ok::<_, CommandError>((staging, songs_root, copied_sets, local_checksums, extracted))
        })
        .await??;

    let selected = folder_ids.iter().cloned().collect::<HashSet<_>>();
    let mut download_failures = Vec::new();
    if let Some(options) = download {
        let report = |phase: &str, processed, total, message| {
            emit_collection_progress(app, phase, processed, total, message);
        };
        // Presence means a file was actually packaged in this export.
        let cancel = AtomicBool::new(false);
        let items = match downloads::missing_collection_download_items(
            &selected,
            Some(&options.rulesets),
            &state,
            &cancel,
            &report,
            |entry| {
                entry.checksum.as_ref().is_some_and(|checksum| {
                    let checksum = checksum.to_ascii_lowercase();
                    local_checksums.contains(&checksum)
                        || extracted.extracted_checksums.contains(&checksum)
                })
            },
        )
        .await
        {
            Ok(items) => items,
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "COLLECTION_LOOKUP_FAILED" | "COLLECTION_LOOKUP_AUTH_REQUIRED"
                ) =>
            {
                download_failures.push(error.message);
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        let items = items
            .into_iter()
            .filter(|item| item.beatmapset_id > 0)
            .map(|item| BeatmapDownloadItem {
                beatmapset_id: item.beatmapset_id as u64,
                artist: item.artist,
                title: item.title,
                expected_beatmap_ids: vec![],
                allow_extra_difficulties: true,
            })
            .collect::<Vec<_>>();

        if !items.is_empty() {
            let supplied_directory = options
                .archive_directory
                .filter(|path| !path.trim().is_empty());
            let managed_cache = if delete_archives {
                Some(
                    Builder::new()
                        .prefix(".opp-lazer-cache-")
                        .tempdir_in(staging.path())?,
                )
            } else {
                None
            };
            let destination = if let Some(cache) = managed_cache.as_ref() {
                cache.path().to_path_buf()
            } else {
                supplied_directory.map_or_else(|| staging.path().join("Archives"), PathBuf::from)
            };
            for chunk in items.chunks(MAX_BATCH_ITEMS) {
                let result = download_online_beatmapsets(
                    app.clone(),
                    BeatmapDownloadRequest {
                        destination: destination.to_string_lossy().into_owned(),
                        items: chunk.to_vec(),
                        provider: options.provider.clone(),
                        overwrite: false,
                        include_video: options.include_video,
                        open_after_download: Some(false),
                    },
                )
                .await?;
                if result.cancelled {
                    return Err(CommandError::new("DOWNLOAD_CANCELLED", "已取消 lazer 导出"));
                }
                download_failures.extend(result.failures.into_iter().map(|failure| {
                    format!(
                        "{}（{}）：{}",
                        failure.title, failure.beatmapset_id, failure.message
                    )
                }));
                let songs_root = songs_root.clone();
                let batch = blocking_io("extract_lazer_export_archives", move || {
                    downloads::extract_archives_for_bundle(&songs_root, &result.completed_paths)
                })
                .await??;
                extracted.append(batch);
            }
            if let Some(cache) = managed_cache {
                cache.close()?;
            }
        }
    }

    let handle = app.clone();
    blocking_io("write_lazer_collection_export", move || {
        let state = handle.state::<AppState>();
        let (db, skipped_entries, checksums) =
            if extracted.downloaded.is_empty() && extracted.legacy_maps.is_empty() {
                let file = state.collections.value.lock()?;
                selected_stable_db(&file, &folder_ids)
            } else {
                state.collections.update(|file| {
                    downloads::apply_downloaded_maps(
                        file,
                        &selected,
                        &extracted.downloaded,
                        &extracted.legacy_maps,
                        false,
                    );
                    Ok(selected_stable_db(file, &folder_ids))
                })?
            };

        write_lazer_import_files(&db, staging.path())?;
        let missing_maps = checksums
            .iter()
            .filter(|checksum| {
                let checksum = checksum.to_ascii_lowercase();
                !local_checksums.contains(&checksum)
                    && !extracted.extracted_checksums.contains(&checksum)
            })
            .count();
        Ok(LazerExportResult {
            written_folders: db.folders.len(),
            skipped_entries,
            copied_sets: copied_sets + extracted.extracted_sets,
            missing_maps,
            download_failures,
            archive_failures: extracted.failures,
            directory: staging.keep().to_string_lossy().into_owned(),
        })
    })
    .await?
}

pub(super) fn create_export_directory(root: &Path) -> CommandResult<TempDir> {
    fs::create_dir_all(root)?;
    Ok(Builder::new()
        .prefix("OPP-lazer-import-")
        .tempdir_in(root)?)
}

/// Copy sets from either client. The MD5s in the bundle come from the copied bytes.
pub(crate) fn copy_local_beatmaps(
    local_analysis: &LocalAnalysisService,
    songs_root: &Path,
    requested: &BTreeSet<String>,
) -> (usize, BTreeSet<String>) {
    let span = global().map(|logger| logger.operation("collections", "copy_lazer_export_beatmaps"));
    let mut available = BTreeSet::new();
    let mut count = 0;
    let requested = requested
        .iter()
        .map(|value| value.to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    let mut copied_directories = HashSet::new();
    for client in [LocalClient::Stable, LocalClient::Lazer] {
        let remaining = requested
            .difference(&available)
            .cloned()
            .collect::<BTreeSet<_>>();
        let matches = local_analysis
            .find_beatmaps_by_md5(client, &remaining)
            .unwrap_or_default();
        for (checksum, map) in matches {
            if available.contains(&checksum) {
                continue;
            }
            let copy = (|| {
                let file = local_analysis.beatmap_file_path(client, &map.resource.resource_id)?;
                let directory = Path::new(&file).parent().ok_or_else(|| {
                    CommandError::new("LOCAL_RESOURCE_NOT_FOUND", "谱面集目录不可用")
                })?;
                if !copied_directories.insert(directory.to_path_buf()) {
                    return Ok(None);
                }
                let destination = Builder::new().prefix("opp-set-").tempdir_in(songs_root)?;
                if destination
                    .path()
                    .canonicalize()?
                    .starts_with(directory.canonicalize()?)
                {
                    return Err(CommandError::new(
                        "INVALID_DIRECTORY",
                        "不能将谱面集复制到它自身的子目录",
                    ));
                }
                copy_directory(directory, destination.path())?;
                let hashes = walkdir::WalkDir::new(destination.path())
                    .into_iter()
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_type().is_file())
                    .filter(|entry| {
                        entry
                            .path()
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("osu"))
                    })
                    .map(|entry| {
                        let mut hash = Md5::new();
                        std::io::copy(&mut fs::File::open(entry.path())?, &mut hash)?;
                        Ok::<_, std::io::Error>(format!("{:x}", hash.finalize()))
                    })
                    .collect::<Result<BTreeSet<_>, _>>()?;
                if requested.intersection(&hashes).next().is_none() {
                    return Ok(None);
                }
                let _ = destination.keep();
                Ok::<_, CommandError>(Some(hashes))
            })();
            match copy {
                Ok(Some(hashes)) => {
                    count += 1;
                    available.extend(hashes);
                }
                Ok(None) => {}
                Err(error) => {
                    if let Some(span) = &span {
                        span.warn(error.message, Some(serde_json::json!({ "md5": checksum })));
                    }
                }
            }
        }
    }
    if let Some(mut span) = span {
        span.finish_ok(Some(serde_json::json!({ "copied_sets": count })));
    }
    (count, available)
}
