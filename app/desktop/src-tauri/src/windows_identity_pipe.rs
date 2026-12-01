//! One-use launch pipe with an explicit Windows child handle list.
use std::collections::BTreeMap;
use std::ffi::{c_void, OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::mem::{size_of, MaybeUninit};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::process::{Command, ExitStatus};
use std::ptr;
use windows_sys::Win32::Foundation::{
    CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT,
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

const PIPE_ENV: &str = "SHELLX_CUT_DESKTOP_RELAY_PIPE";
const PORT_PIPE_ENV: &str = "SHELLX_CUT_DESKTOP_PORT_PIPE";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(test)]
static TEST_READER_DURING_SPAWN: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
thread_local! {
    static TEST_PAUSE_DURING_SPAWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub struct Child {
    process: OwnedHandle,
    id: u32,
    exit: Option<ExitStatus>,
}

impl Child {
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(exit) = self.exit {
            return Ok(Some(exit));
        }
        let result = unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) };
        if result == WAIT_TIMEOUT {
            return Ok(None);
        }
        if result != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let exit = ExitStatus::from_raw(code);
        self.exit = Some(exit);
        Ok(Some(exit))
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        if let Some(exit) = self.exit {
            return Ok(exit);
        }
        if unsafe { WaitForSingleObject(self.process.as_raw_handle(), u32::MAX) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        self.try_wait()?
            .ok_or_else(|| io::Error::other("child exit unavailable"))
    }

    pub fn kill(&mut self) -> io::Result<()> {
        if self.try_wait()?.is_some() {
            return Ok(());
        }
        if unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut value: Vec<u16> = value.encode_wide().collect();
    if value.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NUL in process input",
        ));
    }
    value.push(0);
    Ok(value)
}

// Windows argv quoting follows the CommandLineToArgvW backslash/quote rules.
fn quote(value: &OsStr) -> io::Result<Vec<u16>> {
    let chars: Vec<u16> = value.encode_wide().collect();
    if chars.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NUL in argument",
        ));
    }
    let mut out = vec![b'"' as u16];
    let mut slashes = 0;
    for ch in chars {
        if ch == b'\\' as u16 {
            slashes += 1;
        } else {
            out.extend(std::iter::repeat_n(
                b'\\' as u16,
                if ch == b'"' as u16 {
                    slashes * 2 + 1
                } else {
                    slashes
                },
            ));
            slashes = 0;
            out.push(ch);
        }
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    out.push(b'"' as u16);
    Ok(out)
}

fn command_line(command: &Command) -> io::Result<Vec<u16>> {
    let mut line = quote(command.get_program())?;
    for arg in command.get_args() {
        line.push(b' ' as u16);
        line.extend(quote(arg)?);
    }
    line.push(0);
    Ok(line)
}

fn environment(command: &Command, pipe: HANDLE, port_pipe: Option<HANDLE>) -> io::Result<Vec<u16>> {
    let mut values = BTreeMap::<String, (OsString, OsString)>::new();
    for (key, value) in std::env::vars_os() {
        values.insert(key.to_string_lossy().to_uppercase(), (key, value));
    }
    for (key, value) in command.get_envs() {
        let normalized = key.to_string_lossy().to_uppercase();
        if let Some(value) = value {
            values.insert(normalized, (key.to_os_string(), value.to_os_string()));
        } else {
            values.remove(&normalized);
        }
    }
    values.remove("SHELLX_CUT_DESKTOP_RELAY_IDENTITY");
    values.insert(
        PIPE_ENV.into(),
        (PIPE_ENV.into(), (pipe as usize).to_string().into()),
    );
    if let Some(port_handle) = port_pipe {
        values.insert(
            PORT_PIPE_ENV.into(),
            (
                PORT_PIPE_ENV.into(),
                (port_handle as usize).to_string().into(),
            ),
        );
    } else {
        values.remove(PORT_PIPE_ENV);
    }
    let mut block = Vec::new();
    for (_, (key, value)) in values {
        let mut entry: Vec<u16> = key.encode_wide().collect();
        // Windows keeps drive-directory entries such as "=C:" in its
        // environment. Preserve them when the shell inherited one.
        let first_key_char = if entry.first() == Some(&(b'=' as u16)) {
            1
        } else {
            0
        };
        let invalid_key = entry.contains(&0)
            || entry
                .iter()
                .skip(first_key_char)
                .any(|ch| *ch == b'=' as u16);
        if invalid_key {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid environment key",
            ));
        }
        entry.push(b'=' as u16);
        entry.extend(value.encode_wide());
        if entry.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "NUL in environment",
            ));
        }
        block.extend(entry);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

struct Attributes {
    storage: Vec<usize>,
    initialized: bool,
}

