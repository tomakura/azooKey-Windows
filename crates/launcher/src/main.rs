// The startup task runs the launcher directly, so release builds must not open a console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod supervisor;

use shared::AppConfig;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, thread};
use supervisor::{AttachOutcome, SupervisorConfig, SupervisorOps, WaitOutcome};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
        ERROR_INVALID_PARAMETER, HANDLE,
    },
    System::Threading::{
        CreateMutexW, GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    },
    UI::{
        Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Hold a per-session named mutex so only one launcher supervises the engine and UI at a time.
struct SingleInstanceGuard(HANDLE);

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn acquire_named_lock(name: &str) -> anyhow::Result<Option<SingleInstanceGuard>> {
    let name = HSTRING::from(name);
    let handle = unsafe { CreateMutexW(None, false, &name) }
        .map_err(|error| anyhow::anyhow!("Failed to create launcher mutex: {error}"))?;
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        let _ = unsafe { CloseHandle(handle) };
        return Ok(None);
    }
    Ok(Some(SingleInstanceGuard(handle)))
}

fn acquire_single_instance_lock() -> anyhow::Result<Option<SingleInstanceGuard>> {
    let instance = env::var("AZOOKEY_INSTANCE").unwrap_or_default();
    acquire_named_lock(&format!("Local\\AzookeyLauncher{instance}"))
}

/// Launch the engine and candidate UI from the installation directory and keep both running.
fn main() -> anyhow::Result<()> {
    let _instance_guard = match acquire_single_instance_lock()? {
        Some(guard) => guard,
        None => return Ok(()),
    };

    // Ensure the default config file exists on first startup.
    let _ = AppConfig::new();

    let exe_dir = env::current_exe()?
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Failed to resolve launcher directory"))?
        .to_path_buf();

    let server_dir = exe_dir.clone();
    let server_handle = thread::spawn(move || {
        let mut ops = ServerSupervisor {
            exe_dir: server_dir,
        };
        supervisor::supervise_loop(&mut ops, &SupervisorConfig::server());
    });

    let ui_handle = thread::spawn(move || {
        let mut ops = UiSupervisor { exe_dir };
        supervisor::supervise_loop(&mut ops, &SupervisorConfig::ui());
    });

    let _ = server_handle.join();
    let _ = ui_handle.join();

    Ok(())
}

/// Owned Windows process handle waited on by a supervisor thread.
struct ProcessHandle(HANDLE);

// The handle is only waited on and closed by the thread that owns this value.
unsafe impl Send for ProcessHandle {}

impl ProcessHandle {
    fn wait(self) -> Option<u32> {
        unsafe {
            WaitForSingleObject(self.0, INFINITE);
            let mut code = 0u32;
            if GetExitCodeProcess(self.0, &mut code).is_ok() {
                Some(code)
            } else {
                None
            }
        }
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

enum WatchedProcess {
    Child(Child),
    Handle(ProcessHandle),
}

impl WatchedProcess {
    fn wait(self) -> Option<u32> {
        match self {
            WatchedProcess::Child(mut child) => child
                .wait()
                .ok()
                .and_then(|status| status.code().map(|code| code as u32)),
            WatchedProcess::Handle(handle) => handle.wait(),
        }
    }
}

fn attach_process(pid: u32) -> AttachOutcome<WatchedProcess> {
    let full = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        )
    };
    match full {
        Ok(handle) => {
            return AttachOutcome::Attached(WatchedProcess::Handle(ProcessHandle(handle)))
        }
        Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => {
            return AttachOutcome::Exited;
        }
        Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => {}
        Err(_) => return AttachOutcome::Exited,
    }
    match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        Ok(handle) => AttachOutcome::Attached(WatchedProcess::Handle(ProcessHandle(handle))),
        Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => {
            AttachOutcome::AccessDenied
        }
        Err(_) => AttachOutcome::Exited,
    }
}

struct ServerSupervisor {
    exe_dir: PathBuf,
}

impl SupervisorOps for ServerSupervisor {
    type Handle = WatchedProcess;

    fn probe_pipe_pid(&mut self) -> Option<u32> {
        shared::pipe_server_process_id("azookey_server")
            .ok()
            .flatten()
    }

    fn attach(&mut self, pid: u32) -> AttachOutcome<Self::Handle> {
        attach_process(pid)
    }

