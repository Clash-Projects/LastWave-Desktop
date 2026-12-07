//! Pure-JSON Ultra Customization Engine & plugin host for LastWave Desktop.

pub mod ui_schema;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub permissions: Vec<String>,
}

#[derive(Default)]
pub struct PluginHost {
    pub loaded: Vec<PluginManifest>,
}

impl PluginHost {
    pub fn new() -> Self {
        Self::default()
    }
}
