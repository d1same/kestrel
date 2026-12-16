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
    #[serde(default = "default_true")]
    pub alert_triggered: bool,
    #[serde(default = "default_true")]
    pub alert_resolved: bool,
    #[serde(default = "default_true")]
    pub job_failed: bool,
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
            alert_triggered: true,
            alert_resolved: true,
            job_failed: true,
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

/// Returns true if an IP address is a cloud metadata, link-local, loopback, unspecified,
/// or IPv4-mapped IPv6 address targeting link-local/metadata ranges.
/// Private RFC1918 LAN IPv4 addresses (10.x, 172.16-31.x, 192.168.x) remain allowed for
/// self-hosted local ntfy / Gotify / Home Assistant webhooks.
pub fn is_blocked_webhook_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.octets() == [169, 254, 169, 254]
                || v4.octets() == [100, 100, 100, 200] // Alibaba Cloud metadata
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_webhook_ip(std::net::IpAddr::V4(mapped));
            }
            if let Some(compat) = v6.to_ipv4() {
                if !v6.is_loopback() && !v6.is_unspecified() {
                    return is_blocked_webhook_ip(std::net::IpAddr::V4(compat));
                }
            }
            let segs = v6.segments();
            let is_link_local_v6 = (segs[0] & 0xffc0) == 0xfe80;
            let is_aws_ec2_imds_v6 = segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254];
            v6.is_unspecified()
                || v6.is_multicast()
                || is_link_local_v6
                || is_aws_ec2_imds_v6
        }
    }
}

/// Validates webhook URL: requires http(s) and blocks cloud metadata hosts across IPv4, IPv6
/// (including IPv4-mapped IPv6, link-local fe80::/10, AWS fd00:ec2::254), and trailing-dot FQDNs.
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
    let clean_host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean_host.is_empty() {
        return Err("Webhook URL missing host".into());
    }
    if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        if is_blocked_webhook_ip(ip) {
            return Err("Cloud metadata and link-local hosts are blocked for security".into());
        }
    }
    if matches!(
        clean_host.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "instance-data.ec2.internal"
    ) || clean_host.ends_with(".metadata.google.internal")
    {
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
    let parsed = reqwest::Url::parse(&clean_url).map_err(|_| "Invalid webhook URL".to_string())?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "Webhook URL missing host".to_string())?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "Webhook URL missing port".to_string())?;

    // Resolve DNS before connecting, reject any blocked metadata/link-local IP, and pin the
    // validated socket addresses in reqwest so DNS rebinding cannot pivot to cloud IMDS.
    let resolved: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| format!("Webhook DNS lookup failed: {}", e))?
        .collect();
    if resolved.is_empty() {
        return Err("Webhook host did not resolve to any IP".into());
    }
    for sock in &resolved {
        if is_blocked_webhook_ip(sock.ip()) {
            return Err("Webhook host resolves to a blocked cloud metadata/link-local IP".into());
        }
    }

    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none());
    if host.parse::<std::net::IpAddr>().is_err() {
        builder = builder.resolve_to_addrs(&host, &resolved);
    }
    let client = builder
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;

fn sanitize_ntfy_title(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\u{2014}' | '\u{2013}' => out.push('-'),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201C}' | '\u{201D}' => out.push('"'),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            _ => {}
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        "Kestrel Alert".to_string()
    } else {
        trimmed.chars().take(180).collect()
    }
}

    let is_ntfy = clean_url.to_ascii_lowercase().contains("ntfy");
    let req = if is_ntfy {
        let safe_title = sanitize_ntfy_title(title);
        client
            .post(&clean_url)
            .header("Title", safe_title)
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

static WEBHOOK_SEM: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();

/// Fire-and-forget async webhook dispatch gated by stored `WebhookConfig` and a bounded concurrency
/// semaphore (max 4 in-flight HTTP/TLS deliveries) so fleet-wide disconnects never cause a task storm.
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
        "alert_triggered" => cfg.events.alert_triggered,
        "alert_resolved" => cfg.events.alert_resolved,
        "job_failed" => cfg.events.job_failed,
        _ => true,
    };
    if !allowed {
        return;
    }
    let sem = WEBHOOK_SEM
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4)))
        .clone();
    let Ok(permit) = sem.try_acquire_owned() else {
        return;
    };
    let url = cfg.url;
    tokio::spawn(async move {
        let _permit = permit;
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
        assert!(validate_webhook_url(&format!("http://[::ffff:{}]/latest/meta-data", meta_ip)).is_err());
        assert!(validate_webhook_url("http://[fd00:ec2::254]/latest/meta-data").is_err());
        assert!(validate_webhook_url("http://[fe80::1]/").is_err());
        assert!(validate_webhook_url("http://metadata.google.internal/computeMetadata/v1/").is_err());
        assert!(validate_webhook_url("http://metadata.google.internal./computeMetadata/v1/").is_err());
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
