use std::{
    io,
    process::{Child, Command},
};

/// Retain a live replacement only after it starts, so a failed or exited launch remains retryable.
pub fn spawn_replacement(pending: &mut Option<Child>, mut command: Command) -> io::Result<u32> {
    if let Some(existing) = pending.as_mut() {
        if existing.try_wait()?.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Engine restart is already in progress",
            ));
        }
        *pending = None;
    }
    let child = command.spawn()?;
    let pid = child.id();
    *pending = Some(child);
    Ok(pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    /// Spawn a tiny command that waits until its stdin pipe closes so liveness tests are deterministic.
    fn waiting_command() -> Command {
        let mut command = Command::new("cmd");
        command
            .args(["/C", "set /p _="])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Verify a failed launch is retryable, a live launch cannot be duplicated, and an exited launch clears cleanly.
    #[test]
    fn spawn_failure_and_exited_replacement_can_be_retried_while_live_blocks_duplicates() {
        let missing = std::env::temp_dir()
            .join(format!("azookey-missing-executable-{}", std::process::id()))
            .join("server.exe");
        let mut pending = None;
        assert!(spawn_replacement(&mut pending, Command::new(missing)).is_err());
        assert!(pending.is_none());

        let pid = spawn_replacement(&mut pending, waiting_command()).unwrap();
        assert_eq!(pending.as_ref().unwrap().id(), pid);
        assert_eq!(
            spawn_replacement(&mut pending, Command::new("unused"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(pending.as_ref().unwrap().id(), pid);

        // Closing stdin makes the waiting child exit, allowing a retry.
        drop(pending.as_mut().unwrap().stdin.take());
        assert!(pending.as_mut().unwrap().wait().is_ok());

        let retry_pid = spawn_replacement(&mut pending, waiting_command()).unwrap();
        assert_ne!(retry_pid, pid);
        drop(pending.as_mut().unwrap().stdin.take());
        assert!(pending.as_mut().unwrap().wait().is_ok());
    }
}
