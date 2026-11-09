//! Lar's configuration model and loader (Phase 1 plan section 5.5).

pub mod duration;
pub mod history;
pub mod load;
pub mod model;
mod parse;
pub mod secrets;
pub mod write;

pub use history::{EntityRule, HistoryConfig, KeepRaw};
pub use load::{load, load_automation_file, load_plugin, load_plugin_text, load_script_file};
pub use model::{
    ApiConfig, Automation, Common, Condition, Config, ConfigError, ConfigErrors, DurationSpec,
    Field, LarConfig, Mode, MonitorConfig, OneOrMany, Script, Step, StepKind, StoreConfig,
    SunEvent, Trigger,
};
pub use write::{
    PluginFile, UI_HEADER, WriteError, plugin_file, render_ui_plugin_file, set_secrets,
    write_plugin_file,
};
