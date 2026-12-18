//! Bounded parallel downloads. Completion IDs, rather than queue positions, drive reconciliation.
use super::{
    download::{download_file_name, download_with_adapters, validate_osz},
    models::{
        BeatmapDownloadFailure, BeatmapDownloadItem, BeatmapDownloadProgress,
        BeatmapDownloadRequest, BeatmapDownloadResult, DownloadProgressCounts,
    },
    tools::{find_existing_beatmapset, progress_for_item},
};
use crate::{
    error::{CommandError, CommandResult},
    infrastructure::logging::{finish_span, global},
    state::AppState,
};
use futures_util::{Stream, StreamExt, stream};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

// 同时最多 2 个下载，控制对镜像的并发压力；进度文案中的“最多同时 2 个”与此对应。
const DOWNLOAD_CONCURRENCY: usize = 2;
// 失败项自动重试：镜像的瞬时限流与网络抖动通常在短冷却后自行恢复，
// 整批跑完后把失败项再重试两轮，免去用户“第二轮手动重下才齐”的操作。
const RETRY_ROUNDS: usize = 2;
const RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// 用 `buffer_unordered` 将任务流的并发限制在 `DOWNLOAD_CONCURRENCY`。
fn concurrent_jobs<I, F>(jobs: I) -> impl Stream<Item = F::Output>
where
    I: IntoIterator<Item = F>,
    F: std::future::Future,
{
    stream::iter(jobs).buffer_unordered(DOWNLOAD_CONCURRENCY)
}

pub(super) struct BatchTelemetry<'a> {
    pub progress: &'a (dyn Fn(BeatmapDownloadProgress) + Sync),
    pub received: &'a AtomicU64,
    pub on_cooldown: &'a (dyn Fn(&str) + Sync),
}

