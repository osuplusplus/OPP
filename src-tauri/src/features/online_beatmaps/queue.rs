//! Application-session queue for confirmed, user-initiated beatmap downloads.
use super::{
    batch::{self, BatchTelemetry},
    download::adapters,
    models::{
        BeatmapDownloadItem, BeatmapDownloadProgress, BeatmapDownloadRequest, BeatmapDownloadResult,
    },
    tools::{MAX_BATCH_ITEMS, prepare_destination},
};
use crate::{
    domain::Ruleset,
    error::{CommandError, CommandResult},
    features::{collections, game_session, local_analysis::LocalClient},
    infrastructure::{
        logging::{finish_span, global},
        platform,
        tasks::blocking_io,
    },
    state::AppState,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};

const MAX_COLLECTION_BATCH_SELECTION: usize = 2_000;

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DownloadTarget {
    Beatmapsets {
        items: Vec<BeatmapDownloadItem>,
        client: Option<LocalClient>,
    },
    Collection {
        folder_ids: Vec<String>,
        write_back: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beatmapset_ids: Option<Vec<u64>>,
        /// 可选的导入/补齐模式筛选；缺省或全选 4 模式时不过滤。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rulesets: Option<Vec<Ruleset>>,
        /// 解压进 `Songs/` 后是否自动清理临时 `.osz` 曲包（并在未指定目录时改用 `.opp-stable-cache`）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delete_archives: Option<bool>,
        /// 当本次确有新曲包解压进 `Songs/` 时，备份移走 `osu!.db` 以触发全量入库。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rebuild_osu_db: Option<bool>,
        /// 写回 `collection.db` 后自动启动 osu!stable 客户端。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_stable: Option<bool>,
    },
}

#[derive(Clone, Deserialize, Serialize)]
pub struct DownloadJobRequest {
    title: String,
    destination: String,
    provider: String,
    include_video: bool,
    overwrite: bool,
    target: DownloadTarget,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum JobPhase {
    Queued,
    Checking,
    Downloading,
    Installing,
    Writing,
    Completed,
    Failed,
    Cancelled,
}

impl JobPhase {
    fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Serialize)]
pub struct DownloadJob {
    id: u64,
    sequence: u64,
    title: String,
    phase: JobPhase,
    cancelling: bool,
    destination: String,
    provider: String,
    client: Option<LocalClient>,
    collection: bool,
    remaining_items: usize,
    progress: BeatmapDownloadProgress,
    rate: Option<f64>,
    message: Option<String>,
    result: Option<BeatmapDownloadResult>,
    imported: usize,
    import_errors: Vec<String>,
    written_folders: Option<usize>,
    write_deferred: bool,
    error: Option<CommandError>,
}

struct Job {
    request: DownloadJobRequest,
    snapshot: DownloadJob,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    pending: VecDeque<u64>,
    running: bool,
}

#[derive(Default)]
pub(crate) struct DownloadQueue(Mutex<Queue>);

impl DownloadQueue {
    fn lock(&self) -> CommandResult<MutexGuard<'_, Queue>> {
        self.0
            .lock()
            .map_err(|_| CommandError::new("STATE_ERROR", "下载队列状态不可用"))
    }

    pub(crate) fn has_work(&self) -> bool {
        self.lock().is_ok_and(|queue| queue.running)
    }
}

impl Queue {
    fn job(&mut self, id: u64) -> Option<&mut Job> {
        self.jobs.get_mut(usize::try_from(id.checked_sub(1)?).ok()?)
    }

    fn push(
        &mut self,
        request: DownloadJobRequest,
        total: usize,
        client: Option<LocalClient>,
        collection: bool,
    ) -> &mut Job {
        let id = self.jobs.len() as u64 + 1;
        let snapshot = DownloadJob {
            id,
            sequence: 0,
            title: request.title.clone(),
            phase: JobPhase::Queued,
            cancelling: false,
            destination: request.destination.clone(),
            provider: request.provider.clone(),
            client,
            collection,
            remaining_items: 0,
            progress: BeatmapDownloadProgress {
                total,
                ..Default::default()
            },
            rate: None,
            message: None,
            result: None,
            imported: 0,
            import_errors: vec![],
            written_folders: None,
            write_deferred: false,
            error: None,
        };
        self.jobs.push(Job {
            request,
            snapshot,
            cancel: Arc::default(),
        });
        self.pending.push_back(id);
        self.jobs.last_mut().expect("download just added")
    }

