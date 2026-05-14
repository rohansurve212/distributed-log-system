use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::IpAddr;

/// Severity level for log entries, following syslog conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Severity {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Severity::Trace => write!(f, "TRACE"),
            Severity::Debug => write!(f, "DEBUG"),
            Severity::Info => write!(f, "INFO"),
            Severity::Warn => write!(f, "WARN"),
            Severity::Error => write!(f, "ERROR"),
            Severity::Fatal => write!(f, "FATAL"),
        }
    }
}

/// HTTP methods for access log entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Patch,
    Head,
    Options,
}

impl fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpMethod::Get => write!(f, "GET"),
            HttpMethod::Post => write!(f, "POST"),
            HttpMethod::Put => write!(f, "PUT"),
            HttpMethod::Delete => write!(f, "DELETE"),
            HttpMethod::Patch => write!(f, "PATCH"),
            HttpMethod::Head => write!(f, "HEAD"),
            HttpMethod::Options => write!(f, "OPTIONS"),
        }
    }
}

/// A structured log entry — the core data model for the entire system.
///
/// This can represent either an access log (HTTP request) or an application log.
/// Fields that are specific to access logs (method, path, status_code, etc.)
/// are optional so the same struct works for all log types.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    /// When the event occurred
    pub timestamp: DateTime<Utc>,

    /// Severity / log level
    pub severity: Severity,

    /// Human-readable log message
    pub message: String,

    /// Source hostname or service name
    pub source: String,

    /// Client IP address (for access logs)
    pub client_ip: Option<IpAddr>,

    /// HTTP method (for access logs)
    pub method: Option<HttpMethod>,

    /// Request path (for access logs)
    pub path: Option<String>,

    /// HTTP status code (for access logs)
    pub status_code: Option<u16>,

    /// Response body size in bytes (for access logs)
    pub response_size: Option<u64>,

    /// User agent string (for access logs)
    pub user_agent: Option<String>,

    /// Referrer URL (for access logs)
    pub referrer: Option<String>,

    /// Request duration in microseconds
    pub duration_us: Option<u64>,

    /// Authenticated user (for access logs, typically "-")
    pub user: Option<String>,
}

impl LogEntry {
    /// Format as Apache Combined Log Format:
    /// `{ip} - {user} [{timestamp}] "{method} {path} HTTP/1.1" {status} {size} "{referrer}" "{user_agent}"`
    pub fn to_apache_combined(&self) -> String {
        let ip = self
            .client_ip
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "-".to_string());
        let user = self.user.as_deref().unwrap_or("-");
        let timestamp = self.timestamp.format("%d/%b/%Y:%H:%M:%S %z");
        let method = self
            .method
            .map(|m| m.to_string())
            .unwrap_or_else(|| "-".to_string());
        let path = self.path.as_deref().unwrap_or("/");
        let status = self.status_code.unwrap_or(0);
        let size = self
            .response_size
            .map(|s| s.to_string())
            .unwrap_or_else(|| "-".to_string());
        let referrer = self.referrer.as_deref().unwrap_or("-");
        let user_agent = self.user_agent.as_deref().unwrap_or("-");

        format!(
            "{ip} - {user} [{timestamp}] \"{method} {path} HTTP/1.1\" {status} {size} \"{referrer}\" \"{user_agent}\""
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn test_severity_display() {
        assert_eq!(Severity::Info.to_string(), "INFO");
        assert_eq!(Severity::Error.to_string(), "ERROR");
    }

    #[test]
    fn test_http_method_display() {
        assert_eq!(HttpMethod::Get.to_string(), "GET");
        assert_eq!(HttpMethod::Post.to_string(), "POST");
    }

    #[test]
    fn test_apache_combined_format() {
        let entry = LogEntry {
            timestamp: "2024-01-15T10:30:00Z".parse().unwrap(),
            severity: Severity::Info,
            message: "GET /index.html".to_string(),
            source: "webserver-01".to_string(),
            client_ip: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 100))),
            method: Some(HttpMethod::Get),
            path: Some("/index.html".to_string()),
            status_code: Some(200),
            response_size: Some(4523),
            user_agent: Some("Mozilla/5.0".to_string()),
            referrer: Some("https://example.com".to_string()),
            duration_us: Some(1500),
            user: None,
        };

        let formatted = entry.to_apache_combined();
        assert!(formatted.contains("192.168.1.100"));
        assert!(formatted.contains("GET /index.html HTTP/1.1"));
        assert!(formatted.contains("200"));
        assert!(formatted.contains("4523"));
        assert!(formatted.contains("Mozilla/5.0"));
    }

    #[test]
    fn test_log_entry_serialization_roundtrip() {
        let entry = LogEntry {
            timestamp: Utc::now(),
            severity: Severity::Warn,
            message: "test message".to_string(),
            source: "test-source".to_string(),
            client_ip: None,
            method: None,
            path: None,
            status_code: None,
            response_size: None,
            user_agent: None,
            referrer: None,
            duration_us: None,
            user: None,
        };

        let json = serde_json::to_string(&entry).unwrap();
        let deserialized: LogEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.severity, Severity::Warn);
        assert_eq!(deserialized.message, "test message");
    }
}