/// 执行整个批量下载：结果按完成顺序（而非提交顺序）回收。
/// 因取消而失败的项目不计入失败也不计入成功，仅由最终 `cancelled` 标志表达。
/// 失败项在短暂冷却后自动重试 `RETRY_ROUNDS` 轮，结果只保留最终失败。
pub async fn run(
    state: &AppState,
    items: &[BeatmapDownloadItem],
    request: &BeatmapDownloadRequest,
    destination: &Path,
    cancel: &AtomicBool,
    telemetry: &BatchTelemetry<'_>,
) -> BeatmapDownloadResult {
    let counts = Mutex::new(DownloadProgressCounts {
        total: items.len(),
        processed: 0,
        completed: 0,
        skipped: 0,
        failed: 0,
    });
    let mut result = BeatmapDownloadResult {
        destination: destination.to_string_lossy().into_owned(),
        total: items.len(),
        completed: 0,
        skipped: 0,
        failed: 0,
        cancelled: false,
        failures: vec![],
        completed_paths: vec![],
        succeeded_beatmapset_ids: vec![],
    };
    let mut pending: Vec<&BeatmapDownloadItem> = items.iter().collect();
    // 最近一轮的失败清单：重试成功即从中消失，只有最终轮残留的进入结果。
    let mut last_failures: Vec<BeatmapDownloadFailure> = Vec::new();
    for round in 0..=RETRY_ROUNDS {
        if round > 0 {
            if pending.is_empty() || cancel.load(Ordering::Relaxed) {
                break;
            }
            let message = format!(
                "{} 个曲包下载失败，{} 秒后自动重试（第 {round}/{RETRY_ROUNDS} 轮）",
                pending.len(),
                RETRY_COOLDOWN.as_secs()
            );
            (telemetry.progress)(progress_for_item(
                "downloading",
                counts.lock().expect("download progress lock").clone(),
                pending[0],
                Some(message.clone()),
            ));
            (telemetry.on_cooldown)(&message);
            for _ in 0..RETRY_COOLDOWN.as_millis() / 50 {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if cancel.load(Ordering::Relaxed) {
                break;
            }
        }
        // copied 让 future 只借用外层 items，跨轮重排 pending 不与借用冲突。
        let jobs: Vec<_> = pending
            .iter()
            .copied()
            .map(|item| {
                let counts = &counts;
                async move {
                    let span = global().map(|logger| {
                        logger.operation(
                            "online_beatmaps",
                            format!("download_item:{}", item.beatmapset_id),
                        )
                    });
                    let outcome =
                        download_one(state, item, request, destination, cancel, counts, telemetry)
                            .await;
                    (item, finish_span(span, outcome))
                }
            })
            .collect();
        let results = concurrent_jobs(jobs);
        futures_util::pin_mut!(results);
        let mut failed_items: Vec<(&BeatmapDownloadItem, String)> = Vec::new();
        while let Some((item, outcome)) = results.next().await {
            let (phase, message) = match outcome {
                Ok((path, skipped)) => {
                    if skipped {
                        result.skipped += 1;
                    } else {
                        result.completed += 1;
                    }
                    result.succeeded_beatmapset_ids.push(item.beatmapset_id);
                    result
                        .completed_paths
                        .push(path.to_string_lossy().into_owned());
                    (
                        if skipped { "skipped" } else { "completed" },
                        path.to_string_lossy().into_owned(),
                    )
                }
                // 取消导致的失败不进入统计；并发窗口内尚未启动的任务不会产生任何结果。
                Err(error) if error.code == "DOWNLOAD_CANCELLED" => continue,
                Err(error) => {
                    failed_items.push((item, error.message.clone()));
                    ("failed", error.message)
                }
            };
            // 本轮内失败先计入 failed 展示；进入下一轮重试时随重试结果修正。
            let round_failed = if round == RETRY_ROUNDS {
                failed_items.len()
            } else {
                0
            };
            let updated = DownloadProgressCounts {
                total: result.total,
                processed: result.completed + result.skipped + round_failed,
                completed: result.completed,
                skipped: result.skipped,
                failed: round_failed,
            };
            *counts.lock().expect("download progress lock") = updated.clone();
            (telemetry.progress)(progress_for_item(phase, updated, item, Some(message)));
        }
        last_failures = failed_items
            .iter()
            .map(|(item, message)| BeatmapDownloadFailure {
                beatmapset_id: item.beatmapset_id,
                title: item.title.clone(),
                message: message.clone(),
            })
            .collect();
        pending = failed_items.into_iter().map(|(item, _)| item).collect();
        if pending.is_empty() {
            break;
        }
    }
    result.failed = last_failures.len();
    result.failures = last_failures;
    // 结束时直接读取消标志，作为最终判定依据。
    result.cancelled = cancel.load(Ordering::Relaxed);
    result
}

#[derive(Default)]
struct WorkerBytes(u64);

impl WorkerBytes {
    fn record(&mut self, received: &AtomicU64, bytes: u64) {
        received.fetch_add(bytes.saturating_sub(self.0), Ordering::Relaxed);
        self.0 = bytes;
    }
}

fn check_cancel(cancel: &AtomicBool) -> CommandResult<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(CommandError::new("DOWNLOAD_CANCELLED", "下载已取消"))
    } else {
        Ok(())
    }
}