    fn take_next(&mut self) -> Option<&mut Job> {
        let id = self.pending.pop_front();
        if id.is_none() {
            self.running = false;
        }
        let job = self.job(id?)?;
        job.snapshot.phase = JobPhase::Checking;
        Some(job)
    }

    fn cancel(&mut self, id: u64) -> CommandResult<bool> {
        let job = self.job(id).ok_or_else(job_missing)?;
        if job.snapshot.phase.terminal() || job.snapshot.phase == JobPhase::Writing {
            return Ok(false);
        }
        job.cancel.store(true, Ordering::Relaxed);
        job.snapshot.rate = None;
        if job.snapshot.phase == JobPhase::Queued {
            job.snapshot.phase = JobPhase::Cancelled;
            self.pending.retain(|pending| *pending != id);
        } else {
            job.snapshot.cancelling = true;
        }
        Ok(true)
    }
}

fn publish(app: &AppHandle, job: &mut DownloadJob) {
    job.sequence += 1;
    let _ = app.emit("beatmap-download-job", &*job);
}

fn update(app: &AppHandle, id: u64, change: impl FnOnce(&mut DownloadJob)) {
    let state = app.state::<AppState>();
    if let Ok(mut queue) = state.download_queue.lock()
        && let Some(job) = queue.job(id)
    {
        change(&mut job.snapshot);
        publish(app, &mut job.snapshot);
    }
}

fn set_phase(app: &AppHandle, id: u64, phase: JobPhase, message: Option<String>) {
    update(app, id, |job| {
        job.phase = phase;
        job.message = message;
        job.rate = None;
        job.progress.current_title = None;
        job.progress.current_beatmapset_id = None;
        job.progress.downloaded_bytes = 0;
        job.progress.total_bytes = None;
    });
}

fn enqueue(app: &AppHandle, mut request: DownloadJobRequest) -> CommandResult<DownloadJob> {
    adapters(&request.provider)?;
    let (total, client, collection) = match &mut request.target {
        DownloadTarget::Beatmapsets { items, client } => {
            let mut ids = HashSet::new();
            items.retain(|item| item.beatmapset_id > 0 && ids.insert(item.beatmapset_id));
            if items.is_empty() {
                return Err(CommandError::new(
                    "EMPTY_DOWNLOAD_QUEUE",
                    "没有可下载的谱面",
                ));
            }
            (items.len(), *client, false)
        }
        DownloadTarget::Collection {
            folder_ids,
            limit,
            beatmapset_ids,
            ..
        } => {
            if limit.is_some_and(|limit| !(1..=MAX_COLLECTION_BATCH_SELECTION).contains(&limit)) {
                return Err(CommandError::new(
                    "INVALID_COLLECTION_DOWNLOAD_LIMIT",
                    format!(
                        "单次选择的补齐数量须在 1 到 {MAX_COLLECTION_BATCH_SELECTION} 之间，也可选择全部"
                    ),
                ));
            }
            if beatmapset_ids
                .as_ref()
                .is_some_and(|ids| ids.len() > MAX_COLLECTION_BATCH_SELECTION)
            {
                return Err(CommandError::new(
                    "INVALID_COLLECTION_DOWNLOAD_LIMIT",
                    "重试清单超出可选数量",
                ));
            }
            let mut ids = HashSet::new();
            folder_ids.retain(|id| !id.trim().is_empty() && ids.insert(id.clone()));
            (0, Some(LocalClient::Stable), true)
        }
    };
    let state = app.state::<AppState>();
    let (start, snapshot) = {
        let mut queue = state.download_queue.lock()?;
        let start = !queue.running;
        queue.running = true;
        let job = queue.push(request, total, client, collection);
        publish(app, &mut job.snapshot);
        let snapshot = job.snapshot.clone();
        (start, snapshot)
    };
    if start {
        tauri::async_runtime::spawn(run_queue(app.clone()));
    }
    Ok(snapshot)
}

