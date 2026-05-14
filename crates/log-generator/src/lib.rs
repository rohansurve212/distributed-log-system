use chrono::Utc;
use dls_common::{HttpMethod, LogEntry, Severity};
use rand::rngs::SmallRng;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use std::net::{IpAddr, Ipv4Addr};

/// Realistic distributions for generating log entries.
/// Weights are tuned to match real-world web server traffic patterns.
pub struct LogGenerator {
    rng: SmallRng,
    source: String,
    paths: Vec<(String, u32)>,
    methods: Vec<(HttpMethod, u32)>,
    status_codes: Vec<(u16, u32)>,
    user_agents: Vec<String>,
    referrers: Vec<String>,
}

impl LogGenerator {
    /// Create a new generator with realistic defaults.
    /// Uses SmallRng for speed — this is not cryptographic.
    pub fn new(source: impl Into<String>) -> Self {
        Self::with_seed(source, rand::random())
    }

    /// Create a generator with a fixed seed for reproducible output.
    pub fn with_seed(source: impl Into<String>, seed: u64) -> Self {
        Self {
            rng: SmallRng::seed_from_u64(seed),
            source: source.into(),
            paths: vec![
                ("/".into(), 20),
                ("/index.html".into(), 15),
                ("/api/v1/users".into(), 12),
                ("/api/v1/products".into(), 10),
                ("/api/v1/orders".into(), 8),
                ("/api/v1/auth/login".into(), 6),
                ("/api/v1/auth/logout".into(), 3),
                ("/api/v1/search".into(), 7),
                ("/api/v1/health".into(), 5),
                ("/static/css/main.css".into(), 4),
                ("/static/js/app.js".into(), 4),
                ("/static/images/logo.png".into(), 3),
                ("/favicon.ico".into(), 3),
                ("/robots.txt".into(), 2),
                ("/api/v1/admin/config".into(), 1),
                ("/api/v1/webhooks".into(), 2),
                ("/api/v1/reports/daily".into(), 1),
            ],
            methods: vec![
                (HttpMethod::Get, 65),
                (HttpMethod::Post, 18),
                (HttpMethod::Put, 7),
                (HttpMethod::Delete, 4),
                (HttpMethod::Patch, 3),
                (HttpMethod::Head, 2),
                (HttpMethod::Options, 1),
            ],
            status_codes: vec![
                (200, 60),
                (201, 5),
                (204, 3),
                (301, 4),
                (302, 3),
                (304, 8),
                (400, 4),
                (401, 3),
                (403, 2),
                (404, 5),
                (429, 1),
                (500, 2),
                (502, 1),
                (503, 1),
            ],
            user_agents: vec![
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36".into(),
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36".into(),
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36".into(),
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:121.0) Gecko/20100101 Firefox/121.0".into(),
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.2 Safari/605.1.15".into(),
                "Mozilla/5.0 (iPhone; CPU iPhone OS 17_2 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.2 Mobile/15E148 Safari/604.1".into(),
                "curl/8.4.0".into(),
                "python-requests/2.31.0".into(),
                "Go-http-client/2.0".into(),
                "Apache-HttpClient/4.5.14".into(),
            ],
            referrers: vec![
                "-".into(),
                "-".into(),
                "-".into(),
                "https://www.google.com/".into(),
                "https://www.google.com/search?q=example".into(),
                "https://example.com/".into(),
                "https://example.com/products".into(),
                "https://github.com/".into(),
                "https://t.co/abc123".into(),
            ],
        }
    }

    /// Generate a single random log entry.
    pub fn generate(&mut self) -> LogEntry {
        let client_ip = random_ip(&mut self.rng);
        let method = weighted_choice(&mut self.rng, &self.methods);
        let path = weighted_choice_string(&mut self.rng, &self.paths);
        let status_code = weighted_choice(&mut self.rng, &self.status_codes);
        let severity = severity_from_status(status_code);
        let response_size = random_response_size(&mut self.rng, status_code);
        let duration_us = random_duration(&mut self.rng, status_code);
        let user_agent = self.user_agents.choose(&mut self.rng).unwrap().clone();
        let referrer = self.referrers.choose(&mut self.rng).unwrap().clone();

        let message = format!("{method} {path} HTTP/1.1 - {status_code}");

        LogEntry {
            timestamp: Utc::now(),
            severity,
            message,
            source: self.source.clone(),
            client_ip: Some(client_ip),
            method: Some(method),
            path: Some(path),
            status_code: Some(status_code),
            response_size: Some(response_size),
            user_agent: Some(user_agent),
            referrer: Some(referrer),
            duration_us: Some(duration_us),
            user: None,
        }
    }

    /// Generate a batch of log entries.
    pub fn generate_batch(&mut self, count: usize) -> Vec<LogEntry> {
        (0..count).map(|_| self.generate()).collect()
    }
}

// --- Free functions that take &mut rng, avoiding borrow conflicts ---

fn random_ip(rng: &mut SmallRng) -> IpAddr {
    let octet1: u8 = if rng.gen_bool(0.3) {
        if rng.gen_bool(0.5) {
            10
        } else {
            192
        }
    } else {
        loop {
            let o: u8 = rng.gen_range(1..=254);
            if o != 10 && o != 127 {
                break o;
            }
        }
    };

    let octet2: u8 = if octet1 == 192 { 168 } else { rng.gen() };
    let octet3: u8 = rng.gen();
    let octet4: u8 = rng.gen_range(1..=254);

    IpAddr::V4(Ipv4Addr::new(octet1, octet2, octet3, octet4))
}

