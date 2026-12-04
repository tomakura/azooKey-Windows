use std::time::Duration;

/// Exponential restart backoff that resets once a process runs stably.
#[derive(Debug, Clone)]
pub struct RestartBackoff {
    initial: Duration,
    max: Duration,
    stable_after: Duration,
    next: Duration,
}

impl RestartBackoff {
    pub fn new(initial: Duration, max: Duration, stable_after: Duration) -> Self {
        Self {
            initial,
            max,
            stable_after,
            next: initial,
        }
    }

    pub fn reset(&mut self) {
        self.next = self.initial;
    }

    /// Return the delay for the next restart and advance the backoff window.
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.next;
        self.next = self.next.saturating_mul(2).min(self.max);
        delay
    }

    /// Reset backoff when the exited process ran long enough to be considered healthy.
    pub fn record_runtime(&mut self, runtime: Duration) {
        if runtime >= self.stable_after {
            self.reset();
        }
    }
}

/// Configuration for supervising one long-lived companion process.
#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
    pub stable_after: Duration,
    /// When a process exits cleanly (code 0), wait this long for a self-spawned replacement
    /// (e.g. `restart_engine`) before launching a fresh instance.
    pub handover_timeout: Duration,
    pub poll_interval: Duration,
}

impl SupervisorConfig {
    pub fn server() -> Self {
        Self {
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
            stable_after: Duration::from_secs(30),
            handover_timeout: Duration::from_secs(20),
            poll_interval: Duration::from_millis(200),
        }
    }

