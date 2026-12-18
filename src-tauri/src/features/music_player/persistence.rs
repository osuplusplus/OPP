//! Coalesces snapshots while the disk writer is busy, keeping I/O off the playback worker.
use super::{
    models::{PlayerState, Track},
    service::write_json,
};
use std::{
    path::Path,
    sync::{Condvar, Mutex},
};

#[derive(Default)]
struct Pending {
    state: Option<PlayerState>,
    queue: Option<Vec<Track>>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct SaveQueue {
    pending: Mutex<Pending>,
    ready: Condvar,
}

impl SaveQueue {
    pub(super) fn submit(&self, state: PlayerState, queue: Option<Vec<Track>>) {
        let mut pending = self.pending.lock().unwrap();
        if pending.closed {
            return;
        }
        pending.state = Some(state);
        if let Some(queue) = queue {
            pending.queue = Some(queue);
        }
        self.ready.notify_one();
    }

    pub(super) fn close(&self, final_state: PlayerState) {
        let mut pending = self.pending.lock().unwrap();
        pending.state = Some(final_state);
        pending.closed = true;
        self.ready.notify_one();
    }

    pub(super) fn write(&self, directory: &Path) {
        self.drain(|state, queue| {
            if let Some(queue) = queue
                && let Err(error) = write_json(&directory.join("queue.json"), &queue)
            {
                crate::log_warn!("music_player", "保存播放队列失败：{}", error.message);
            }
            if let Err(error) = write_json(&directory.join("state.json"), &state) {
                crate::log_warn!("music_player", "保存播放状态失败：{}", error.message);
            }
        });
    }

    fn drain(&self, mut write: impl FnMut(PlayerState, Option<Vec<Track>>)) {
        loop {
            let (state, queue) = {
                let guard = self.pending.lock().unwrap();
                let mut pending = self
                    .ready
                    .wait_while(guard, |pending| pending.state.is_none() && !pending.closed)
                    .unwrap();
                let Some(state) = pending.state.take() else {
                    break;
                };
                (state, pending.queue.take())
            };
            write(state, queue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn slow_save_does_not_block_control_snapshots_and_keeps_the_latest_queue() {
        let saves = SaveQueue::default();
        let (written, received) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let timeout = Duration::from_secs(5);

        thread::scope(|scope| {
            let writer = &saves;
            scope.spawn(move || {
                writer.drain(|state, queue| {
                    written
                        .send((state.version, queue.map(|items| items.len())))
                        .unwrap();
                    if state.version == 1 {
                        wait.recv_timeout(timeout).unwrap();
                    }
                });
            });

            let state = |version| PlayerState {
                version,
                ..PlayerState::default()
            };
            saves.submit(state(1), None);
            assert_eq!(received.recv_timeout(timeout).unwrap(), (1, None));

            // Clear the queue, then change playback state while the earlier write is stalled.
            saves.submit(state(2), Some(Vec::new()));
            saves.submit(state(3), None);
            saves.close(state(4));
            release.send(()).unwrap();

            assert_eq!(received.recv_timeout(timeout).unwrap(), (4, Some(0)));
        });
        assert!(received.try_recv().is_err());
    }
}