/// 下载单个谱面集：已存在且校验通过则跳过；已存在但过期时先备份旧包再原子替换。
async fn download_one(
    state: &AppState,
    item: &BeatmapDownloadItem,
    request: &BeatmapDownloadRequest,
    destination: &Path,
    cancel: &AtomicBool,
    counts: &Mutex<DownloadProgressCounts>,
    telemetry: &BatchTelemetry<'_>,
) -> CommandResult<(PathBuf, bool)> {
    check_cancel(cancel)?;
    // 未开启覆盖时先探测既有文件，命中且校验通过即可跳过下载。
    let existing = (!request.overwrite)
        .then(|| find_existing_beatmapset(destination, item.beatmapset_id))
        .flatten();
    // 既有文件打不开或校验不过视为过期，稍后用新包替换。
    let stale_existing = existing
        .as_ref()
        .filter(|path| {
            std::fs::File::open(path)
                .ok()
                .is_none_or(|file| validate_osz(file, item).is_err())
        })
        .cloned();
    if let Some(existing) = existing.filter(|_| stale_existing.is_none()) {
        return Ok((existing, true));
    }

    let started = Instant::now();
    // 上报时间初值回拨 1 秒，保证首个进度回调不被节流拦截。
    let mut last_emit = started - Duration::from_secs(1);
    let mut last_bytes = 0;
    let mut received = WorkerBytes::default();
    let mut speed = 0.0;
    let download = download_with_adapters(
        state,
        item,
        &request.provider,
        request.include_video,
        cancel,
        |bytes, total| {
            received.record(telemetry.received, bytes);
            let now = Instant::now();
            // 进度事件节流：非完成点最多每 100ms 上报一次。
            if bytes != 0
                && now.duration_since(last_emit) < Duration::from_millis(100)
                && total != Some(bytes)
            {
                return;
            }
            // 用指数加权平滑瞬时速度，避免进度条速度读数剧烈抖动。
            if bytes == 0 {
                speed = 0.0;
            } else {
                let instantaneous = bytes.saturating_sub(last_bytes) as f64
                    / now.duration_since(last_emit).as_secs_f64().max(0.001);
                speed = if speed == 0.0 {
                    instantaneous
                } else {
                    speed * 0.72 + instantaneous * 0.28
                };
            }
            last_emit = now;
            last_bytes = bytes;
            let mut progress = progress_for_item(
                "downloading",
                counts.lock().expect("download progress lock").clone(),
                item,
                Some("正在下载曲包（最多同时 2 个）".into()),
            );
            progress.downloaded_bytes = bytes;
            progress.total_bytes = total;
            progress.bytes_per_second = speed;
            (telemetry.progress)(progress);
        },
    )
    .await?;
    check_cancel(cancel)?;
    let target = destination.join(download_file_name(
        item,
        download.suggested_filename.as_deref(),
    ));
    // 先写临时 `.part` 文件再改名，保证目标路径上不会出现半截压缩包。
    let temporary = destination.join(format!(
        ".opp-{}-{}.part",
        item.beatmapset_id,
        Uuid::new_v4().simple()
    ));
    let write_result: std::io::Result<()> = async {
        tokio::fs::write(&temporary, download.bytes).await?;
        // Preserve the previous archive until the new validated file has been installed.
        let old = stale_existing
            .as_ref()
            .or_else(|| target.exists().then_some(&target));
        let backup = destination.join(format!(
            ".opp-{}-{}.osz.stale",
            item.beatmapset_id,
            Uuid::new_v4().simple()
        ));
        if let Some(old) = old {
            tokio::fs::rename(old, &backup).await?;
        }
        match tokio::fs::rename(&temporary, &target).await {
            Ok(()) => Ok(()),
            Err(error) => {
                if let Some(old) = old {
                    let _ = tokio::fs::rename(&backup, old).await;
                }
                Err(error)
            }
        }
    }
    .await;
    if let Some(logger) = global() {
        logger
            .operation("online_beatmaps", "save_archive")
            .fs_op("write", &target, &write_result);
    }
    if let Err(error) = write_result {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(CommandError::new(
            "DOWNLOAD_WRITE_FAILED",
            error.to_string(),
        ));
    }
    Ok((target, false))
}

// 并发上限与“慢任务不阻塞后续任务”的行为测试。
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicUsize};

    #[tokio::test]
    async fn slow_first_job_does_not_block_following_jobs_and_concurrency_is_bounded() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let jobs = (0..5).map(|id| {
            let gate = gate.clone();
            let active = &active;
            let peak = &peak;
            async move {
                let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(count, Ordering::SeqCst);
                if id == 0 {
                    gate.notified().await;
                }
                tokio::task::yield_now().await;
                active.fetch_sub(1, Ordering::SeqCst);
                id
            }
        });
        let results = concurrent_jobs(jobs);
        futures_util::pin_mut!(results);
        for id in 1..5 {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(1), results.next())
                    .await
                    .unwrap(),
                Some(id)
            );
        }
        gate.notify_one();
        assert_eq!(results.next().await, Some(0));
        assert_eq!(peak.load(Ordering::SeqCst), DOWNLOAD_CONCURRENCY);
    }
}

#[cfg(test)]
mod telemetry_tests {
    use super::*;

    #[test]
    fn transfer_bytes_include_both_workers_and_restart_at_each_mirror() {
        let received = AtomicU64::new(0);
        let mut first = WorkerBytes::default();
        let mut second = WorkerBytes::default();
        first.record(&received, 100);
        second.record(&received, 300);
        first.record(&received, 150);
        first.record(&received, 0);
        first.record(&received, 50);
        second.record(&received, 300);
        assert_eq!(received.load(Ordering::Relaxed), 500);
    }
}
