//! The operator's settings. Defaults and ranges are in `schemas/settings.json`
//! and are applied by `RustHost`.

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Settings {
    pub max_connections: u32,
    pub max_connections_per_circuit: u32,
    pub max_circuits: u32,
    pub first_byte_timeout_secs: u64,
    pub idle_timeout_secs: u64,
}
