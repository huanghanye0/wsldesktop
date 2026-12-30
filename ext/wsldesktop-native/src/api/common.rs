//! Shared key/value DTO used by config snapshots and WSLC run options.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

/// Key/value pair for environment variables or labels.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct KeyValueEntry {
    /// Entry key.
    pub key: String,
    /// Entry value.
    pub value: String,
}
