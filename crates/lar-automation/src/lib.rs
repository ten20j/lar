//! Lar's automation engine (Phase 1 plan section 5.6): triggers, conditions, templates, the step
//! executor, the runner and the monitor. F0b laid out every module so later cards never edit this file.

pub mod condition;
pub mod exec;
pub mod monitor;
pub mod runner;
pub mod schedule;
pub mod scripts;
pub mod template;
pub mod trigger;
pub mod vars;

pub use exec::{ExecDeps, Executor, Flow, RunningStep, Scope, ScriptHost, StepError, Trace};
pub use monitor::MonitorDeps;
pub use runner::{LiveRun, RunError, Runner, RunnerDeps};
pub use schedule::{DailyAt, ScheduleError, next_fire};
pub use template::Templates;
pub use trigger::{ArmCtx, Location, NextSlot, TriggerEvent};
pub use vars::Vars;
