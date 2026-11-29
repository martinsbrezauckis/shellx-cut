//! Bounded, machine-local diagnostics from the application document.
use axum::{http::StatusCode, Json};
use serde::Deserialize;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const LIMIT: usize = 20;
const FIELD_LIMIT: usize = 256;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Violation {
    violated_directive: String,
    effective_directive: String,
    #[serde(rename = "blockedURI")]
    blocked_uri: String,
    source_file: String,
    line_number: u32,
    column_number: u32,
    disposition: String,
}

fn clean(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_control() && *c != '\u{2028}' && *c != '\u{2029}')
        .take(FIELD_LIMIT)
        .collect()
}

// A malformed or non-HTTP URL is not safe to serialize. CSP's special values
// are useful without disclosing URL credentials, opaque payloads or fragments.
fn directive(input: &str) -> String {
    if input.len() > FIELD_LIMIT
        || !input
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return "[redacted]".into();
    }
    input.to_owned()
}

fn safe_url(input: &str) -> String {
    let input: String = input
        .chars()
        .filter(|c| !c.is_control() && *c != '\u{2028}' && *c != '\u{2029}')
        .collect();
    let value = input.split(['?', '#']).next().unwrap_or_default();
    if matches!(
        value,
        "" | "inline" | "eval" | "wasm-eval" | "self" | "data" | "blob"
    ) {
        return value.to_owned();
    }
    let Some((scheme, remainder)) = value.split_once("://") else {
        return "[redacted]".into();
    };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return "[redacted]".into();
    }
    let (authority, path) = remainder
        .split_once('/')
        .map_or((remainder, ""), |(a, p)| (a, p));
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
    {
        return "[redacted]".into();
    }
    let path = match path {
        "" => "/",
        "manual.html" => "/manual.html",
        _ => "/…",
    };
    clean(&format!("{scheme}://{host}{path}"))
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Source {
    Desktop,
    #[default]
    LocalPage,
}
impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Desktop => "from the desktop window",
            Self::LocalPage => "from a local page (not the app window)",
        }
    }
}

fn record_key(v: &Violation) -> String {
    format!("violated_directive={:?} effective_directive={:?} blocked_uri={:?} source_file={:?} line={} column={} disposition={:?}",
        directive(&v.violated_directive), directive(&v.effective_directive), safe_url(&v.blocked_uri), safe_url(&v.source_file), v.line_number, v.column_number,
        match v.disposition.as_str() { "enforce" | "report" => v.disposition.as_str(), _ => "[redacted]" })
}

