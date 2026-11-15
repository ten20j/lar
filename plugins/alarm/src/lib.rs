//! The alarm integration (Phase 7 plan): a Home Assistant style `alarm_control_panel` and an
//! auto-arm switch. It owns the states, delays, sensor watching and persistence; the siren and
//! the pushes are automations (D97).
//!
//! Card F0 wrote the entity ids and `setup`; card AP writes `run` and `call`.

use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, ActionDesc, Ctx, EntityDesc, Integration, PluginConfig, PluginError, Setup,
};

pub mod config;
pub mod machine;

pub use config::{AlarmConfig, Mode, ModeConfig, OpenPolicy, SensorConfig};
pub use machine::{Input, Machine, Outcome, Phase, Reading, View};

/// The entity actions the plugin declares in `setup` (section 5.5): five on the panel, two on the
/// auto-arm switch.
pub const ENTITY_ACTIONS: &[(&str, &str)] = &[
    ("alarm_control_panel", "alarm_arm_home"),
    ("alarm_control_panel", "alarm_arm_away"),
    ("alarm_control_panel", "alarm_arm_night"),
    ("alarm_control_panel", "alarm_disarm"),
    ("alarm_control_panel", "alarm_trigger"),
    ("switch", "turn_on"),
    ("switch", "turn_off"),
];

/// The alarm plugin; `setup` fills in the config.
#[derive(Default)]
pub struct Alarm {
    config: Option<AlarmConfig>,
}

#[async_trait]
impl Integration for Alarm {
    fn domain(&self) -> &'static str {
        "alarm"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(AlarmConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let cfg: AlarmConfig = config.parse()?;
        cfg.validate().map_err(PluginError::Config)?;
        let entities = vec![
            EntityDesc {
                id: cfg.entity_id(),
                name: Some(cfg.name.clone()),
            },
            EntityDesc {
                id: cfg.switch_id(),
                name: Some(format!("{} auto-arm", cfg.name)),
            },
        ];
        let actions = ENTITY_ACTIONS
            .iter()
            .map(|(domain, name)| ActionDesc::entity(domain, name))
            .collect();
        self.config = Some(cfg);
        Ok(Setup { entities, actions })
    }

    async fn call(&self, _ctx: &Ctx, _call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card AP")
    }
}
