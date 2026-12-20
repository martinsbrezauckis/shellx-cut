//! Test-only synchronization for package ownership regression tests.

#[derive(Clone)]
pub(super) struct PackageProjectTransitionGate {
    package_name: String,
    pub(super) project_pinned: std::sync::Arc<tokio::sync::Notify>,
    pub(super) continue_after_pin: std::sync::Arc<tokio::sync::Notify>,
    pub(super) job_admitted: std::sync::Arc<tokio::sync::Notify>,
    pub(super) continue_after_admission: std::sync::Arc<tokio::sync::Notify>,
}

impl PackageProjectTransitionGate {
    pub(super) fn new(package_name: impl Into<String>) -> Self {
        Self {
            package_name: package_name.into(),
            project_pinned: std::sync::Arc::new(tokio::sync::Notify::new()),
            continue_after_pin: std::sync::Arc::new(tokio::sync::Notify::new()),
            job_admitted: std::sync::Arc::new(tokio::sync::Notify::new()),
            continue_after_admission: std::sync::Arc::new(tokio::sync::Notify::new()),
        }
    }
}

static PACKAGE_PROJECT_TRANSITION_GATE: std::sync::OnceLock<
    std::sync::Mutex<Option<PackageProjectTransitionGate>>,
> = std::sync::OnceLock::new();

fn gate() -> &'static std::sync::Mutex<Option<PackageProjectTransitionGate>> {
    PACKAGE_PROJECT_TRANSITION_GATE.get_or_init(|| std::sync::Mutex::new(None))
}

pub(super) fn install_package_project_transition_gate(value: Option<PackageProjectTransitionGate>) {
    *gate()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = value;
}

fn current(package_name: &str) -> Option<PackageProjectTransitionGate> {
    gate()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .filter(|value| value.package_name == package_name)
        .cloned()
}

pub(super) async fn wait_for_package_project_transition_gate_after_pin(package_name: &str) {
    let Some(value) = current(package_name) else {
        return;
    };
    value.project_pinned.notify_one();
    value.continue_after_pin.notified().await;
}

pub(super) async fn wait_for_package_project_transition_gate_after_admission(package_name: &str) {
    let Some(value) = current(package_name) else {
        return;
    };
    value.job_admitted.notify_one();
    value.continue_after_admission.notified().await;
}

