use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::cache::now_ms;
use crate::models::{EngineEvent, TaskSnapshot, TaskState};

#[derive(Clone, Default)]
pub struct PauseController {
    paused: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl PauseController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Blocks while paused; returns `false` if cancelled while waiting or before resuming.
    pub async fn wait_if_paused(&self, cancel: &CancellationToken) -> bool {
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            if !self.is_paused() {
                return true;
            }
            let notified = self.notify.notified();
            if !self.is_paused() {
                return !cancel.is_cancelled();
            }
            tokio::select! {
                _ = notified => {}
                _ = cancel.cancelled() => return false,
            }
        }
    }
}

/// Throttles high-frequency progress callbacks so fast downloads never overwhelm the desktop UI.
pub struct EventThrottle {
    min_interval: Duration,
    last_emit: Option<Instant>,
    last_percent: f32,
}

impl EventThrottle {
    pub fn new(min_interval_ms: u64) -> Self {
        Self {
            min_interval: Duration::from_millis(min_interval_ms),
            last_emit: None,
            last_percent: -10.0,
        }
    }

    pub fn should_emit(&mut self, percent: f32, force: bool) -> bool {
        if force || percent >= 100.0 || self.last_emit.is_none() {
            self.last_emit = Some(Instant::now());
            self.last_percent = percent;
            return true;
        }
        let elapsed = self.last_emit.map(|t| t.elapsed()).unwrap_or_default();
        if elapsed >= self.min_interval || (percent - self.last_percent).abs() >= 1.0 {
            self.last_emit = Some(Instant::now());
            self.last_percent = percent;
            return true;
        }
        false
    }
}

struct ManagedTask {
    snapshot: TaskSnapshot,
    cancel: CancellationToken,
    pause: PauseController,
}

#[derive(Clone)]
pub struct TaskManager {
    inner: Arc<Mutex<HashMap<String, ManagedTask>>>,
    semaphore: Arc<Semaphore>,
    seq: Arc<AtomicU64>,
    emitter: Arc<dyn Fn(EngineEvent) + Send + Sync>,
}

