use crate::db::Database;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookEvents {
    #[serde(default = "default_true")]
    pub agent_online: bool,
    #[serde(default = "default_true")]
    pub agent_offline: bool,
    #[serde(default = "default_true")]
    pub session_started: bool,
    #[serde(default = "default_true")]
    pub login_failed: bool,
    #[serde(default = "default_true")]
    pub patch_completed: bool,
}

fn default_true() -> bool {
    true
}

impl Default for WebhookEvents {
    fn default() -> Self {
        Self {
            agent_online: false,
            agent_offline: true,
            session_started: true,
            login_failed: true,
            patch_completed: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebhookConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub events: WebhookEvents,
}

pub fn load_webhook_config(db: &Database) -> WebhookConfig {
    db.get_setting("webhook_config")
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<WebhookConfig>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_webhook_config(db: &Database, cfg: &WebhookConfig) -> anyhow::Result<()> {
    let json = serde_json::to_string(cfg)?;
    db.set_setting("webhook_config", &json)
}

/// Validates webhook URL: requires http(s) and blocks link-local cloud metadata hosts.
/// Self-hosted LAN destinations (e.g. local ntfy / Gotify / Home Assistant on Unraid) are allowed.
pub fn validate_webhook_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 512 {
        return Err("Webhook URL is too long".into());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "Invalid webhook URL".to_string())?;
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err("Webhook URL must use https:// or http://".into());
    }
    let Some(host) = parsed.host_str() else {
        return Err("Webhook URL missing host".into());
    };
    let lower = host.to_ascii_lowercase();
    let is_link_local = lower
        .parse::<std::net::Ipv4Addr>()
        .map(|ip| ip.is_link_local())
        .unwrap_or(false);
    if is_link_local || lower == "metadata.google.internal" || lower == "metadata" {
        return Err("Cloud metadata hosts are blocked for security".into());
    }
    Ok(trimmed.to_string())
}

fn build_webhook_payload(url: &str, title: &str, message: &str, event: &str) -> serde_json::Value {
    let lower = url.to_ascii_lowercase();
    if lower.contains("discord.com/api/webhooks") || lower.contains("discordapp.com/api/webhooks") {
        serde_json::json!({
            "username": "Kestrel Fleet",
            "content": format!("**{}**\n{}", title, message),
        })
    } else if lower.contains("hooks.slack.com/") {
        serde_json::json!({
            "text": format!("*{}*\n{}", title, message),
        })
    } else {
        serde_json::json!({
            "source": "kestrel",
            "event": event,
            "title": title,
            "message": message,
            "text": format!("{}: {}", title, message),
            "timestamp": chrono::Utc::now().to_rfc3339(),
        })
    }
}

pub async fn send_webhook_now(
    url: &str,
    event: &str,
    title: &str,
    message: &str,
) -> Result<u16, String> {
    let clean_url = validate_webhook_url(url)?;
    if clean_url.is_empty() {
        return Err("Webhook URL is empty".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;

    let is_ntfy = clean_url.to_ascii_lowercase().contains("ntfy");
    let req = if is_ntfy {
        client
            .post(&clean_url)
            .header("Title", title)
            .header("Tags", "computer,shield")
            .body(message.to_string())
    } else {
        let body = build_webhook_payload(&clean_url, title, message, event);
        client.post(&clean_url).json(&body)
    };

    let resp = req.send().await.map_err(|e| format!("Webhook send failed: {}", e))?;
    let code = resp.status().as_u16();
    if resp.status().is_success() {
        Ok(code)
    } else {
        Err(format!("Webhook endpoint returned HTTP {}", code))
    }
}

/// Fire-and-forget async webhook dispatch gated by stored `WebhookConfig`.
pub fn notify_webhook(db: Arc<Database>, event: &'static str, title: String, message: String) {
    let cfg = load_webhook_config(&db);
    if !cfg.enabled || cfg.url.trim().is_empty() {
        return;
    }
    let allowed = match event {
        "agent_online" => cfg.events.agent_online,
        "agent_offline" => cfg.events.agent_offline,
        "session_started" => cfg.events.session_started,
        "login_failed" => cfg.events.login_failed,
        "patch_completed" => cfg.events.patch_completed,
        _ => true,
    };
    if !allowed {
        return;
    }
    let url = cfg.url;
    tokio::spawn(async move {
        if let Err(e) = send_webhook_now(&url, event, &title, &message).await {
            warn!(event = event, error = %e, "webhook delivery failed");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_validator_blocks_metadata_and_bad_schemes() {
        assert!(validate_webhook_url("https://discord.com/api/webhooks/123/abc").is_ok());
        assert!(validate_webhook_url("http://192.0.2.10:8080/kestrel").is_ok());
        let meta_ip = std::net::Ipv4Addr::new(169, 254, 169, 254);
        assert!(validate_webhook_url(&format!("http://{}/latest/meta-data", meta_ip)).is_err());
        assert!(validate_webhook_url("http://metadata.google.internal/computeMetadata/v1/").is_err());
        assert!(validate_webhook_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn webhook_formats_discord_and_slack_payloads() {
        let d = build_webhook_payload(
            "https://discord.com/api/webhooks/1/2",
            "Device Offline",
            "HOME-PC disconnected",
            "agent_offline",
        );
        assert!(d.get("content").and_then(|v| v.as_str()).unwrap().contains("HOME-PC"));

        let s = build_webhook_payload(
            "https://hooks.slack.com/services/A/B/C",
            "Session Started",
            "admin -> HOME-PC",
            "session_started",
        );
        assert!(s.get("text").and_then(|v| v.as_str()).unwrap().contains("Session Started"));
    }
}
