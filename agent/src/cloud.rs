//! HTTPS client for the GlassNet cloud API (agent endpoints only).

use crate::config;
use crate::probe::friendly_reqwest;
use crate::service::{ProbeResult, ServiceConfig};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// Network failure, timeout, 5xx or 429: retry with backoff.
    Transient(String),
    /// The cloud answered and refused: 401 (token), 402 (Pro ended), 400 (bad request), ...
    Rejected { status: u16, message: String },
}

#[derive(Debug, Serialize)]
pub struct PairRequest<'a> {
    pub code: &'a str,
    pub name: &'a str,
    pub os: &'a str,
    pub version: &'a str,
}

#[derive(Debug, Deserialize)]
pub struct PairReply {
    pub agent_id: String,
    pub name: String,
    pub token: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub interval_secs: u64,
}

#[derive(Debug, Serialize)]
pub struct CheckinBody {
    pub version: String,
    pub uptime: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_ip_seen: Option<String>,
    pub services: Vec<ProbeResult>,
}

#[derive(Debug, Deserialize)]
pub struct CheckinReply {
    #[serde(default)]
    pub interval_secs: u64,
    #[serde(default)]
    pub services: Vec<ServiceConfig>,
}

pub struct Client {
    http: reqwest::blocking::Client,
    base: String,
}

impl Client {
    pub fn new(server: &str) -> Result<Client, String> {
        let base = config::validate_server(server)?;
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("GlassNet-Agent/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("cannot start HTTPS client: {e}"))?;
        Ok(Client { http, base })
    }

    pub fn pair(&self, req: &PairRequest) -> Result<PairReply, ApiError> {
        let resp = self.post_json(&format!("{}/v1/agents/pair", self.base), None, req)?;
        read_json(resp)
    }

    pub fn checkin(&self, token: &str, body: &CheckinBody) -> Result<CheckinReply, ApiError> {
        let resp = self.post_json(
            &format!("{}/v1/agents/checkin", self.base),
            Some(token),
            body,
        )?;
        read_json(resp)
    }

    fn post_json<T: Serialize>(
        &self,
        url: &str,
        bearer: Option<&str>,
        body: &T,
    ) -> Result<reqwest::blocking::Response, ApiError> {
        let payload = serde_json::to_vec(body).map_err(|e| ApiError::Rejected {
            status: 0,
            message: e.to_string(),
        })?;
        let mut req = self
            .http
            .post(url)
            .header("Content-Type", "application/json")
            .body(payload);
        if let Some(t) = bearer {
            req = req.bearer_auth(t);
        }
        let resp = req
            .send()
            .map_err(|e| ApiError::Transient(friendly_reqwest(&e)))?;
        let status = resp.status().as_u16();
        if status == 429 || status >= 500 {
            return Err(ApiError::Transient(format!("cloud answered HTTP {status}")));
        }
        if !(200..300).contains(&status) {
            let mut text = String::new();
            let _ = (&mut { resp }).take(4096).read_to_string(&mut text);
            return Err(ApiError::Rejected {
                status,
                message: detail_of(&text, status),
            });
        }
        Ok(resp)
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(
    resp: reqwest::blocking::Response,
) -> Result<T, ApiError> {
    let status = resp.status().as_u16();
    let mut text = String::new();
    (&mut { resp })
        .take(256 * 1024)
        .read_to_string(&mut text)
        .map_err(|e| ApiError::Transient(e.to_string()))?;
    serde_json::from_str(&text).map_err(|_| ApiError::Rejected {
        status,
        message: "unexpected reply from the cloud".into(),
    })
}

/// FastAPI errors look like {"detail": "..."}. Anything else gets the status code.
fn detail_of(text: &str, status: u16) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("detail").and_then(|d| d.as_str()).map(String::from))
        .unwrap_or_else(|| format!("HTTP {status}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_detail_is_extracted() {
        assert_eq!(
            detail_of(r#"{"detail":"GlassNet Pro has ended."}"#, 402),
            "GlassNet Pro has ended."
        );
        assert_eq!(detail_of("<html>", 404), "HTTP 404");
    }

    #[test]
    fn checkin_body_matches_the_api() {
        let body = CheckinBody {
            version: "1.0.0".into(),
            uptime: 7,
            public_ip_seen: None,
            services: vec![
                ProbeResult::up("s1", 3.5),
                ProbeResult::down("s2", "timed out"),
            ],
        };
        let v: serde_json::Value = serde_json::to_value(&body).unwrap();
        assert!(v.get("public_ip_seen").is_none());
        assert_eq!(v["services"][0]["latency_ms"], 3.5);
        assert_eq!(v["services"][1]["ok"], false);
        assert_eq!(v["services"][1]["detail"], "timed out");
    }

    #[test]
    fn checkin_reply_accepts_service_config() {
        let text = r#"{"ok":true,"interval_secs":60,"services":[{"id":"a","name":"Jellyfin","preset":"jellyfin",
                       "kind":null,"scheme":null,"target":"192.168.1.20","port":null,"path":null,
                       "expect_status":null,"keyword":null,"insecure":false}]}"#;
        let r: CheckinReply = serde_json::from_str(text).unwrap();
        assert_eq!(r.interval_secs, 60);
        assert_eq!(r.services[0].preset.as_deref(), Some("jellyfin"));
    }

    #[test]
    fn plain_http_server_refused_unless_loopback() {
        assert!(Client::new("http://glassnet-api.lovea.io").is_err());
        assert!(Client::new("https://glassnet-api.lovea.io").is_ok());
    }
}
