//! The config loader. Stub: card C implements it.

use std::path::Path;

use crate::model::{Config, ConfigErrors};

/// Reads and checks a config directory, collecting every error.
pub fn load(_dir: &Path) -> Result<Config, ConfigErrors> {
    todo!("card C")
}