    pub fn ui() -> Self {
        Self {
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
            stable_after: Duration::from_secs(30),
            handover_timeout: Duration::ZERO,
            poll_interval: Duration::from_millis(250),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitOutcome {
    pub exit_code: Option<u32>,
    pub runtime: Duration,
}

pub enum AttachOutcome<H> {
    Attached(H),
    Exited,
    /// The process is alive at a higher integrity level (e.g. UIAccess) so we monitor its pipe instead.
    AccessDenied,
}

/// Platform operations injected into the supervisor loop so every recovery scenario is unit-testable.
pub trait SupervisorOps {
    type Handle;

    fn probe_pipe_pid(&mut self) -> Option<u32>;
    fn attach(&mut self, pid: u32) -> AttachOutcome<Self::Handle>;
    fn spawn(&mut self) -> anyhow::Result<Self::Handle>;
    fn wait(&mut self, handle: Self::Handle) -> WaitOutcome;
    fn sleep(&mut self, duration: Duration);

    fn should_stop(&self) -> bool {
        false
    }
}

/// Poll in small slices so an externally spawned replacement is noticed quickly without busy-waiting.
fn wait_for_replacement_or_delay<O: SupervisorOps>(
    ops: &mut O,
    total: Duration,
    poll_interval: Duration,
) -> Option<u32> {
    if total.is_zero() {
        return ops.probe_pipe_pid();
    }
    let step = poll_interval.max(Duration::from_millis(1));
    let mut remaining = total;
    while !ops.should_stop() {
        if let Some(pid) = ops.probe_pipe_pid() {
            return Some(pid);
        }
        if remaining.is_zero() {
            return None;
        }
        let nap = remaining.min(step);
        ops.sleep(nap);
        remaining = remaining.saturating_sub(nap);
    }
    None
}

/// Supervise one component: attach if already running, restart on crash with backoff, and follow clean handovers.
pub fn supervise_loop<O: SupervisorOps>(ops: &mut O, config: &SupervisorConfig) {
    let mut backoff = RestartBackoff::new(
        config.initial_backoff,
        config.max_backoff,
        config.stable_after,
    );

    while !ops.should_stop() {
        let handle = if let Some(pid) = ops.probe_pipe_pid() {
            match ops.attach(pid) {
                AttachOutcome::Attached(handle) => {
                    backoff.reset();
                    handle
                }
                AttachOutcome::Exited => continue,
                AttachOutcome::AccessDenied => {
                    // Cannot wait on the process handle directly; watch the pipe until it disappears.
                    backoff.reset();
                    while !ops.should_stop() && ops.probe_pipe_pid() == Some(pid) {
                        ops.sleep(config.poll_interval);
                    }
                    continue;
                }
            }
        } else {
            match ops.spawn() {
                Ok(handle) => handle,
                Err(_) => {
                    let delay = backoff.next_delay();
                    let _ = wait_for_replacement_or_delay(ops, delay, config.poll_interval);
                    continue;
                }
            }
        };

        let outcome = ops.wait(handle);
        backoff.record_runtime(outcome.runtime);

        if outcome.exit_code == Some(0)
            && !config.handover_timeout.is_zero()
            && wait_for_replacement_or_delay(ops, config.handover_timeout, config.poll_interval)
                .is_some()
        {
            backoff.reset();
            continue;
        }

        let delay = backoff.next_delay();
        let _ = wait_for_replacement_or_delay(ops, delay, config.poll_interval);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn backoff_doubles_to_cap_and_resets_after_stable_run() {
        let mut backoff = RestartBackoff::new(
            Duration::from_secs(1),
            Duration::from_secs(10),
            Duration::from_secs(30),
        );
        assert_eq!(backoff.next_delay(), Duration::from_secs(1));
        assert_eq!(backoff.next_delay(), Duration::from_secs(2));
        assert_eq!(backoff.next_delay(), Duration::from_secs(4));
        assert_eq!(backoff.next_delay(), Duration::from_secs(8));
        assert_eq!(backoff.next_delay(), Duration::from_secs(10));
        assert_eq!(backoff.next_delay(), Duration::from_secs(10));

        // Short crashes keep the elevated backoff; a stable run resets it.
        backoff.record_runtime(Duration::from_secs(5));
        assert_eq!(backoff.next_delay(), Duration::from_secs(10));
        backoff.record_runtime(Duration::from_secs(30));
        assert_eq!(backoff.next_delay(), Duration::from_secs(1));
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        Spawn(u32),
        Attach(u32),
        Sleep(Duration),
    }

    struct MockOps {
        probes: VecDeque<Option<u32>>,
        waits: VecDeque<WaitOutcome>,
        attach_mode: fn(u32) -> AttachOutcome<u32>,
        next_pid: u32,
        max_steps: usize,
        steps: usize,
        events: Vec<Event>,
    }

    impl MockOps {
        fn new(probes: Vec<Option<u32>>, waits: Vec<WaitOutcome>, max_steps: usize) -> Self {
            Self {
                probes: probes.into(),
                waits: waits.into(),
                attach_mode: AttachOutcome::Attached,
                next_pid: 100,
                max_steps,
                steps: 0,
                events: Vec::new(),
            }
        }
    }

    impl SupervisorOps for MockOps {
        type Handle = u32;

        fn probe_pipe_pid(&mut self) -> Option<u32> {
            self.probes.pop_front().unwrap_or(None)
        }

        fn attach(&mut self, pid: u32) -> AttachOutcome<Self::Handle> {
            self.events.push(Event::Attach(pid));
            (self.attach_mode)(pid)
        }

        fn spawn(&mut self) -> anyhow::Result<Self::Handle> {
            let pid = self.next_pid;
            self.next_pid += 1;
            self.events.push(Event::Spawn(pid));
            Ok(pid)
        }

        fn wait(&mut self, _handle: Self::Handle) -> WaitOutcome {
            self.steps += 1;
            self.waits.pop_front().unwrap_or(WaitOutcome {
                exit_code: Some(1),
                runtime: Duration::from_secs(1),
            })
        }

        fn sleep(&mut self, duration: Duration) {
            self.events.push(Event::Sleep(duration));
        }

        fn should_stop(&self) -> bool {
            self.steps >= self.max_steps
        }
    }

    fn fast_config() -> SupervisorConfig {
        SupervisorConfig {
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(8),
            stable_after: Duration::from_secs(30),
            handover_timeout: Duration::from_secs(2),
            poll_interval: Duration::from_secs(1),
        }
    }

    #[test]
    fn unexpected_exit_restarts_automatically_with_backoff() {
        let mut ops = MockOps::new(
            vec![None, None, None, None, None, None, None],
            vec![
                WaitOutcome {
                    exit_code: Some(1),
                    runtime: Duration::from_secs(2),
                },
                WaitOutcome {
                    exit_code: Some(0xC0000005),
                    runtime: Duration::from_secs(2),
                },
                WaitOutcome {
                    exit_code: Some(1),
                    runtime: Duration::from_secs(40),
                },
            ],
            3,
        );
        supervise_loop(&mut ops, &fast_config());

        // Three spawns: 1s backoff after first crash, 2s (two 1s polls) after second crash.
        let spawns: Vec<u32> = ops
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Spawn(pid) => Some(*pid),
                _ => None,
            })
            .collect();
        assert_eq!(spawns, vec![100, 101, 102]);
        let sleeps: Vec<Duration> = ops
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Sleep(duration) => Some(*duration),
                _ => None,
            })
            .collect();
        assert_eq!(
            sleeps,
            vec![
                Duration::from_secs(1),
                Duration::from_secs(1),
                Duration::from_secs(1),
            ]
        );
    }