#[tauri::command]
pub fn submit_beatmap_download(
    app: AppHandle,
    request: DownloadJobRequest,
) -> CommandResult<DownloadJob> {
    let span = global().map(|logger| logger.operation("beatmap_download", "submit"));
    finish_span(span, enqueue(&app, request))
}

#[tauri::command]
pub fn beatmap_download_jobs(state: State<'_, AppState>) -> CommandResult<Vec<DownloadJob>> {
    let span = global().map(|logger| logger.operation("beatmap_download", "list"));
    let result = state
        .download_queue
        .lock()
        .map(|queue| queue.jobs.iter().map(|job| job.snapshot.clone()).collect());
    finish_span(span, result)
}

#[tauri::command]
pub fn beatmap_download_default_directory() -> Option<String> {
    let span = global().map(|logger| logger.operation("beatmap_download", "default_directory"));
    finish_span(
        span,
        Ok(platform::default_download_dir().map(|path| path.to_string_lossy().into_owned())),
    )
    .ok()
    .flatten()
}

#[tauri::command]
pub fn cancel_beatmap_download_job(app: AppHandle, id: u64) -> CommandResult<()> {
    let span = global().map(|logger| logger.operation("beatmap_download", "cancel"));
    let result = (|| {
        let state = app.state::<AppState>();
        let mut queue = state.download_queue.lock()?;
        if queue.cancel(id)? {
            let job = queue.job(id).ok_or_else(job_missing)?;
            publish(&app, &mut job.snapshot);
        }
        Ok(())
    })();
    finish_span(span, result)
}

fn job_missing() -> CommandError {
    CommandError::new("DOWNLOAD_JOB_NOT_FOUND", "找不到下载任务")
}

#[tauri::command]
pub fn prepare_beatmap_download_retry(
    app: AppHandle,
    id: u64,
) -> CommandResult<DownloadJobRequest> {
    let span = global().map(|logger| logger.operation("beatmap_download", "prepare_retry"));
    let result = (|| {
        let request = {
            let state = app.state::<AppState>();
            let mut queue = state.download_queue.lock()?;
            let job = queue.job(id).ok_or_else(job_missing)?;
            if !matches!(job.snapshot.phase, JobPhase::Failed | JobPhase::Cancelled) {
                return Err(CommandError::new(
                    "DOWNLOAD_RETRY_UNAVAILABLE",
                    "当前任务无法重试",
                ));
            }
            let mut request = job.request.clone();
            request.overwrite = false;
            if let DownloadTarget::Beatmapsets { items, .. } = &mut request.target
                && let Some(result) = &job.snapshot.result
            {
                let succeeded: HashSet<_> = result.succeeded_beatmapset_ids.iter().collect();
                items.retain(|item| !succeeded.contains(&item.beatmapset_id));
            }
            request
        };
        Ok(request)
    })();
    finish_span(span, result)
}

async fn run_queue(app: AppHandle) {
    let state = app.state::<AppState>();
    loop {
        let (id, request, cancel) = {
            let Ok(mut queue) = state.download_queue.lock() else {
                return;
            };
            let Some(job) = queue.take_next() else {
                return;
            };
            publish(&app, &mut job.snapshot);
            (job.snapshot.id, job.request.clone(), job.cancel.clone())
        };
        // A legacy IRC transfer that started before submission can finish normally.
        while state
            .beatmap_download
            .lock()
            .is_ok_and(|active| active.is_some())
            && !cancel.load(Ordering::Relaxed)
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let span = global().map(|logger| logger.operation("beatmap_download", format!("run:{id}")));
        let mut result = BeatmapDownloadResult::default();
        let outcome = finish_span(span, execute(&app, id, request, &cancel, &mut result).await);
        update(&app, id, |job| {
            result.cancelled = cancel.load(Ordering::Relaxed);
            job.phase = if result.cancelled {
                JobPhase::Cancelled
            } else if outcome.is_err() || result.failed > 0 || !job.import_errors.is_empty() {
                JobPhase::Failed
            } else {
                JobPhase::Completed
            };
            job.cancelling = false;
            job.rate = None;
            job.message = None;
            job.progress.total = result.total;
            job.progress.processed = result.completed + result.skipped + result.failed;
            job.progress.completed = result.completed;
            job.progress.skipped = result.skipped;
            job.progress.failed = result.failed;
            job.progress.current_title = None;
            job.progress.downloaded_bytes = 0;
            job.progress.total_bytes = None;
            job.error = outcome.err().filter(|_| !result.cancelled);
            job.result = Some(result);
        });
    }
}

