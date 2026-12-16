//! A monitored service as the cloud sends it (and as `test-services` builds it from flags), plus the probe result the
//! agent reports back. Field names match the cloud API (`server/glassnet_cloud/agent.py`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ServiceConfig {
    pub id: String,
    pub name: String,
    pub preset: Option<String>,
    pub kind: Option<String>,
    pub scheme: Option<String>,
    pub target: String,
    pub port: Option<u16>,
    pub path: Option<String>,
    pub expect_status: Option<ExpectValue>,
    pub keyword: Option<String>,
    pub insecure: bool,
}

/// A status code (200) or a class ("2xx").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ExpectValue {
    Code(u16),
    Class(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeResult {
    pub id: String,
    pub ok: bool,
    pub latency_ms: Option<f64>,
    pub detail: Option<String>,
}

impl ProbeResult {
    pub fn up(id: &str, latency_ms: f64) -> Self {
        ProbeResult {
            id: id.into(),
            ok: true,
            latency_ms: Some(latency_ms),
            detail: None,
        }
    }

    pub fn down(id: &str, detail: impl Into<String>) -> Self {
        ProbeResult {
            id: id.into(),
            ok: false,
            latency_ms: None,
            detail: Some(detail.into()),
        }
    }
}