    #[test]
    fn clean_restart_attaches_to_replacement_without_spawning_duplicate() {
        // Initial probe: None -> spawn PID 100.
        // Exit code 0 -> handover poll 1: None (still loading), sleep 1s, poll 2: Some(200).
        // Next loop probe: Some(200) -> attach PID 200 (no duplicate spawn!).
        // PID 200 crashes (exit code 1) -> delay polls: None, None -> spawn PID 101.
        let mut ops = MockOps::new(
            vec![None, None, Some(200), Some(200), None, None, None],
            vec![
                WaitOutcome {
                    exit_code: Some(0),
                    runtime: Duration::from_secs(5),
                },
                WaitOutcome {
                    exit_code: Some(1),
                    runtime: Duration::from_secs(5),
                },
                WaitOutcome {
                    exit_code: Some(1),
                    runtime: Duration::from_secs(5),
                },
            ],
            3,
        );
        supervise_loop(&mut ops, &fast_config());

        assert_eq!(
            ops.events,
            vec![
                Event::Spawn(100),
                Event::Sleep(Duration::from_secs(1)),
                Event::Attach(200),
                Event::Sleep(Duration::from_secs(1)),
                Event::Spawn(101),
            ]
        );
    }

    #[test]
    fn clean_exit_without_replacement_restarts_after_handover_timeout() {
        let mut ops = MockOps::new(
            vec![],
            vec![
                WaitOutcome {
                    exit_code: Some(0),
                    runtime: Duration::from_secs(5),
                },
                WaitOutcome {
                    exit_code: Some(1),
                    runtime: Duration::from_secs(5),
                },
            ],
            2,
        );
        supervise_loop(&mut ops, &fast_config());

        // Handover waited 2s (two 1s polls) + 1s backoff, then spawned a replacement.
        assert_eq!(
            ops.events,
            vec![
                Event::Spawn(100),
                Event::Sleep(Duration::from_secs(1)),
                Event::Sleep(Duration::from_secs(1)),
                Event::Sleep(Duration::from_secs(1)),
                Event::Spawn(101),
            ]
        );
    }

    #[test]
    fn uiaccess_denied_attach_polls_pipe_until_exit_then_restarts() {
        let mut ops = MockOps::new(
            vec![Some(500), Some(500), None, None],
            vec![WaitOutcome {
                exit_code: Some(1),
                runtime: Duration::from_secs(5),
            }],
            1,
        );
        ops.attach_mode = |_| AttachOutcome::AccessDenied;
        supervise_loop(&mut ops, &fast_config());

        assert_eq!(
            ops.events,
            vec![
                Event::Attach(500),
                Event::Sleep(Duration::from_secs(1)),
                Event::Spawn(100),
            ]
        );
    }
}
