//! Task queue manager — queue, concurrency control, cancellation and
//! WebSocket fan-out. Wire-compatible with the Python `task_manager`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, RwLock, Semaphore};

use crate::options::DownloadOptions;

const LOG_CAPACITY: usize = 2000;
const KEEP_FINISHED: usize = 50;

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn is_finished(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Progress {
    pub completed: u64,
    pub total: u64,
    pub percent: f64,
}

impl Progress {
    fn new(completed: u64, total: u64) -> Self {
        let percent = if total > 0 {
            ((completed as f64 / total as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        Self {
            completed,
            total,
            percent,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskInfo {
    pub id: String,
    pub status: TaskStatus,
    pub progress: Progress,
    pub parsing: Option<Value>,
    pub error_count: u32,
    pub message: String,
    pub logs: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub urls: Vec<String>,
    /// Raw `output_path` this task was submitted with (relative or absolute).
    pub output_path: String,
    /// Absolute output directory resolved when the task was submitted, so the
    /// "Open folder" button cannot drift if settings or CWD change later.
    pub output_dir: String,
}

struct TaskState {
    id: String,
    status: TaskStatus,
    progress: Progress,
    parsing: Option<Value>,
    error_count: u32,
    message: String,
    logs: VecDeque<String>,
    created_at: String,
    updated_at: String,
    urls: Vec<String>,
    output_path: String,
    output_dir: String,
    cancelled: Arc<AtomicBool>,
}

impl TaskState {
    fn to_info(&self, include_logs: bool) -> TaskInfo {
        TaskInfo {
            id: self.id.clone(),
            status: self.status,
            progress: self.progress,
            parsing: self.parsing.clone(),
            error_count: self.error_count,
            message: self.message.clone(),
            logs: if include_logs {
                self.logs.iter().cloned().collect()
            } else {
                Vec::new()
            },
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            urls: self.urls.clone(),
            output_path: self.output_path.clone(),
            output_dir: self.output_dir.clone(),
        }
    }
}

struct TaskHandle {
    state: Mutex<TaskState>,
    tx: broadcast::Sender<Value>,
}

impl TaskHandle {
    fn broadcast(&self, message: Value) {
        // No receivers is a normal condition (nobody is watching the task).
        let _ = self.tx.send(message);
    }

    /// Status-only snapshot. Log lines are broadcast individually by
    /// [`TaskReporter::log`], so repeating up to 2000 lines on every status
    /// transition wastes bandwidth and can desync incremental log consumers.
    fn snapshot_status(&self) -> Value {
        let st = self.state.lock().expect("task state poisoned");
        json!({
            "type": "status",
            "task_id": st.id,
            "status": st.status,
            "progress": st.progress,
            "error_count": st.error_count,
            "message": st.message,
            "parsing": st.parsing,
            "output_dir": st.output_dir,
            "updated_at": st.updated_at,
        })
    }
}

/// Reporter handed to the download engine so it can push logs and progress.
#[derive(Clone)]
pub struct TaskReporter {
    handle: Arc<TaskHandle>,
}

impl TaskReporter {
    /// Standalone reporter not attached to a task manager (tests / CLI).
    pub fn detached(id: &str) -> Self {
        let (tx, _) = broadcast::channel(16);
        let now = now_iso();
        let state = TaskState {
            id: id.to_string(),
            status: TaskStatus::Pending,
            progress: Progress::new(0, 0),
            parsing: None,
            error_count: 0,
            message: String::new(),
            logs: VecDeque::new(),
            created_at: now.clone(),
            updated_at: now,
            urls: Vec::new(),
            output_path: String::new(),
            output_dir: String::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        TaskReporter {
            handle: Arc::new(TaskHandle {
                state: Mutex::new(state),
                tx,
            }),
        }
    }

    /// Snapshot of the collected log lines.
    pub fn logs(&self) -> Vec<String> {
        self.handle
            .state
            .lock()
            .expect("task state poisoned")
            .logs
            .iter()
            .cloned()
            .collect()
    }

    pub fn task_id(&self) -> String {
        self.handle.state.lock().expect("task state poisoned").id.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.handle
            .state
            .lock()
            .expect("task state poisoned")
            .cancelled
            .load(Ordering::SeqCst)
    }

    pub fn log(&self, message: impl Into<String>) {
        let message = message.into();
        {
            let mut st = self.handle.state.lock().expect("task state poisoned");
            if st.logs.len() == LOG_CAPACITY {
                st.logs.pop_front();
            }
            st.logs.push_back(message.clone());
            st.updated_at = now_iso();
        }
        let id = self.task_id();
        self.handle.broadcast(json!({
            "type": "log",
            "task_id": id,
            "message": message,
        }));
    }

    pub fn progress(&self, completed: u64, total: u64) {
        let id = {
            let mut st = self.handle.state.lock().expect("task state poisoned");
            st.progress = Progress::new(completed, total);
            st.updated_at = now_iso();
            st.id.clone()
        };
        let p = Progress::new(completed, total);
        self.handle.broadcast(json!({
            "type": "progress",
            "task_id": id,
            "completed": p.completed,
            "total": p.total,
            "percent": p.percent,
        }));
    }

    pub fn item_progress(&self, mut info: Value) {
        let id = self.task_id();
        if let Some(obj) = info.as_object_mut() {
            obj.insert("type".into(), json!("item_progress"));
            obj.insert("task_id".into(), json!(id));
        }
        self.handle.broadcast(info);
    }

    pub fn parsing(&self, parsing: Option<Value>) {
        let id = {
            let mut st = self.handle.state.lock().expect("task state poisoned");
            st.parsing = parsing.clone();
            st.updated_at = now_iso();
            st.id.clone()
        };
        self.handle.broadcast(json!({
            "type": "parsing",
            "task_id": id,
            "parsing": parsing,
        }));
    }

    pub fn add_error(&self) {
        let mut st = self.handle.state.lock().expect("task state poisoned");
        st.error_count += 1;
    }
}

/// Download engine abstraction. The Rust port of gamdl's download pipeline
/// implements this trait; tests and early builds can plug in a stub.
#[async_trait::async_trait]
pub trait DownloadExecutor: Send + Sync + 'static {
    async fn execute(
        &self,
        options: DownloadOptions,
        reporter: TaskReporter,
    ) -> Result<(), String>;
}

/// Placeholder engine used until the native pipeline is ported.
pub struct StubExecutor;

#[async_trait::async_trait]
impl DownloadExecutor for StubExecutor {
    async fn execute(
        &self,
        options: DownloadOptions,
        reporter: TaskReporter,
    ) -> Result<(), String> {
        reporter.log(format!(
            "stub engine: received {} URL(s); native pipeline not wired yet",
            options.urls.len()
        ));
        Ok(())
    }
}

pub struct TaskManager {
    tasks: RwLock<HashMap<String, Arc<TaskHandle>>>,
    semaphore: Arc<Semaphore>,
    executor: Arc<dyn DownloadExecutor>,
}

impl TaskManager {
    pub fn new(max_concurrent: usize, executor: Arc<dyn DownloadExecutor>) -> Self {
        Self {
            tasks: RwLock::new(HashMap::new()),
            semaphore: Arc::new(Semaphore::new(max_concurrent.max(1))),
            executor,
        }
    }

    pub async fn submit(self: &Arc<Self>, options: DownloadOptions) -> Result<String, String> {
        let output_dir = options.output_root().to_string_lossy().to_string();
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_iso();
        let (tx, _rx) = broadcast::channel(256);
        let handle = Arc::new(TaskHandle {
            state: Mutex::new(TaskState {
                id: id.clone(),
                status: TaskStatus::Pending,
                progress: Progress::new(0, 0),
                parsing: None,
                error_count: 0,
                message: String::new(),
                logs: VecDeque::new(),
                created_at: now.clone(),
                updated_at: now,
                urls: options.urls.clone(),
                output_path: options.output_path.clone(),
                output_dir: output_dir.clone(),
                cancelled: Arc::new(AtomicBool::new(false)),
            }),
            tx,
        });

        {
            let mut tasks = self.tasks.write().await;
            tasks.insert(id.clone(), handle.clone());
            // Bound memory: drop the oldest finished tasks beyond KEEP_FINISHED.
            let mut finished: Vec<(String, String)> = tasks
                .iter()
                .filter(|(_, h)| {
                    h.state
                        .lock()
                        .map(|s| s.status.is_finished())
                        .unwrap_or(false)
                })
                .map(|(k, h)| {
                    let created = h
                        .state
                        .lock()
                        .map(|s| s.created_at.clone())
                        .unwrap_or_default();
                    (created, k.clone())
                })
                .collect();
            finished.sort();
            let excess = finished.len().saturating_sub(KEEP_FINISHED);
            for (_, old_id) in finished.into_iter().take(excess) {
                tasks.remove(&old_id);
            }
        }

        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let permit = manager.semaphore.clone().acquire_owned().await;
            if permit.is_err() {
                return;
            }
            let reporter = TaskReporter {
                handle: handle.clone(),
            };
            if reporter.is_cancelled() {
                return;
            }
            {
                let mut st = handle.state.lock().expect("task state poisoned");
                st.status = TaskStatus::Running;
                st.message = "运行中".into();
                st.updated_at = now_iso();
            }
            handle.broadcast(handle.snapshot_status());

            let result = manager.executor.execute(options, reporter.clone()).await;

            {
                let mut st = handle.state.lock().expect("task state poisoned");
                if st.cancelled.load(Ordering::SeqCst) {
                    st.status = TaskStatus::Cancelled;
                    st.message = "已取消".into();
                } else {
                    match result {
                        Ok(()) => {
                            st.status = TaskStatus::Completed;
                            st.message = "已完成".into();
                        }
                        Err(err) => {
                            st.status = TaskStatus::Failed;
                            st.message = err;
                            st.error_count += 1;
                        }
                    }
                }
                st.parsing = None;
                st.updated_at = now_iso();
            }
            handle.broadcast(handle.snapshot_status());
        });

        Ok(id)
    }

    pub async fn get(&self, id: &str) -> Option<TaskInfo> {
        let tasks = self.tasks.read().await;
        tasks.get(id).map(|h| {
            h.state
                .lock()
                .expect("task state poisoned")
                .to_info(true)
        })
    }

    pub async fn list(&self, include_logs: bool) -> Vec<TaskInfo> {
        let tasks = self.tasks.read().await;
        let mut items: Vec<TaskInfo> = tasks
            .values()
            .map(|h| {
                h.state
                    .lock()
                    .expect("task state poisoned")
                    .to_info(include_logs)
            })
            .collect();
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        items
    }

    pub async fn cancel(&self, id: &str, delete: bool) -> bool {
        let handle = {
            let tasks = self.tasks.read().await;
            tasks.get(id).cloned()
        };
        let Some(handle) = handle else {
            return false;
        };
        {
            let mut st = handle.state.lock().expect("task state poisoned");
            if st.status.is_finished() {
                return false;
            }
            st.cancelled.store(true, Ordering::SeqCst);
            st.status = TaskStatus::Cancelled;
            st.message = "已取消".into();
            st.updated_at = now_iso();
        }
        handle.broadcast(handle.snapshot_status());
        if delete {
            self.tasks.write().await.remove(id);
        }
        true
    }

    /// Remove finished tasks; returns how many were dropped.
    pub async fn clear_finished(&self) -> usize {
        let mut tasks = self.tasks.write().await;
        let before = tasks.len();
        tasks.retain(|_, h| {
            !h.state
                .lock()
                .map(|s| s.status.is_finished())
                .unwrap_or(false)
        });
        before - tasks.len()
    }

    pub async fn subscribe(&self, id: &str) -> Option<broadcast::Receiver<Value>> {
        let tasks = self.tasks.read().await;
        tasks.get(id).map(|h| h.tx.subscribe())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct OkExecutor;

    #[async_trait::async_trait]
    impl DownloadExecutor for OkExecutor {
        async fn execute(
            &self,
            _options: DownloadOptions,
            reporter: TaskReporter,
        ) -> Result<(), String> {
            reporter.log("working");
            reporter.progress(1, 2);
            Ok(())
        }
    }

    struct FailExecutor;

    #[async_trait::async_trait]
    impl DownloadExecutor for FailExecutor {
        async fn execute(
            &self,
            _options: DownloadOptions,
            _reporter: TaskReporter,
        ) -> Result<(), String> {
            Err("boom".into())
        }
    }

    fn opts() -> DownloadOptions {
        let mut o = DownloadOptions::default();
        o.urls = vec!["https://music.apple.com/song/1".into()];
        o.cookies_path = "/tmp/cookies.txt".into();
        o
    }

    #[tokio::test]
    async fn task_runs_and_completes() {
        let tm = Arc::new(TaskManager::new(1, Arc::new(OkExecutor)));
        let id = tm.submit(opts()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let info = tm.get(&id).await.unwrap();
        assert_eq!(info.status, TaskStatus::Completed);
        assert_eq!(info.progress.completed, 1);
        assert_eq!(info.progress.total, 2);
        assert_eq!(info.progress.percent, 50.0);
        assert_eq!(info.logs, vec!["working".to_string()]);
    }

    #[tokio::test]
    async fn failed_task_records_error() {
        let tm = Arc::new(TaskManager::new(1, Arc::new(FailExecutor)));
        let id = tm.submit(opts()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let info = tm.get(&id).await.unwrap();
        assert_eq!(info.status, TaskStatus::Failed);
        assert_eq!(info.error_count, 1);
        assert_eq!(info.message, "boom");
    }

    #[tokio::test]
    async fn cancel_marks_task() {
        let tm = Arc::new(TaskManager::new(1, Arc::new(StubExecutor)));
        let id = tm.submit(opts()).await.unwrap();
        assert!(tm.cancel(&id, false).await);
        let info = tm.get(&id).await.unwrap();
        assert_eq!(info.status, TaskStatus::Cancelled);
    }

    #[tokio::test]
    async fn submitted_task_records_absolute_output_dir() {
        let tm = Arc::new(TaskManager::new(1, Arc::new(OkExecutor)));
        let mut o = opts();
        o.output_path = "./Apple Music".into();
        let id = tm.submit(o).await.unwrap();
        let info = tm.get(&id).await.unwrap();
        assert_eq!(info.output_path, "./Apple Music");
        assert!(std::path::Path::new(&info.output_dir).is_absolute());
        assert!(info.output_dir.ends_with("Apple Music"));
    }

    #[tokio::test]
    async fn list_hides_logs_by_default() {
        let tm = Arc::new(TaskManager::new(1, Arc::new(OkExecutor)));
        let _ = tm.submit(opts()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let items = tm.list(false).await;
        assert_eq!(items.len(), 1);
        assert!(items[0].logs.is_empty());
        let full = tm.list(true).await;
        assert_eq!(full[0].logs.len(), 1);
    }
}