impl Attributes {
    fn new(handles: &[HANDLE]) -> io::Result<Self> {
        let mut bytes = 0;
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut bytes) };
        let storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        let mut this = Self {
            storage,
            initialized: false,
        };
        if unsafe { InitializeProcThreadAttributeList(this.ptr(), 1, 0, &mut bytes) } == 0 {
            return Err(io::Error::last_os_error());
        }
        this.initialized = true;
        if unsafe {
            UpdateProcThreadAttribute(
                this.ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast::<c_void>(),
                std::mem::size_of_val(handles),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(this)
    }

    fn ptr(&mut self) -> windows_sys::Win32::System::Threading::LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr().cast()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { DeleteProcThreadAttributeList(self.ptr()) };
        }
    }
}

struct InheritedHandles(Vec<HANDLE>);

impl InheritedHandles {
    fn new(handles: &[HANDLE]) -> io::Result<Self> {
        let mut guard = Self(Vec::new());
        for &handle in handles {
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            guard.0.push(handle);
        }
        Ok(guard)
    }
}

impl Drop for InheritedHandles {
    fn drop(&mut self) {
        for &handle in &self.0 {
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

/// The child receives only the pipe read end and its three explicit standard handles.
#[allow(dead_code)]
pub fn spawn(command: &mut Command, identity: &str, stderr: Option<&File>) -> io::Result<Child> {
    let (mut child, mut writer, _) = spawn_with_writer(command, stderr, false)?;
    if let Err(error) = writer.write_all(identity.as_bytes()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    drop(writer);
    Ok(child)
}

pub(crate) fn spawn_with_port_pipe(
    command: &mut Command,
    identity: &str,
    stderr: Option<&File>,
) -> io::Result<(Child, io::PipeReader)> {
    let (mut child, mut writer, port_reader) = spawn_with_writer(command, stderr, true)?;
    if let Err(error) = writer.write_all(identity.as_bytes()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    drop(writer);
    Ok((
        child,
        port_reader.expect("port pipe requested must return reader"),
    ))
}

// Test-only callers may retain an idle writer to prove the engine deadline.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn spawn_unwritten(
    command: &mut Command,
    stderr: Option<&File>,
) -> io::Result<(Child, io::PipeWriter)> {
    let (child, writer, _) = spawn_with_writer(command, stderr, false)?;
    Ok((child, writer))
}

fn spawn_with_writer(
    command: &mut Command,
    stderr: Option<&File>,
    with_port_pipe: bool,
) -> io::Result<(Child, io::PipeWriter, Option<io::PipeReader>)> {
    let (reader, writer) = io::pipe()?;
    let port_pipe = if with_port_pipe {
        Some(io::pipe()?)
    } else {
        None
    };
    let null = OpenOptions::new().read(true).write(true).open("NUL")?;
    let log = stderr.map(File::try_clone).transpose()?;
    let read_handle = reader.as_raw_handle();
    let port_write_handle = port_pipe.as_ref().map(|(_, w)| w.as_raw_handle());
    let null_handle = null.as_raw_handle();
    let error_handle = log.as_ref().map_or(null_handle, AsRawHandle::as_raw_handle);
    let mut handles = vec![read_handle, null_handle];
    if error_handle != null_handle {
        handles.push(error_handle);
    }
    if let Some(port_handle) = port_write_handle {
        handles.push(port_handle);
    }
    let mut attributes = Attributes::new(&handles)?;
    let mut line = command_line(command)?;
    let environment = environment(command, read_handle, port_write_handle)?;
    let directory = command
        .get_current_dir()
        .map(|path| wide(path.as_os_str()))
        .transpose()?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = read_handle;
    startup.StartupInfo.hStdOutput = null_handle;
    startup.StartupInfo.hStdError = error_handle;
    startup.lpAttributeList = attributes.ptr();
    let mut process = MaybeUninit::<PROCESS_INFORMATION>::zeroed();
    // No parent handle is inheritable before the gate. Even an error from
    // CreateProcess clears all temporary flags before another shell spawn.
    let created = crate::spawn_gate::with_gate(|| {
        let _inherited = InheritedHandles::new(&handles)?;
        #[cfg(test)]
        if TEST_PAUSE_DURING_SPAWN.with(std::cell::Cell::get) {
            TEST_READER_DURING_SPAWN
                .store(read_handle as usize, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let success = unsafe {
            CreateProcessW(
                // Let Windows perform the same PATH search as the shell's
                // bare "cutd.exe" developer fallback.
                ptr::null(),
                line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
                environment.as_ptr().cast(),
                directory.as_ref().map_or(ptr::null(), |d| d.as_ptr()),
                &startup.StartupInfo,
                process.as_mut_ptr(),
            )
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    });
    // Close every parent-side inheritable candidate even if clearing a flag
    // unexpectedly failed. The child already owns its listed copies.
    drop(reader);
    let port_reader = port_pipe.map(|(port_reader, port_writer)| {
        drop(port_writer);
        port_reader
    });
    drop(null);
    drop(log);
    drop(attributes);
    created?;
    let process = unsafe { process.assume_init() };
    unsafe { CloseHandle(process.hThread) };
    let child = Child {
        process: unsafe { OwnedHandle::from_raw_handle(process.hProcess) },
        id: process.dwProcessId,
        exit: None,
    };
    Ok((child, writer, port_reader))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

    #[test]
    fn concurrent_child_has_no_launch_reader() {
        const STAGE: &str = "CUT_TEST_CONCURRENT_PIPE_STAGE";
        match std::env::var(STAGE).as_deref() {
            Ok("engine") => {
                let raw = std::env::var(PIPE_ENV).unwrap().parse::<usize>().unwrap();
                let mut file = unsafe { File::from_raw_handle(raw as HANDLE) };
                let mut bytes = [0; 64];
                file.read_exact(&mut bytes).unwrap();
                assert_eq!(bytes, [b'a'; 64]);
            }
            Ok("ordinary") => {
                let raw = std::env::var("CUT_TEST_READER_HANDLE")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let mut available = 0;
                // A numeric slot may be reused for stdout or stderr. Only
                // the inherited reader can be peeked as a readable pipe.
                let readable_reader = unsafe {
                    windows_sys::Win32::System::Pipes::PeekNamedPipe(
                        raw as HANDLE,
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                        &mut available,
                        ptr::null_mut(),
                    )
                } != 0;
                assert!(!readable_reader, "ordinary child inherited launch reader");
            }
            _ => {
                let engine = std::thread::spawn(|| {
                    TEST_PAUSE_DURING_SPAWN.with(|pause| pause.set(true));
                    let mut command = Command::new(std::env::current_exe().unwrap());
                    command
                        .args([
                            "--exact",
                            "windows_identity_pipe::tests::concurrent_child_has_no_launch_reader",
                        ])
                        .env(STAGE, "engine");
                    let mut child = spawn(&mut command, &"a".repeat(64), None).unwrap();
                    child.wait().unwrap()
                });
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                let raw = loop {
                    let raw = TEST_READER_DURING_SPAWN.load(std::sync::atomic::Ordering::SeqCst);
                    if raw != 0 {
                        break raw;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "launch did not enter inherit window"
                    );
                    std::thread::yield_now();
                };
                let output = crate::spawn_gate::output(
                    Command::new(std::env::current_exe().unwrap())
                        .args([
                            "--exact",
                            "windows_identity_pipe::tests::concurrent_child_has_no_launch_reader",
                        ])
                        .env(STAGE, "ordinary")
                        .env("CUT_TEST_READER_HANDLE", raw.to_string()),
                )
                .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stdout)
                );
                assert!(engine.join().unwrap().success());
                TEST_READER_DURING_SPAWN.store(0, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    #[test]
    fn child_probe() {
        let Ok(unrelated) = std::env::var("CUT_TEST_UNRELATED_HANDLE") else {
            return;
        };
        let pipe = std::env::var(PIPE_ENV).expect("pipe handle");
        let raw = pipe.parse::<usize>().expect("numeric pipe handle");
        let mut file = unsafe { File::from_raw_handle(raw as HANDLE) };
        let mut identity = String::new();
        file.read_to_string(&mut identity).expect("identity read");
        assert_eq!(identity, "a".repeat(64));
        assert!(!std::env::vars()
            .any(|(key, value)| { key.contains(&identity) || value.contains(&identity) }));
        let unrelated = unrelated.parse::<usize>().expect("unrelated handle");
        // A numeric HANDLE can be reused for a different child object. Signal
        // the parent's event instead of checking that the number is occupied.
        unsafe { SetEvent(unrelated as HANDLE) };
    }

    #[test]
    fn launch_allows_only_listed_handles() {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: 1,
        };
        let unrelated = unsafe { CreateEventW(&attributes, 1, 0, ptr::null()) };
        assert!(!unrelated.is_null());
        let mut command = Command::new(std::env::current_exe().expect("test executable"));
        command
            .args([
                "--exact",
                "windows_identity_pipe::tests::child_probe",
                "--nocapture",
            ])
            .env(
                "CUT_TEST_UNRELATED_HANDLE",
                (unrelated as usize).to_string(),
            );
        let path =
            std::env::temp_dir().join(format!("cut-handle-probe-{}.log", std::process::id()));
        let log = File::create(&path).expect("probe log");
        let result = spawn(&mut command, &"a".repeat(64), Some(&log));
        let mut child = result.expect("spawn probe");
        let status = child.wait().expect("wait for probe");
        let output = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        assert!(status.success(), "probe exited {status}: {output}");
        assert_eq!(
            unsafe { WaitForSingleObject(unrelated, 0) },
            WAIT_TIMEOUT,
            "unrelated inheritable event reached child"
        );
        unsafe { CloseHandle(unrelated) };
    }
}