fn weighted_choice<T: Copy>(rng: &mut SmallRng, choices: &[(T, u32)]) -> T {
    let total: u32 = choices.iter().map(|(_, w)| w).sum();
    let mut pick = rng.gen_range(0..total);
    for (item, weight) in choices {
        if pick < *weight {
            return *item;
        }
        pick -= weight;
    }
    choices.last().unwrap().0
}

fn weighted_choice_string(rng: &mut SmallRng, choices: &[(String, u32)]) -> String {
    let total: u32 = choices.iter().map(|(_, w)| w).sum();
    let mut pick = rng.gen_range(0..total);
    for (item, weight) in choices {
        if pick < *weight {
            return item.clone();
        }
        pick -= weight;
    }
    choices.last().unwrap().0.clone()
}

fn severity_from_status(status: u16) -> Severity {
    match status {
        200..=299 => Severity::Info,
        300..=399 => Severity::Info,
        400..=499 => Severity::Warn,
        500..=599 => Severity::Error,
        _ => Severity::Debug,
    }
}

fn random_response_size(rng: &mut SmallRng, status: u16) -> u64 {
    match status {
        204 | 304 => 0,
        301 | 302 => rng.gen_range(0..=256),
        200..=299 => rng.gen_range(128..=65_536),
        400..=499 => rng.gen_range(64..=2_048),
        500..=599 => rng.gen_range(128..=4_096),
        _ => rng.gen_range(0..=1_024),
    }
}

fn random_duration(rng: &mut SmallRng, status: u16) -> u64 {
    match status {
        200 | 204 | 301 | 302 | 304 => rng.gen_range(500..=50_000),
        201 | 400..=404 => rng.gen_range(5_000..=200_000),
        429 | 500..=599 => rng.gen_range(50_000..=5_000_000),
        _ => rng.gen_range(1_000..=100_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_produces_valid_entry() {
        let mut gen = LogGenerator::with_seed("test-server", 42);
        let entry = gen.generate();

        assert_eq!(entry.source, "test-server");
        assert!(entry.client_ip.is_some());
        assert!(entry.method.is_some());
        assert!(entry.path.is_some());
        assert!(entry.status_code.is_some());
        assert!(entry.response_size.is_some());
        assert!(entry.user_agent.is_some());
    }

    #[test]
    fn test_deterministic_with_seed() {
        let mut gen1 = LogGenerator::with_seed("test", 42);
        let mut gen2 = LogGenerator::with_seed("test", 42);

        let entry1 = gen1.generate();
        let entry2 = gen2.generate();

        assert_eq!(entry1.client_ip, entry2.client_ip);
        assert_eq!(entry1.method, entry2.method);
        assert_eq!(entry1.path, entry2.path);
        assert_eq!(entry1.status_code, entry2.status_code);
    }

    #[test]
    fn test_generate_batch() {
        let mut gen = LogGenerator::with_seed("test", 42);
        let batch = gen.generate_batch(100);
        assert_eq!(batch.len(), 100);
    }

    #[test]
    fn test_apache_format_is_parseable() {
        let mut gen = LogGenerator::with_seed("test", 42);
        let entry = gen.generate();
        let line = entry.to_apache_combined();

        assert!(line.contains("HTTP/1.1"));
        assert!(line.contains('['));
        assert!(line.contains(']'));
        let quote_count = line.matches('"').count();
        assert_eq!(quote_count, 6, "Expected 6 quotes in: {line}");
    }

    #[test]
    fn test_status_distribution_is_realistic() {
        let mut gen = LogGenerator::with_seed("test", 42);
        let entries = gen.generate_batch(10_000);

        let success_count = entries
            .iter()
            .filter(|e| matches!(e.status_code, Some(200..=299)))
            .count();
        let error_count = entries
            .iter()
            .filter(|e| matches!(e.status_code, Some(500..=599)))
            .count();

        assert!(
            success_count > 5000 && success_count < 8000,
            "Expected ~68% success, got {success_count}/10000"
        );
        assert!(
            error_count > 100 && error_count < 800,
            "Expected ~4% errors, got {error_count}/10000"
        );
    }

    #[test]
    fn test_severity_matches_status() {
        let mut gen = LogGenerator::with_seed("test", 42);
        for _ in 0..1000 {
            let entry = gen.generate();
            match entry.status_code.unwrap() {
                200..=399 => assert_eq!(entry.severity, Severity::Info),
                400..=499 => assert_eq!(entry.severity, Severity::Warn),
                500..=599 => assert_eq!(entry.severity, Severity::Error),
                _ => {}
            }
        }
    }

    #[test]
    fn test_all_ips_are_valid() {
        let mut gen = LogGenerator::with_seed("test", 42);
        for _ in 0..1000 {
            let entry = gen.generate();
            if let Some(IpAddr::V4(ip)) = entry.client_ip {
                assert_ne!(ip.octets()[0], 0, "First octet should not be 0");
                assert_ne!(ip.octets()[0], 127, "Should not generate loopback");
                assert_ne!(ip.octets()[3], 0, "Last octet should not be 0");
            }
        }
    }

    #[test]
    fn test_generation_speed() {
        let mut gen = LogGenerator::with_seed("perf-test", 42);
        let start = std::time::Instant::now();
        let count = 100_000;

        for _ in 0..count {
            let _ = gen.generate();
        }

        let elapsed = start.elapsed();
        let rate = count as f64 / elapsed.as_secs_f64();

        assert!(
            rate > 100_000.0,
            "Generation too slow: {:.0} entries/sec (need >100K)",
            rate
        );
        eprintln!("Generation speed: {:.0} entries/sec", rate);
    }
}
