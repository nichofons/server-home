//! Decides what each row shows.

use std::time::Duration;

use serde::Serialize;

/// How long a scheduled task gets to open its port.
pub const TASK_START_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Status {
    Stopped,
    Starting,
    Running,
    /// Running, but not started by this app.
    Elsewhere,
    Stopping,
    Failed {
        message: String,
    },
}

/// What this app knows about a server, apart from its port.
#[derive(Debug, Clone, PartialEq)]
pub enum Known {
    /// Nothing of ours is running.
    Idle,
    /// Our process is alive.
    Alive,
    Stopping,
    /// Our process ended by itself, or could not be started.
    Failed(String),
    /// A scheduled task: how long ago we started it, if we did.
    Task(Option<Duration>),
}

pub fn status(known: &Known, port_open: bool) -> Status {
    match (known, port_open) {
        (Known::Stopping, _) => Status::Stopping,
        (Known::Alive, false) => Status::Starting,
        (Known::Alive, true) | (Known::Task(_), true) => Status::Running,
        (Known::Idle | Known::Failed(_), true) => Status::Elsewhere,
        (Known::Idle | Known::Task(None), false) => Status::Stopped,
        (Known::Failed(message), false) => Status::Failed {
            message: message.clone(),
        },
        (Known::Task(Some(since)), false) if *since < TASK_START_TIMEOUT => Status::Starting,
        (Known::Task(Some(_)), false) => Status::Failed {
            message: format!(
                "the port did not open within {} seconds",
                TASK_START_TIMEOUT.as_secs()
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_table() {
        let failed = |m: &str| Status::Failed { message: m.into() };
        let gave_up = || Known::Failed("exit code 1".into());
        let task = |secs| Known::Task(Some(Duration::from_secs(secs)));
        for (known, open, expected) in [
            (Known::Idle, false, Status::Stopped),
            (Known::Idle, true, Status::Elsewhere),
            (Known::Alive, false, Status::Starting),
            (Known::Alive, true, Status::Running),
            (gave_up(), false, failed("exit code 1")),
            (gave_up(), true, Status::Elsewhere),
            (Known::Stopping, true, Status::Stopping),
            (Known::Stopping, false, Status::Stopping),
            (Known::Task(None), false, Status::Stopped),
            (Known::Task(None), true, Status::Running),
            (task(3), false, Status::Starting),
            (task(3), true, Status::Running),
            (
                task(15),
                false,
                failed("the port did not open within 15 seconds"),
            ),
        ] {
            assert_eq!(status(&known, open), expected, "{known:?}, open: {open}");
        }
    }
}
