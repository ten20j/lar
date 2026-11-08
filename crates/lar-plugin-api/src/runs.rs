//! Records of automation runs, shared by the engine, the API and the monitor.

use serde::{Deserialize, Serialize};

/// One finished automation (or script) run, with its step trace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    /// `<automation>@<started, unix ms>`.
    pub id: String,
    /// Automation id; standalone script runs use `script.<id>`.
    pub automation: String,
    /// The automation's alias, if any.
    pub alias: Option<String>,
    /// What fired it: "time 00:00:00", "manual", "state sensor.x → on".
    pub trigger: String,
    /// The deadline it was due at; `None` for "run now".
    pub scheduled: Option<jiff::Timestamp>,
    /// When the run began.
    pub started: jiff::Timestamp,
    /// When the run ended.
    pub finished: jiff::Timestamp,
    /// How it ended.
    pub outcome: RunOutcome,
    /// In execution order; at most 500, then one "trace truncated" entry.
    pub steps: Vec<StepTrace>,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum RunOutcome {
    /// Every step finished.
    Ok,
    /// A `stop` step ended it early, with its reason.
    Stopped(String),
    /// A step failed.
    Failed(String),
    /// The deadline passed without a run.
    Missed(String),
    /// Cancelled, for example by `mode: restart`.
    Cancelled(String),
    /// The conditions were false, so nothing ran.
    ConditionsFalse,
}

impl RunOutcome {
    /// True for `Failed` and `Missed`.
    pub fn is_failure(&self) -> bool {
        matches!(self, RunOutcome::Failed(_) | RunOutcome::Missed(_))
    }
}

/// One step's entry in a run's trace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepTrace {
    /// For example `actions/2/then/0`.
    pub path: String,
    /// "call", "delay", "wait_template", "if", "repeat", "parallel", "stop" or "condition".
    pub kind: String,
    /// Redacted, at most 300 characters.
    pub summary: String,
    /// When the step began.
    pub started: jiff::Timestamp,
    /// How long it took.
    pub duration_ms: u64,
    /// What happened.
    pub result: StepResult,
}

/// What happened to one step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "error", rename_all = "snake_case")]
pub enum StepResult {
    /// Finished normally.
    Ok,
    /// Not run (disabled, or its branch not taken).
    Skipped,
    /// Failed but `continue_on_error` let the run go on.
    ErrorContinued(String),
    /// Failed and ended the run.
    Failed(String),
}

/// An automation's current standing, for the API.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutomationInfo {
    /// The automation's id.
    pub id: String,
    /// Its alias, if any.
    pub alias: Option<String>,
    /// Its mode, for example "single".
    pub mode: String,
    /// The next scheduled fire time, if known.
    pub next_fire: Option<jiff::Timestamp>,
    /// How many runs are in progress.
    pub running: u32,
    /// The most recent finished run.
    pub last_run: Option<RunSummary>,
}

/// The short form of a finished run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunSummary {
    /// When it began.
    pub started: jiff::Timestamp,
    /// When it ended.
    pub finished: jiff::Timestamp,
    /// How it ended.
    pub outcome: RunOutcome,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> jiff::Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn outcome_json_shape() {
        assert_eq!(
            serde_json::to_string(&RunOutcome::Failed("x".into())).unwrap(),
            r#"{"kind":"failed","reason":"x"}"#
        );
        assert_eq!(
            serde_json::to_string(&RunOutcome::Ok).unwrap(),
            r#"{"kind":"ok"}"#
        );
        let back: RunOutcome = serde_json::from_str(r#"{"kind":"missed","reason":"m"}"#).unwrap();
        assert_eq!(back, RunOutcome::Missed("m".into()));
        assert!(back.is_failure());
        assert!(!RunOutcome::Stopped("s".into()).is_failure());
    }

    #[test]
    fn run_record_round_trips() {
        let rec = RunRecord {
            id: "midnight@1".into(),
            automation: "midnight".into(),
            alias: Some("Midnight".into()),
            trigger: "time 00:00:00".into(),
            scheduled: Some(ts("2026-11-08T08:00:00Z")),
            started: ts("2026-11-08T08:00:01Z"),
            finished: ts("2026-11-08T08:00:05Z"),
            outcome: RunOutcome::Cancelled("restart".into()),
            steps: vec![StepTrace {
                path: "actions/0".into(),
                kind: "call".into(),
                summary: "notify.x".into(),
                started: ts("2026-11-08T08:00:01Z"),
                duration_ms: 12,
                result: StepResult::ErrorContinued("boom".into()),
            }],
        };
        let json = serde_json::to_string(&rec).unwrap();
        assert_eq!(serde_json::from_str::<RunRecord>(&json).unwrap(), rec);
    }
}