async fn execute(
    app: &AppHandle,
    id: u64,
    request: DownloadJobRequest,
    cancel: &Arc<AtomicBool>,
    result: &mut BeatmapDownloadResult,
) -> CommandResult<()> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let state = app.state::<AppState>();
    let report =
        |_: &str, _: usize, _: usize, message| update(app, id, |job| job.message = Some(message));
    let DownloadJobRequest {
        target,
        destination,
        provider,
        include_video,
        overwrite,
        ..
    } = request;
    let (
        items,
        client,
        folders,
        write_back,
        scoped,
        delete_archives,
        rebuild_osu_db,
        launch_stable,
        stable_root_for_cache,
    ) = match target {
        DownloadTarget::Beatmapsets { items, client } => {
            (items, client, None, false, false, false, false, false, None)
        }
        DownloadTarget::Collection {
            folder_ids,
            write_back,
            limit,
            beatmapset_ids,
            rulesets,
            delete_archives,
            rebuild_osu_db,
            launch_stable,
        } => {
            for id in &folder_ids {
                let folder = state.collections.folder(id)?;
                if write_back && !folder.stable_sync {
                    collections::enable_collection_stable_sync(id.clone(), app.clone()).await?;
                }
            }
            let items = collections::collection_download_items(
                folder_ids.clone(),
                rulesets.as_deref(),
                &state,
                cancel,
                &report,
            )
            .await?
            .into_iter()
            .filter_map(|item| {
                let id = u64::try_from(item.beatmapset_id)
                    .ok()
                    .filter(|&id| id > 0)?;
                Some(BeatmapDownloadItem {
                    beatmapset_id: id,
                    artist: item.artist,
                    title: item.title,
                    expected_beatmap_ids: vec![],
                    allow_extra_difficulties: true,
                })
            })
            .collect::<Vec<_>>();
            let rulesets_filtered = rulesets
                .as_ref()
                .is_some_and(|list| !list.is_empty() && list.len() < 4);
            let scoped = limit.is_some() || beatmapset_ids.is_some() || rulesets_filtered;
            let (items, remaining) =
                limit_collection_items(items, limit, beatmapset_ids.as_deref());
            if limit.is_some() || beatmapset_ids.is_some() {
                let mut queue = state.download_queue.lock()?;
                let job = queue.job(id).ok_or_else(job_missing)?;
                if let DownloadTarget::Collection {
                    beatmapset_ids: scope,
                    ..
                } = &mut job.request.target
                    && scope.is_none()
                {
                    *scope = Some(items.iter().map(|item| item.beatmapset_id).collect());
                }
                job.snapshot.remaining_items = remaining;
                publish(app, &mut job.snapshot);
            }
            let mut stable_root_for_cache = None;
            if !items.is_empty() {
                let stable = state.local_analysis.source_status(LocalClient::Stable)?;
                if !stable.valid || stable.install_root.is_none() {
                    return Err(CommandError::new(
                        "COLLECTION_SOURCE_UNAVAILABLE",
                        "请在设置中配置有效的 osu!stable 目录后重试",
                    ));
                }
                stable_root_for_cache = stable.install_root.map(PathBuf::from);
            }
            (
                items,
                Some(LocalClient::Stable),
                Some(folder_ids),
                write_back,
                scoped,
                delete_archives.unwrap_or(false),
                rebuild_osu_db.unwrap_or(false),
                launch_stable.unwrap_or(false),
                stable_root_for_cache,
            )
        }
    };
    let mut total_extracted_sets = 0usize;
    result.total = items.len();
    if !items.is_empty() && !cancel.load(Ordering::Relaxed) {
        let destination: PathBuf = if destination.trim().is_empty() {
            if delete_archives && let Some(root) = stable_root_for_cache.as_ref() {
                root.join(".opp-stable-cache")
            } else {
                platform::default_download_dir()
                    .ok_or_else(|| CommandError::new("INVALID_DESTINATION", "请选择下载目录"))?
            }
        } else {
            destination.into()
        };
        let path = blocking_io("beatmap_download_destination", move || {
            prepare_destination(&destination.to_string_lossy())
        })
        .await??;
        result.destination = path.to_string_lossy().into_owned();
        update(app, id, |job| {
            job.destination.clone_from(&result.destination);
            job.progress.total = result.total;
        });
        let batch_request = BeatmapDownloadRequest {
            destination: result.destination.clone(),
            provider,
            overwrite,
            include_video,
            items: vec![],
            open_after_download: Some(false),
        };
        let mut unresolved_entries = 0;
        for chunk in items.chunks(MAX_BATCH_ITEMS) {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let batch = transfer(
                app,
                id,
                &state,
                chunk,
                &batch_request,
                &path,
                cancel,
                result,
            )
            .await;
            result.completed += batch.completed;
            result.skipped += batch.skipped;
            result.failed += batch.failed;
            result.failures.extend(batch.failures);
            result
                .succeeded_beatmapset_ids
                .extend(batch.succeeded_beatmapset_ids);
            result
                .completed_paths
                .extend(batch.completed_paths.iter().cloned());
            if batch.cancelled || cancel.load(Ordering::Relaxed) || batch.completed_paths.is_empty()
            {
                continue;
            }
            if let Some(folders) = &folders {
                set_phase(
                    app,
                    id,
                    JobPhase::Installing,
                    Some("正在解压曲包并回填收藏夹".into()),
                );
                let handle = app.clone();
                let folders = folders.clone();
                let cancel = cancel.clone();
                let installed = blocking_io("install_collection_downloads", move || {
                    let state = handle.state::<AppState>();
                    let report = |_: &str, _: usize, _: usize, message| {
                        update(&handle, id, |job| job.message = Some(message))
                    };
                    collections::install_job_downloads(
                        folders,
                        batch.completed_paths,
                        delete_archives,
                        &state,
                        &cancel,
                        &report,
                    )
                })
                .await??;
                total_extracted_sets += installed.extracted_sets;
                unresolved_entries = installed.unresolved_entries;
                update(app, id, |job| job.imported += installed.installed_sets);
            } else if let Some(client) = client {
                set_phase(app, id, JobPhase::Installing, Some("正在导入曲包".into()));
                let outcome = game_session::open_download_archives(
                    client,
                    batch.completed_paths,
                    app.clone(),
                    cancel.clone(),
                )
                .await?;
                update(app, id, |job| {
                    job.imported += outcome.opened;
                    job.import_errors.extend(outcome.failures);
                });
            }
        }
        if result.failed == 0 && !cancel.load(Ordering::Relaxed) {
            if let Some(folders) = folders.as_ref().filter(|_| scoped) {
                let ids: HashSet<_> = items.iter().map(|item| item.beatmapset_id).collect();
                unresolved_entries = 0;
                for folder in folders {
                    unresolved_entries += state
                        .collections
                        .folder(folder)?
                        .entries
                        .iter()
                        .filter(|entry| {
                            !entry.resolved
                                && entry
                                    .beatmapset_id
                                    .is_some_and(|id| ids.contains(&(id as u64)))
                        })
                        .count();
                }
            }
            if unresolved_entries > 0 {
                update(app, id, |job| {
                    job.import_errors
                        .push(format!("仍有 {unresolved_entries} 个收藏条目未能解析"))
                });
            }
        }
    }
    if write_back && begin_write(app, id, cancel) {
        let should_rebuild = rebuild_osu_db && total_extracted_sets > 0;
        let mut outcome = write_stable(app, should_rebuild, launch_stable).await;
        if outcome
            .as_ref()
            .is_err_and(|error| error.code == "COLLECTION_CONFLICT")
        {
            collections::refresh_impl(LocalClient::Stable, &state).await?;
            outcome = write_stable(app, should_rebuild, launch_stable).await;
        }
        match outcome {
            Ok(written) => {
                complete_deferred_writes(app, written.written_folders);
                update(app, id, |job| {
                    job.written_folders = Some(written.written_folders)
                });
            }
            Err(error) if error.code == "GAME_RUNNING" => {
                update(app, id, |job| job.write_deferred = true)
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn limit_collection_items(
    mut items: Vec<BeatmapDownloadItem>,
    limit: Option<usize>,
    beatmapset_ids: Option<&[u64]>,
) -> (Vec<BeatmapDownloadItem>, usize) {
    if let Some(ids) = beatmapset_ids {
        let ids: HashSet<_> = ids.iter().copied().collect();
        items.retain(|item| ids.contains(&item.beatmapset_id));
    }
    let take = limit.unwrap_or(items.len());
    let remaining = items.len().saturating_sub(take);
    items.truncate(take);
    (items, remaining)
}

fn begin_write(app: &AppHandle, id: u64, cancel: &AtomicBool) -> bool {
    let mut ready = false;
    update(app, id, |job| {
        if !cancel.load(Ordering::Relaxed) {
            job.phase = JobPhase::Writing;
            job.rate = None;
            job.message = Some("正在写回 Stable 收藏夹".into());
            ready = true;
        }
    });
    ready
}

pub(crate) fn complete_deferred_writes(app: &AppHandle, written: usize) {
    let state = app.state::<AppState>();
    if let Ok(mut queue) = state.download_queue.lock() {
        for job in &mut queue.jobs {
            if job.snapshot.write_deferred {
                job.snapshot.write_deferred = false;
                job.snapshot.written_folders = Some(written);
                publish(app, &mut job.snapshot);
            }
        }
    }
}

async fn write_stable(
    app: &AppHandle,
    rebuild_osu_db: bool,
    launch_stable: bool,
) -> CommandResult<collections::CollectionWriteResult> {
    let handle = app.clone();
    blocking_io("write_collection_downloads", move || {
        collections::write_stable_for_download(&handle.state(), rebuild_osu_db, launch_stable)
    })
    .await?
}

#[allow(clippy::too_many_arguments)]
async fn transfer(
    app: &AppHandle,
    id: u64,
    state: &AppState,
    items: &[BeatmapDownloadItem],
    request: &BeatmapDownloadRequest,
    path: &std::path::Path,
    cancel: &AtomicBool,
    previous: &BeatmapDownloadResult,
) -> BeatmapDownloadResult {
    set_phase(app, id, JobPhase::Downloading, None);
    let received = AtomicU64::new(0);
    let cooling_down = AtomicBool::new(false);
    let progress = |mut progress: BeatmapDownloadProgress| {
        progress.total = previous.total;
        progress.processed += previous.completed + previous.skipped + previous.failed;
        progress.completed += previous.completed;
        progress.skipped += previous.skipped;
        progress.failed += previous.failed;
        let resumed = progress.downloaded_bytes > 0 && cooling_down.swap(false, Ordering::Relaxed);
        update(app, id, |job| {
            if resumed {
                job.message = None;
            }
            if progress.current_beatmapset_id == job.progress.current_beatmapset_id
                || job.progress.phase != "downloading"
                || job.progress.current_beatmapset_id.is_none()
            {
                job.progress = progress;
            } else {
                job.progress.processed = progress.processed;
                job.progress.completed = progress.completed;
                job.progress.skipped = progress.skipped;
                job.progress.failed = progress.failed;
            }
        });
    };
    let cooldown = |message: &str| {
        cooling_down.store(true, Ordering::Relaxed);
        update(app, id, |job| {
            job.rate = None;
            job.message = Some(message.to_owned());
        });
    };
    let telemetry = BatchTelemetry {
        progress: &progress,
        received: &received,
        on_cooldown: &cooldown,
    };
    let run = batch::run(state, items, request, path, cancel, &telemetry);
    tokio::pin!(run);
    let period = Duration::from_millis(500);
    let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut rate_sample = RateSample {
        at: Instant::now(),
        bytes: 0,
    };
    loop {
        tokio::select! {
            result = &mut run => return result,
            _ = timer.tick() => {
                let rate = rate_sample.take(Instant::now(), received.load(Ordering::Relaxed));
                let active = !cancel.load(Ordering::Relaxed) && !cooling_down.load(Ordering::Relaxed);
                update(app, id, |job| job.rate = rate.filter(|_| active));
            }
        }
    }
}

struct RateSample {
    at: Instant,
    bytes: u64,
}

impl RateSample {
    fn take(&mut self, now: Instant, bytes: u64) -> Option<f64> {
        let elapsed = now.duration_since(self.at).as_secs_f64();
        let received = bytes.saturating_sub(self.bytes);
        *self = Self { at: now, bytes };
        (received > 0 && elapsed > 0.0).then(|| received as f64 / elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_preserves_fifo_order_and_does_not_cancel_the_next_job() {
        let mut queue = Queue {
            running: true,
            ..Default::default()
        };
        for title in ["First", "Second", "Third"] {
            queue.push(
                DownloadJobRequest {
                    title: title.into(),
                    destination: String::new(),
                    provider: "sayobot".into(),
                    include_video: true,
                    overwrite: false,
                    target: DownloadTarget::Collection {
                        folder_ids: vec!["folder".into()],
                        write_back: true,
                        limit: None,
                        beatmapset_ids: None,
                        rulesets: None,
                        delete_archives: None,
                        rebuild_osu_db: None,
                        launch_stable: None,
                    },
                },
                0,
                Some(LocalClient::Stable),
                true,
            );
        }
        let first = queue.take_next().unwrap();
        assert_eq!(first.snapshot.id, 1);
        assert!(queue.cancel(2).unwrap());
        assert!(queue.cancel(1).unwrap());
        assert!(queue.job(1).unwrap().snapshot.cancelling);
        assert!(queue.job(2).unwrap().snapshot.phase == JobPhase::Cancelled);
        let next = queue.take_next().unwrap();
        assert_eq!(next.snapshot.id, 3);
        assert!(!next.cancel.load(Ordering::Relaxed));
        assert!(queue.take_next().is_none());
        assert!(!queue.running);
    }

    #[test]
    fn collection_selection_spans_multiple_batches_and_retry_stays_within_it() {
        let make_items = |ids: std::ops::RangeInclusive<u64>| {
            ids.map(|beatmapset_id| BeatmapDownloadItem {
                beatmapset_id,
                artist: String::new(),
                title: String::new(),
                expected_beatmap_ids: vec![],
                allow_extra_difficulties: true,
            })
            .collect()
        };
        let (initial, remaining) = limit_collection_items(make_items(1..=2_100), Some(2_000), None);
        assert_eq!(initial.chunks(MAX_BATCH_ITEMS).count(), 4);
        assert_eq!(remaining, 100);
        let scope: Vec<_> = initial.iter().map(|item| item.beatmapset_id).collect();
        let (retry, remaining) =
            limit_collection_items(make_items(1_900..=2_100), Some(2_000), Some(&scope));
        assert_eq!(retry.len(), 101);
        assert_eq!(retry.last().unwrap().beatmapset_id, 2_000);
        assert_eq!(remaining, 0);
    }

    #[test]
    fn transfer_rate_clears_on_stall_and_uses_elapsed_time_on_resume() {
        let started = Instant::now();
        let mut sample = RateSample {
            at: started,
            bytes: 0,
        };
        let after = |millis| started + Duration::from_millis(millis);
        assert_eq!(sample.take(after(500), 2_048), Some(4_096.0));
        assert_eq!(sample.take(after(1_000), 2_048), None);
        assert_eq!(sample.take(after(1_750), 3_584), Some(2_048.0));
        assert_eq!(sample.take(after(2_250), 3_584), None);
    }
}
