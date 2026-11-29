use super::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

const HELPER: &str = "dispatch::rendering::process::windows_tests::frame_tree_helper";

#[test]
fn frame_tree_helper() {
    let Ok(role) = std::env::var("CUT_FRAME_TREE_ROLE") else {
        return;
    };
    let dir = PathBuf::from(std::env::var_os("CUT_FRAME_TREE_DIR").unwrap());
    std::fs::write(dir.join(&role), std::process::id().to_string()).unwrap();
    if role == "child" {
        let mut grandchild = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", HELPER, "--nocapture"])
            .env("CUT_FRAME_TREE_ROLE", "grandchild")
            .spawn()
            .unwrap();
        grandchild.wait().unwrap();
    } else {
        std::thread::sleep(Duration::from_secs(300));
    }
}

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        for role in ["grandchild", "child"] {
            if let Ok(text) = std::fs::read_to_string(self.0.join(role)) {
                if let Ok(pid) = text.parse() {
                    if let Some(process) = Process::open(pid) {
                        unsafe { TerminateProcess(process.0 as HANDLE, 1) };
                    }
                }
            }
        }
    }
}

struct Process(usize);

impl Process {
    fn open(pid: u32) -> Option<Self> {
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
        (!handle.is_null()).then_some(Self(handle as usize))
    }

    fn assert_stopped(&self, role: &str) {
        let result = unsafe { WaitForSingleObject(self.0 as HANDLE, 15_000) };
        assert_eq!(
            result, WAIT_OBJECT_0,
            "{role} remained alive (wait result {result})"
        );
    }

    fn assert_running(&self, role: &str) {
        assert_eq!(
            unsafe { WaitForSingleObject(self.0 as HANDLE, 0) },
            WAIT_TIMEOUT,
            "{role} exited before cancellation"
        );
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            TerminateProcess(self.0 as HANDLE, 1);
            CloseHandle(self.0 as HANDLE);
        }
    }
}

fn wait_for_process(dir: &Path, role: &str) -> Process {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(text) = std::fs::read_to_string(dir.join(role)) {
            if let Ok(pid) = text.parse() {
                if let Some(process) = Process::open(pid) {
                    return process;
                }
            }
        }
        assert!(Instant::now() < deadline, "{role} did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frame_tree_stops_when_request_drops_or_project_closes() {
    for close in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let _cleanup = Fixture(root.path().to_owned());
        let state = crate::state::AppState::new();
        let path = root.path().join("frame.cutproj");
        let made = crate::dispatch::dispatch(
            &state,
            "project.create",
            serde_json::json!({"name":"frame","dir":path}),
            cut_core::Actor::system(),
        )
        .await;
        assert!(made.ok, "{:?}", made.error);
        let path = state.project.read().await.as_ref().unwrap().dir.clone();
        let task = tokio::spawn({
            let state = state.clone();
            let dir = root.path().to_owned();
            async move {
                let generation = state.frame_generation();
                run_frame(&state, &path, generation, "frame fixture", move || {
                    let mut command = Command::new(std::env::current_exe().unwrap());
                    command
                        .args(["--exact", HELPER, "--nocapture"])
                        .env("CUT_FRAME_TREE_ROLE", "child")
                        .env("CUT_FRAME_TREE_DIR", dir);
                    cut_media::ffmpeg::run_bounded_command(&mut command, "frame fixture")
                        .map(|_| ())
                })
                .await
            }
        });
        let dir = root.path().to_owned();
        let (child, grandchild) = tokio::task::spawn_blocking(move || {
            (
                wait_for_process(&dir, "child"),
                wait_for_process(&dir, "grandchild"),
            )
        })
        .await
        .unwrap();
        std::fs::remove_file(root.path().join("child")).unwrap();
        std::fs::remove_file(root.path().join("grandchild")).unwrap();
        child.assert_running("child");
        grandchild.assert_running("grandchild");
        if close {
            let closed = crate::dispatch::dispatch(
                &state,
                "project.close",
                serde_json::json!({}),
                cut_core::Actor::system(),
            )
            .await;
            assert!(closed.ok, "{:?}", closed.error);
            assert_eq!(
                task.await.unwrap().unwrap_err().code,
                cut_core::error_codes::RENDER_CANCELLED
            );
        } else {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
        tokio::task::spawn_blocking(move || {
            child.assert_stopped("child");
            grandchild.assert_stopped("grandchild");
        })
        .await
        .unwrap();
    }
}