// The 20-line sliding limit includes the one overflow notice. Reserving the
// twentieth slot ensures that notice itself cannot exceed the limit.
const WINDOW: Duration = Duration::from_secs(60);
struct Gate {
    source: Source,
    lines: VecDeque<Instant>,
    seen: HashMap<String, (Instant, u32)>,
    drop_notice: bool,
}
impl Default for Gate {
    fn default() -> Self {
        Self {
            source: Source::LocalPage,
            lines: VecDeque::new(),
            seen: HashMap::new(),
            drop_notice: false,
        }
    }
}
impl Gate {
    fn line(&mut self, now: Instant, message: String) -> Option<String> {
        while self
            .lines
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= WINDOW)
        {
            self.lines.pop_front();
        }
        if self.lines.len() < LIMIT - 1 {
            self.lines.push_back(now);
            self.drop_notice = false;
            Some(message)
        } else if !self.drop_notice && self.lines.len() < LIMIT {
            self.lines.push_back(now);
            self.drop_notice = true;
            Some(format!(
                "Content Security Policy violation {}: further violations are being dropped",
                self.source.label()
            ))
        } else {
            None
        }
    }
    fn expire(&mut self, now: Instant, all: bool) -> Vec<String> {
        let expired: Vec<_> = self
            .seen
            .iter()
            .filter(|(_, (start, _))| all || now.saturating_duration_since(*start) >= WINDOW)
            .map(|(key, _)| key.clone())
            .collect();
        let mut result = Vec::new();
        for key in expired {
            if let Some((_, count)) = self.seen.remove(&key) {
                if count > 1 {
                    if let Some(line) = self.line(
                        now,
                        format!(
                            "Content Security Policy violation {}: {key} count={count} (summary)",
                            self.source.label()
                        ),
                    ) {
                        result.push(line);
                    }
                }
            }
        }
        result
    }
    fn receive(&mut self, key: String, now: Instant) -> Vec<String> {
        let mut result = self.expire(now, false);
        if let Some((_, count)) = self.seen.get_mut(&key) {
            *count = count.saturating_add(1);
        } else if let Some(line) = self.line(
            now,
            format!(
                "Content Security Policy violation {}: {key} count=1",
                self.source.label()
            ),
        ) {
            if !line.contains("further violations are being dropped") {
                self.seen.insert(key, (now, 1));
            }
            result.push(line);
        }
        result
    }
}
#[derive(Default)]
struct DiagnosticGates {
    desktop: Gate,
    local: Gate,
}
impl DiagnosticGates {
    fn receive(&mut self, record: &Violation, source: Source, now: Instant) -> Vec<String> {
        let gate = match source {
            Source::Desktop => &mut self.desktop,
            Source::LocalPage => &mut self.local,
        };
        gate.source = source;
        gate.receive(record_key(record), now)
    }
    fn expire(&mut self, now: Instant, all: bool) -> Vec<String> {
        let mut lines = self.desktop.expire(now, all);
        lines.extend(self.local.expire(now, all));
        lines
    }
}
static GATES: OnceLock<Mutex<DiagnosticGates>> = OnceLock::new();
fn gates() -> &'static Mutex<DiagnosticGates> {
    GATES.get_or_init(|| Mutex::new(DiagnosticGates::default()))
}
fn emit(lines: Vec<String>) {
    for line in lines {
        tracing::warn!("{line}");
    }
}
pub(crate) fn flush() {
    if let Ok(mut gates) = gates().lock() {
        emit(gates.expire(Instant::now(), true));
    }
}
pub(crate) fn start_timer() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            if let Ok(mut gates) = gates().lock() {
                emit(gates.expire(Instant::now(), false));
            }
        }
    })
}
pub(crate) fn receive_from_socket(v: Violation, desktop: bool) {
    let source = if desktop {
        Source::Desktop
    } else {
        Source::LocalPage
    };
    if let Ok(mut gates) = gates().lock() {
        emit(gates.receive(&v, source, Instant::now()));
    }
}
pub(crate) async fn receive(Json(v): Json<Violation>) -> StatusCode {
    receive_from_socket(v, false);
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_sanitizes_and_strips_secrets() {
        assert_eq!(clean("a\nb\r\u{2028}c"), "abc");
        assert_eq!(directive("img-src?secret=1"), "[redacted]");
        assert_eq!(clean(&"x".repeat(300)).len(), FIELD_LIMIT);
        assert_eq!(
            safe_url("https://user:password@example.test/a?token=secret#frag"),
            "https://example.test/…"
        );
        assert_eq!(safe_url("data:text/plain,secret"), "[redacted]");
    }
    #[test]
    fn deduplicates_and_summarizes_on_expiry_and_shutdown() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.receive("same".into(), now).len(), 1);
        assert!(gate.receive("same".into(), now).is_empty());
        assert!(gate.receive("same".into(), now).is_empty());
        assert!(gate.expire(now + WINDOW, false)[0].contains("count=3"));
        gate.receive("other".into(), now + WINDOW);
        gate.receive("other".into(), now + WINDOW);
        assert!(gate.expire(now + WINDOW, true)[0].contains("count=2"));
    }
    #[test]
    fn sliding_cap_includes_one_notice() {
        let mut gate = Gate::default();
        let now = Instant::now();
        let mut lines = Vec::new();
        for n in 0..100 {
            lines.extend(gate.receive(n.to_string(), now + Duration::from_secs(59)));
        }
        for n in 100..200 {
            lines.extend(gate.receive(n.to_string(), now + Duration::from_secs(60)));
        }
        assert_eq!(lines.len(), LIMIT);
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("being dropped"))
                .count(),
            1
        );
        assert_eq!(
            gate.receive("new".into(), now + Duration::from_secs(119))
                .len(),
            1
        );
    }

    #[test]
    fn local_noise_cannot_hide_desktop_records_or_private_paths() {
        let mut gates = DiagnosticGates::default();
        let now = Instant::now();
        for n in 0..25 {
            let record = Violation {
                violated_directive: "img-src".into(),
                effective_directive: "img-src".into(),
                blocked_uri: format!("https://example.test/private/{n}"),
                source_file: "http://localhost/manual.html".into(),
                line_number: n,
                column_number: 1,
                disposition: "enforce".into(),
            };
            let lines = gates.receive(&record, Source::LocalPage, now);
            assert!(lines
                .iter()
                .all(|line| line.contains("from a local page (not the app window)")));
        }
        let record = Violation {
            violated_directive: "img-src".into(),
            effective_directive: "img-src".into(),
            blocked_uri: "https://example.test/private/a%20b?x=1#y".into(),
            source_file: "http://localhost/".into(),
            line_number: 1,
            column_number: 1,
            disposition: "enforce".into(),
        };
        let desktop = gates.receive(&record, Source::Desktop, now);
        assert_eq!(desktop.len(), 1);
        assert!(desktop[0].contains("from the desktop window"));
        assert!(desktop[0].contains("https://example.test/…"));
        assert!(!desktop[0].contains("private"));
        assert!(!desktop[0].contains("x=1"));
    }
}
