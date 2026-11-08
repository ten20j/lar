//! Lar's schedule math, timer loop and automation runner.

pub mod runner;
pub mod schedule;
pub mod template;

pub use runner::{RunError, Runner, RunnerDeps};
pub use schedule::{DailyAt, ScheduleError, next_fire};
