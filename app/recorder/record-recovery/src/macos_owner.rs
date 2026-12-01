//! Conservative macOS owner observation for mutating restart recovery.

use crate::contract::OwnerProbe;

const PS_BIN: &str = "/bin/ps";
const SYSCTL_BIN: &str = "/usr/sbin/sysctl";

pub(crate) fn owner_probe(pid: u32) -> OwnerProbe {
    owner_probe_with_tools(pid, PS_BIN, SYSCTL_BIN)
}

fn owner_probe_with_tools(pid: u32, ps_bin: &str, sysctl_bin: &str) -> OwnerProbe {
    match liveness(pid) {
        Liveness::Dead => return OwnerProbe::Dead,
        Liveness::Ambiguous => return OwnerProbe::Ambiguous,
        Liveness::Alive => {}
    }
    let mut ps = std::process::Command::new(ps_bin);
    ps.args(["-p", &pid.to_string(), "-o", "lstart="]);
    match owned_output(&mut ps, "probe macOS capture owner") {
        Some(output) if output.status.success() => String::from_utf8(output.stdout)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .and_then(|started| {
                let mut sysctl = std::process::Command::new(sysctl_bin);
                sysctl.args(["-n", "kern.boottime"]);
                owned_output(&mut sysctl, "read macOS boot identity")
                    .filter(|boot| boot.status.success())
                    .and_then(|boot| String::from_utf8(boot.stdout).ok())
                    .map(|boot| boot.trim().to_string())
                    .filter(|boot| !boot.is_empty())
                    .map(|boot| format!("{boot}:{started}"))
            })
            .map(OwnerProbe::Identity)
            .unwrap_or(OwnerProbe::Ambiguous),
        // A nonzero `ps` result can mean permission, command, or formatting
        // failure.  Only `kill(pid, 0) == ESRCH` below proves a dead owner.
        Some(_) | None => OwnerProbe::Ambiguous,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Liveness {
    Alive,
    Dead,
    Ambiguous,
}

fn liveness(pid: u32) -> Liveness {
    if pid == 0 {
        return Liveness::Ambiguous;
    }
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    let errno = std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or_default();
    liveness_from_kill(result, errno)
}

fn liveness_from_kill(result: i32, errno: i32) -> Liveness {
    if result == 0 {
        Liveness::Alive
    } else if errno == libc::ESRCH {
        Liveness::Dead
    } else {
        Liveness::Ambiguous
    }
}

fn owned_output(
    command: &mut std::process::Command,
    context: &str,
) -> Option<std::process::Output> {
    let control =
        cut_media::ffmpeg::OwnedProcessControl::bounded(std::time::Duration::from_secs(2), || {
            false
        })
        .with_output_cap(8 * 1024);
    cut_media::ffmpeg::run_owned_command(command, &control, context).ok()
}

#[cfg(test)]
mod tests {
    use super::{
        liveness_from_kill, owner_probe, owner_probe_with_tools, Liveness, PS_BIN, SYSCTL_BIN,
    };
    use crate::contract::{CaptureStart, OwnerProbe, UNAVAILABLE_IDENTITY};
    use crate::recovery::{owner_state, OwnerState};

    #[test]
    fn only_esrch_is_positive_dead_evidence() {
        assert_eq!(liveness_from_kill(-1, libc::ESRCH), Liveness::Dead);
        assert_eq!(liveness_from_kill(-1, libc::EPERM), Liveness::Ambiguous);
        assert_eq!(liveness_from_kill(-1, libc::EINVAL), Liveness::Ambiguous);
        assert_eq!(liveness_from_kill(0, 0), Liveness::Alive);
    }

    #[test]
    fn missing_or_failing_tool_stays_ambiguous_never_dead() {
        let pid = std::process::id();
        assert!(matches!(
            owner_probe_with_tools(pid, "/nonexistent/ps", SYSCTL_BIN),
            OwnerProbe::Ambiguous
        ));
        assert!(matches!(
            owner_probe_with_tools(pid, PS_BIN, "/nonexistent/sysctl"),
            OwnerProbe::Ambiguous
        ));
        assert!(matches!(
            owner_probe_with_tools(pid, "/usr/bin/false", SYSCTL_BIN),
            OwnerProbe::Ambiguous
        ));
        assert!(matches!(
            owner_probe_with_tools(pid, PS_BIN, "/usr/bin/false"),
            OwnerProbe::Ambiguous
        ));
        assert!(matches!(
            owner_probe_with_tools(pid, "/usr/bin/true", SYSCTL_BIN),
            OwnerProbe::Ambiguous
        ));
        assert!(matches!(
            owner_probe_with_tools(pid, PS_BIN, "/usr/bin/true"),
            OwnerProbe::Ambiguous
        ));
    }

    #[test]
    fn owner_probe_succeeds_with_empty_search_path() {
        const CHILD_ENV: &str = "CUT_TEST_MACOS_OWNER_EMPTY_PATH_CHILD";
        const PARENT_PID_ENV: &str = "CUT_TEST_MACOS_OWNER_PARENT_PID";
        const PARENT_ID_ENV: &str = "CUT_TEST_MACOS_OWNER_PARENT_ID";

        if std::env::var_os(CHILD_ENV).is_some() {
            assert_eq!(
                std::env::var_os("PATH").as_deref(),
                Some(std::ffi::OsStr::new("")),
                "child must run with an empty PATH"
            );

            // Live process recorded by parent before clearing PATH, and a dead
            // owner whose PID is currently held by that live process.
            let parent_pid: u32 = std::env::var(PARENT_PID_ENV).unwrap().parse().unwrap();
            let parent_id = std::env::var(PARENT_ID_ENV).unwrap();
            let mut parent_start = CaptureStart::new("cap-parent-live", 100);
            parent_start.owner_pid = parent_pid;
            parent_start.owner_identity = parent_id;
            let live_state = owner_state(&parent_start);

            let mut reused_start = parent_start.clone();
            reused_start.owner_identity = "earlier-boot:earlier-start".into();
            let reused_state = owner_state(&reused_start);

            assert_eq!(
                (live_state, reused_state),
                (OwnerState::Alive, OwnerState::Dead),
                "live and PID-reused dead owners must resolve with empty PATH"
            );

            // Live process recorded while PATH is empty.
            let child_start = CaptureStart::new("cap-empty-path-live", 100);
            assert_ne!(
                child_start.owner_identity, UNAVAILABLE_IDENTITY,
                "live process identity must resolve with empty PATH"
            );
            assert_eq!(owner_state(&child_start), OwnerState::Alive);

            // Exited child process (ESRCH).
            let mut exited = std::process::Command::new("/usr/bin/true")
                .spawn()
                .expect("spawn /usr/bin/true");
            let dead_pid = exited.id();
            let status = exited.wait().expect("wait /usr/bin/true");
            assert!(status.success());
            assert!(matches!(owner_probe(dead_pid), OwnerProbe::Dead));
            let mut dead_start = child_start;
            dead_start.owner_pid = dead_pid;
            assert_eq!(owner_state(&dead_start), OwnerState::Dead);
            return;
        }

        let parent_start = CaptureStart::new("cap-parent", 100);
        assert_ne!(parent_start.owner_identity, UNAVAILABLE_IDENTITY);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "macos_owner::tests::owner_probe_succeeds_with_empty_search_path",
                "--nocapture",
            ])
            .env_clear()
            .env("PATH", "")
            .env(CHILD_ENV, "1")
            .env(PARENT_PID_ENV, parent_start.owner_pid.to_string())
            .env(PARENT_ID_ENV, &parent_start.owner_identity)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "empty-PATH child test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
