//! The real [`Stick`]: `lar_zwave::Controller` on a serial port.

use std::sync::Arc;

use async_trait::async_trait;
use lar_zwave::security::SystemRandom;
use lar_zwave::{Controller, ControllerConfig, Error, NodeStats};

use crate::{Control, Opened, Stick};

/// Opens the configured port with the real driver.
pub struct RealStick {
    cfg: ControllerConfig,
}

impl RealStick {
    /// A stick that opens `cfg.port` each time `open` is called.
    pub fn new(cfg: ControllerConfig) -> Self {
        Self { cfg }
    }
}

#[async_trait]
impl Stick for RealStick {
    async fn open(&self) -> Result<Opened, Error> {
        let (controller, events) =
            Controller::open(self.cfg.clone(), Arc::new(SystemRandom)).await?;
        Ok(Opened {
            info: controller.info(),
            events,
            control: Arc::new(RealControl { controller }),
        })
    }
}

struct RealControl {
    controller: Controller,
}

#[async_trait]
impl Control for RealControl {
    async fn stats(&self) -> Vec<NodeStats> {
        self.controller.stats().await
    }

    async fn soft_reset(&self) -> Result<(), Error> {
        self.controller.soft_reset().await
    }

    async fn close(&self) {
        self.controller.close().await;
    }
}