#[derive(Clone)]
pub(super) struct PackageWatchdogTestHook {
    package_name: String,
    pub(super) inactivity_timeout: std::time::Duration,
    pub(super) max_timeout: std::time::Duration,
    pub(super) step_delay: Option<std::time::Duration>,
    stall: std::sync::Arc<std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>>,
    pub(super) stalled_started: std::sync::Arc<tokio::sync::Notify>,
    pub(super) copy_progress_steps: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl PackageWatchdogTestHook {
    pub(super) fn with_timeouts(
        package_name: impl Into<String>,
        inactivity_timeout: std::time::Duration,
        max_timeout: std::time::Duration,
    ) -> Self {
        Self {
            package_name: package_name.into(),
            inactivity_timeout,
            max_timeout,
            step_delay: None,
            stall: std::sync::Arc::new(std::sync::Mutex::new(None)),
            stalled_started: std::sync::Arc::new(tokio::sync::Notify::new()),
            copy_progress_steps: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    pub(super) fn with_step_delay(mut self, delay: std::time::Duration) -> Self {
        self.step_delay = Some(delay);
        self
    }

    pub(super) fn with_stall(self) -> (Self, std::sync::mpsc::Sender<()>) {
        let (tx, rx) = std::sync::mpsc::channel();
        *self.stall.lock().unwrap() = Some(rx);
        (self, tx)
    }
}

static PACKAGE_WATCHDOG_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, PackageWatchdogTestHook>>,
> = std::sync::OnceLock::new();

fn watchdog_hooks(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, PackageWatchdogTestHook>> {
    PACKAGE_WATCHDOG_HOOKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(super) struct PackageWatchdogTestGuard {
    package_name: String,
}

impl Drop for PackageWatchdogTestGuard {
    fn drop(&mut self) {
        watchdog_hooks()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.package_name);
    }
}

pub(super) fn install_package_watchdog_hook(
    hook: PackageWatchdogTestHook,
) -> PackageWatchdogTestGuard {
    let package_name = hook.package_name.clone();
    watchdog_hooks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(package_name.clone(), hook);
    PackageWatchdogTestGuard { package_name }
}

fn current_watchdog_hook(package_name: &str) -> Option<PackageWatchdogTestHook> {
    watchdog_hooks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(package_name)
        .cloned()
}

pub(super) fn package_watchdog_timeouts(
    package_name: &str,
) -> Option<(std::time::Duration, std::time::Duration)> {
    current_watchdog_hook(package_name).map(|hook| (hook.inactivity_timeout, hook.max_timeout))
}

pub(super) fn wait_if_package_stalled(package_name: &str) {
    let Some(hook) = current_watchdog_hook(package_name) else {
        return;
    };
    let rx = hook
        .stall
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(rx) = rx {
        hook.stalled_started.notify_one();
        let _ = rx.recv();
    }
}

pub(super) fn package_copy_progress_steps(
    package_name: &str,
) -> Option<std::sync::Arc<std::sync::atomic::AtomicUsize>> {
    current_watchdog_hook(package_name).map(|hook| hook.copy_progress_steps)
}

pub(super) fn before_package_progress_step(package_name: &str) {
    if let Some(delay) = current_watchdog_hook(package_name).and_then(|hook| hook.step_delay) {
        std::thread::sleep(delay);
    }
}

#[derive(Clone)]
pub(super) struct PublishLockWaitHook {
    target: std::path::PathBuf,
    pub(super) entering_lock_wait: std::sync::Arc<tokio::sync::Notify>,
    pub(super) resumed_lock_wait: std::sync::Arc<tokio::sync::Notify>,
    pub(super) finished: std::sync::Arc<tokio::sync::Notify>,
    pause_before_lock: Option<std::sync::Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>>,
}

impl PublishLockWaitHook {
    pub(super) fn new(target: impl Into<std::path::PathBuf>) -> Self {
        Self {
            target: target.into(),
            entering_lock_wait: std::sync::Arc::new(tokio::sync::Notify::new()),
            resumed_lock_wait: std::sync::Arc::new(tokio::sync::Notify::new()),
            finished: std::sync::Arc::new(tokio::sync::Notify::new()),
            pause_before_lock: None,
        }
    }

    /// Stops the blocking worker exactly before it requests the project read
    /// lock, so the test can acquire the write lock without a scheduler race.
    pub(super) fn with_pause_before_lock(mut self) -> (Self, std::sync::mpsc::Sender<()>) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.pause_before_lock = Some(std::sync::Arc::new(std::sync::Mutex::new(rx)));
        (self, tx)
    }
}

static PUBLISH_LOCK_WAIT_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, PublishLockWaitHook>>,
> = std::sync::OnceLock::new();

fn publish_lock_wait_hooks(
) -> &'static std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, PublishLockWaitHook>> {
    PUBLISH_LOCK_WAIT_HOOKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(super) struct PublishLockWaitTestGuard {
    target: std::path::PathBuf,
}

impl Drop for PublishLockWaitTestGuard {
    fn drop(&mut self) {
        publish_lock_wait_hooks()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.target);
    }
}

pub(super) fn install_publish_lock_wait_hook(
    hook: PublishLockWaitHook,
) -> PublishLockWaitTestGuard {
    let target = hook.target.clone();
    publish_lock_wait_hooks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(target.clone(), hook);
    PublishLockWaitTestGuard { target }
}

pub(super) struct PublishLockWaitScopeGuard {
    finished: std::sync::Arc<tokio::sync::Notify>,
}

impl Drop for PublishLockWaitScopeGuard {
    fn drop(&mut self) {
        self.finished.notify_one();
    }
}

pub(super) fn on_publish_lock_wait(target: &std::path::Path) -> Option<PublishLockWaitScopeGuard> {
    let hook = publish_lock_wait_hooks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(target)
        .cloned()?;
    hook.entering_lock_wait.notify_one();
    if let Some(pause) = hook.pause_before_lock {
        pause
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .recv()
            .expect("publish lock wait test released the worker");
    }
    hook.resumed_lock_wait.notify_one();
    Some(PublishLockWaitScopeGuard {
        finished: hook.finished,
    })
}