impl TaskManager {
    pub fn new(
        max_concurrent_tasks: usize,
        emitter: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HashMap::new())),
            semaphore: Arc::new(Semaphore::new(max_concurrent_tasks.max(1))),
            seq: Arc::new(AtomicU64::new(0)),
            emitter,
        }
    }

    pub fn emit(&self, event: EngineEvent) {
        (self.emitter)(event);
    }

    pub fn allocate_task(
        &self,
        prefix: &str,
        label: impl Into<String>,
        source_id: impl Into<String>,
        book_id: impl Into<String>,
    ) -> (String, CancellationToken, PauseController) {
        let id_num = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let task_id = format!("{prefix}-{id_num}");
        let cancel = CancellationToken::new();
        let pause = PauseController::new();
        let now = now_ms();
        let snap = TaskSnapshot {
            task_id: task_id.clone(),
            label: label.into(),
            source_id: source_id.into(),
            book_id: book_id.into(),
            state: TaskState::Queued,
            stage: "queued".to_string(),
            current: 0,
            total: 0,
            percent: 0.0,
            message: "排队中".to_string(),
            output_path: None,
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        if let Ok(mut guard) = self.inner.lock() {
            guard.insert(
                task_id.clone(),
                ManagedTask {
                    snapshot: snap,
                    cancel: cancel.clone(),
                    pause: pause.clone(),
                },
            );
        }
        (task_id, cancel, pause)
    }

    pub fn semaphore(&self) -> Arc<Semaphore> {
        Arc::clone(&self.semaphore)
    }

    pub fn mark_running(&self, task_id: &str, total_steps: u64) {
        let label = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            let Some(task) = guard.get_mut(task_id) else {
                return;
            };
            task.snapshot.state = TaskState::Running;
            task.snapshot.stage = "running".to_string();
            task.snapshot.total = total_steps;
            task.snapshot.updated_at_ms = now_ms();
            task.snapshot.label.clone()
        };
        self.emit(EngineEvent::TaskStarted {
            task_id: task_id.to_string(),
            label,
            total_steps,
        });
    }

    pub fn update_progress(
        &self,
        task_id: &str,
        stage: &str,
        current: u64,
        total: u64,
        percent: f32,
        message: &str,
    ) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(task) = guard.get_mut(task_id)
        {
            task.snapshot.stage = stage.to_string();
            task.snapshot.current = current;
            task.snapshot.total = total;
            task.snapshot.percent = percent;
            task.snapshot.message = message.to_string();
            task.snapshot.updated_at_ms = now_ms();
        }
        self.emit(EngineEvent::TaskProgress {
            task_id: task_id.to_string(),
            stage: stage.to_string(),
            current,
            total,
            percent,
            message: message.to_string(),
        });
    }

    pub fn mark_completed(&self, task_id: &str, summary: &str, output_path: Option<String>) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(task) = guard.get_mut(task_id)
        {
            task.snapshot.state = TaskState::Completed;
            task.snapshot.percent = 100.0;
            task.snapshot.message = summary.to_string();
            task.snapshot.output_path = output_path.clone();
            task.snapshot.updated_at_ms = now_ms();
        }
        self.emit(EngineEvent::TaskCompleted {
            task_id: task_id.to_string(),
            summary: summary.to_string(),
            output_path,
        });
    }

    pub fn mark_cancelled(&self, task_id: &str, reason: &str) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(task) = guard.get_mut(task_id)
        {
            task.snapshot.state = TaskState::Cancelled;
            task.snapshot.message = reason.to_string();
            task.snapshot.updated_at_ms = now_ms();
        }
        self.emit(EngineEvent::TaskCancelled {
            task_id: task_id.to_string(),
            reason: reason.to_string(),
        });
    }

    pub fn mark_failed(&self, task_id: &str, error: &str) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(task) = guard.get_mut(task_id)
        {
            task.snapshot.state = TaskState::Failed;
            task.snapshot.error = Some(error.to_string());
            task.snapshot.message = error.to_string();
            task.snapshot.updated_at_ms = now_ms();
        }
        self.emit(EngineEvent::TaskFailed {
            task_id: task_id.to_string(),
            error: error.to_string(),
        });
    }

    pub fn cancel(&self, task_id: &str) -> bool {
        let Ok(guard) = self.inner.lock() else {
            return false;
        };
        if let Some(task) = guard.get(task_id) {
            task.cancel.cancel();
            return true;
        }
        false
    }

    pub fn pause(&self, task_id: &str) -> bool {
        let found = {
            let Ok(mut guard) = self.inner.lock() else {
                return false;
            };
            if let Some(task) = guard.get_mut(task_id) {
                task.pause.pause();
                if task.snapshot.state == TaskState::Running {
                    task.snapshot.state = TaskState::Paused;
                    task.snapshot.updated_at_ms = now_ms();
                }
                true
            } else {
                false
            }
        };
        if found {
            self.emit(EngineEvent::TaskPaused {
                task_id: task_id.to_string(),
            });
        }
        found
    }

    pub fn resume(&self, task_id: &str) -> bool {
        let found = {
            let Ok(mut guard) = self.inner.lock() else {
                return false;
            };
            if let Some(task) = guard.get_mut(task_id) {
                task.pause.resume();
                if task.snapshot.state == TaskState::Paused {
                    task.snapshot.state = TaskState::Running;
                    task.snapshot.updated_at_ms = now_ms();
                }
                true
            } else {
                false
            }
        };
        if found {
            self.emit(EngineEvent::TaskResumed {
                task_id: task_id.to_string(),
            });
        }
        found
    }

    pub fn cancel_all(&self) {
        if let Ok(guard) = self.inner.lock() {
            for task in guard.values() {
                task.cancel.cancel();
            }
        }
    }

    pub fn list(&self) -> Vec<TaskSnapshot> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        let mut items: Vec<TaskSnapshot> = guard.values().map(|t| t.snapshot.clone()).collect();
        items.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pause_and_resume_unblocks_waiting_task() {
        let pause = PauseController::new();
        let cancel = CancellationToken::new();
        pause.pause();
        assert!(pause.is_paused());

        let pause_clone = pause.clone();
        let cancel_clone = cancel.clone();
        let handle = tokio::spawn(async move { pause_clone.wait_if_paused(&cancel_clone).await });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!handle.is_finished());
        pause.resume();
        assert!(handle.await.unwrap());
    }

    #[test]
    fn throttle_limits_rapid_updates_and_forces_completion() {
        let mut t = EventThrottle::new(100);
        assert!(t.should_emit(0.0, false));
        assert!(!t.should_emit(0.2, false));
        assert!(t.should_emit(2.0, false));
        assert!(t.should_emit(100.0, false));
    }
}