    fn spawn(&mut self) -> anyhow::Result<Self::Handle> {
        // Re-read settings on every restart so backend changes take effect automatically.
        let config = AppConfig::read();
        let mut server_command =
            shared::server_process::server_command(&self.exe_dir, &config.zenzai.backend)?;
        server_command.creation_flags(CREATE_NO_WINDOW);
        let child = start_command(&mut server_command, "[server]")?;
        Ok(WatchedProcess::Child(child))
    }

    fn wait(&mut self, handle: Self::Handle) -> WaitOutcome {
        let started = Instant::now();
        let exit_code = handle.wait();
        WaitOutcome {
            exit_code,
            runtime: started.elapsed(),
        }
    }

    fn sleep(&mut self, duration: Duration) {
        thread::sleep(duration);
    }
}

struct UiSupervisor {
    exe_dir: PathBuf,
}

impl SupervisorOps for UiSupervisor {
    type Handle = WatchedProcess;

    fn probe_pipe_pid(&mut self) -> Option<u32> {
        shared::pipe_server_process_id("azookey_ui").ok().flatten()
    }

    fn attach(&mut self, pid: u32) -> AttachOutcome<Self::Handle> {
        attach_process(pid)
    }

    fn spawn(&mut self) -> anyhow::Result<Self::Handle> {
        Ok(WatchedProcess::Handle(start_ui(&self.exe_dir)?))
    }

    fn wait(&mut self, handle: Self::Handle) -> WaitOutcome {
        let started = Instant::now();
        let exit_code = handle.wait();
        WaitOutcome {
            exit_code,
            runtime: started.elapsed(),
        }
    }

    fn sleep(&mut self, duration: Duration) {
        thread::sleep(duration);
    }
}

/// CreateProcess refuses executables whose manifest requests UIAccess; ShellExecuteEx lets the
/// AppInfo service validate the signature and install location and start ui.exe with UIAccess.
fn start_ui(exe_dir: &Path) -> anyhow::Result<ProcessHandle> {
    let file = HSTRING::from(exe_dir.join("ui.exe").as_os_str());
    let directory = HSTRING::from(exe_dir.as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: PCWSTR(directory.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
        .map_err(|error| anyhow::anyhow!("Failed to start {}: {}", file, error))?;
    if info.hProcess.is_invalid() {
        anyhow::bail!("Failed to obtain the process handle of {}", file);
    }
    Ok(ProcessHandle(info.hProcess))
}

/// Spawn the engine with stdio detached in release builds so exiting the launcher never leaves
/// the server (or its replacement) holding a broken stdout/stderr pipe.
#[cfg(not(debug_assertions))]
fn start_command(command: &mut Command, _prefix: &str) -> anyhow::Result<Child> {
    let exe = command.get_program().to_string_lossy().into_owned();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| anyhow::anyhow!("Failed to start {}: {}", exe, error))
}

/// Spawn a prepared command and forward its stdout and stderr with a component prefix in debug builds.
#[cfg(debug_assertions)]
fn start_command(command: &mut Command, prefix: &str) -> anyhow::Result<Child> {
    use std::io::{BufRead, BufReader, Write as _};

    let exe = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| anyhow::anyhow!("Failed to start {}: {}", exe, error))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("Failed to capture stdout for {}", exe))?;
    let stdout_reader = BufReader::new(stdout);
    let prefix_stdout = prefix.to_string();
    thread::spawn(move || {
        for line in stdout_reader.lines().map_while(Result::ok) {
            let _ = writeln!(std::io::stdout(), "{}: {}", prefix_stdout, line);
        }
    });

    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow::anyhow!("Failed to capture stderr for {}", exe))?;
    let stderr_reader = BufReader::new(stderr);
    let prefix_stderr = prefix.to_string();
    thread::spawn(move || {
        for line in stderr_reader.lines().map_while(Result::ok) {
            let _ = writeln!(std::io::stderr(), "{}: {}", prefix_stderr, line);
        }
    });

    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_instance_lock_blocks_duplicates_until_released() {
        let name = format!("Local\\AzookeyLauncherTest_{}", std::process::id());
        let first = acquire_named_lock(&name).unwrap();
        assert!(first.is_some());
        assert!(acquire_named_lock(&name).unwrap().is_none());
        drop(first);
        assert!(acquire_named_lock(&name).unwrap().is_some());
    }
}
