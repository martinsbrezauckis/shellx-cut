//! Bounded durable cache for standalone on-request checks (`verify.scopes`,
//! `verify.loudness`, `verify.delivery`, `render.qc`).
//!
//! Each check writes its own project-local `receipts/check_*.json` ledger via
//! bounded atomic I/O so both passed/flagged outcomes and engine errors survive
//! restarts without modifying timeline ops or source perception caches.

use super::*;
use cut_core::store::{read_bounded_cache, BoundedCacheRead};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;

const MAX_CACHE_BYTES: u64 = 1024 * 1024;
static CACHE_WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SignalScopesCache {
    pub ts: String,
    pub at_op: String,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_hash: Option<String>,
    pub at_ms: u64,
    pub pass: bool,
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CutError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SourceLoudnessEntry {
    pub asset_id: String,
    pub asset_hash: String,
    pub target_lufs: f64,
    pub integrated_lufs: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
    pub within_tolerance: bool,
    pub true_peak_ok: bool,
    #[serde(default)]
    pub recommendation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CutError>,
    pub ts: String,
    pub at_op: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct SourceLoudnessCache {
    #[serde(default)]
    pub assets: BTreeMap<String, SourceLoudnessEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DeliveryCache {
    pub ts: String,
    pub at_op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(default)]
    pub asset_hashes: BTreeMap<String, String>,
    pub word_count: usize,
    pub pass: bool,
    #[serde(default)]
    pub flags: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wpm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filler_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CutError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReframeQcCache {
    pub ts: String,
    pub at_op: String,
    pub reframe_id: String,
    pub review_count: usize,
    pub scene_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CutError>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LoadedOnRequestCaches {
    pub signal_scopes: Option<SignalScopesCache>,
    pub source_loudness: SourceLoudnessCache,
    pub delivery: Option<DeliveryCache>,
    pub reframe_qc: Option<ReframeQcCache>,
}

/// Every stored error of a ledger, so a loaded or about-to-be-written file can
/// be mapped to Cut's own wording by error code. `clean_text` does the same for
/// the other text a ledger can carry: a received file may hold any words there.
trait StoredErrors {
    fn each_error(&mut self, f: &mut dyn FnMut(&mut Option<CutError>));
    fn clean_text(&mut self) {}
    /// False when the ledger holds a value that must not be used at all; the
    /// entry is then treated as if no result was cached.
    fn is_usable(&mut self) -> bool {
        true
    }
}

/// The flag identifiers `verify.scopes` writes (`verify_scopes`).
const SCOPE_FLAGS: [&str; 5] = [
    "clipped_highlights",
    "crushed_shadows",
    "illegal_levels",
    "colour_cast",
    "over_saturated",
];

/// The flag keys `cut_perception::delivery` writes; each value is a boolean.
const DELIVERY_FLAGS: [&str; 3] = ["too_fast", "too_slow", "high_fillers"];

impl StoredErrors for SignalScopesCache {
    fn each_error(&mut self, f: &mut dyn FnMut(&mut Option<CutError>)) {
        f(&mut self.error)
    }
    /// Keep only the identifiers Cut itself writes, each once, in stored order.
    fn clean_text(&mut self) {
        let mut kept: Vec<String> = Vec::new();
        for flag in std::mem::take(&mut self.flags) {
            if SCOPE_FLAGS.contains(&flag.as_str()) && !kept.contains(&flag) {
                kept.push(flag);
            }
        }
        self.flags = kept;
    }
}
impl StoredErrors for DeliveryCache {
    fn each_error(&mut self, f: &mut dyn FnMut(&mut Option<CutError>)) {
        f(&mut self.error)
    }
    /// Keep only the known keys with boolean values; anything else is dropped.
    /// A value that is not an object becomes null, as Cut writes it on failure.
    fn clean_text(&mut self) {
        self.flags = match std::mem::take(&mut self.flags) {
            serde_json::Value::Object(map) => serde_json::Value::Object(
                map.into_iter()
                    .filter(|(key, value)| {
                        DELIVERY_FLAGS.contains(&key.as_str()) && value.is_boolean()
                    })
                    .collect(),
            ),
            _ => serde_json::Value::Null,
        };
    }
}
impl StoredErrors for ReframeQcCache {
    fn each_error(&mut self, f: &mut dyn FnMut(&mut Option<CutError>)) {
        f(&mut self.error)
    }
    /// The id must pass the rule `render.qc` applies to its argument; the
    /// trimmed form is kept.
    fn is_usable(&mut self) -> bool {
        match super::rendering::checked_reframe_id(&self.reframe_id) {
            Some(id) => {
                self.reframe_id = id;
                true
            }
            None => false,
        }
    }
}
impl StoredErrors for SourceLoudnessCache {
    fn each_error(&mut self, f: &mut dyn FnMut(&mut Option<CutError>)) {
        for entry in self.assets.values_mut() {
            f(&mut entry.error)
        }
    }
    /// The advice is rebuilt from the entry's numbers and the asset id is the
    /// map key; stored text is ignored.
    fn clean_text(&mut self) {
        for (key, entry) in self.assets.iter_mut() {
            // The report names the asset by its entry; the lookup used the key.
            entry.asset_id.clone_from(key);
            entry.recommendation = if entry.error.is_some() {
                String::new()
            } else {
                super::loudness_recommendation(
                    entry.target_lufs,
                    entry.integrated_lufs,
                    entry.true_peak_dbtp,
                    entry.within_tolerance,
                    entry.true_peak_ok,
                )
            };
        }
    }
}

/// Replace the cause of every stored error with the fixed sentence for its
/// code. Older builds stored raw tool or OS text here.
fn map_stored_errors<T: StoredErrors>(value: &mut T) {
    value.each_error(&mut |slot| {
        if let Some(e) = slot.take() {
            *slot = Some(crate::jobs::outcome::for_stored_error(e));
        }
    });
    value.clean_text();
}

fn read_cache<T: serde::de::DeserializeOwned + StoredErrors>(
    receipts: &Path,
    name: &str,
) -> Option<T> {
    let path = receipts.join(name);
    let BoundedCacheRead::Bytes(bytes) = read_bounded_cache(&path, MAX_CACHE_BYTES) else {
        return None;
    };
    let mut value: T = serde_json::from_slice(&bytes).ok()?;
    map_stored_errors(&mut value);
    value.is_usable().then_some(value)
}

fn write_cache<T: Serialize + StoredErrors>(project_dir: &Path, name: &str, value: &mut T) {
    map_stored_errors(value);
    if !value.is_usable() {
        return;
    }
    let Ok(receipts) = super::rendering::checked_internal_dir(project_dir, Path::new("receipts"))
    else {
        return;
    };
    let path = receipts.join(name);
    if let Ok(text) = serde_json::to_string_pretty(value) {
        if write_output_atomic(&path, text).is_ok() {
            cut_media::cache_trust::remember(&path);
        }
    }
}

pub(crate) fn load_all(receipts: &Path) -> LoadedOnRequestCaches {
    LoadedOnRequestCaches {
        signal_scopes: read_cache(receipts, "check_signal_scopes.json"),
        source_loudness: read_cache(receipts, "check_source_loudness.json").unwrap_or_default(),
        delivery: read_cache(receipts, "check_delivery.json"),
        reframe_qc: read_cache(receipts, "check_reframe_qc.json"),
    }
}

/// Map an error to Cut's own wording before it is stored. These ledgers live
/// in the project folder and travel with packages, and `CutError.marker` is
/// not serialized, so the mapping has to happen before the write; outside
/// text only reaches the local log.
fn cache_safe_error(error: Option<CutError>) -> Option<CutError> {
    error.map(|e| crate::jobs::outcome::for_job_result_error("on_request_cache", e))
}

pub(crate) fn record_signal_scopes(project_dir: &Path, mut entry: SignalScopesCache) {
    entry.error = cache_safe_error(entry.error.take());
    let _guard = CACHE_WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    write_cache(project_dir, "check_signal_scopes.json", &mut entry);
}

pub(crate) fn record_source_loudness(project_dir: &Path, mut entry: SourceLoudnessEntry) {
    entry.error = cache_safe_error(entry.error.take());
    let _guard = CACHE_WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut cache: SourceLoudnessCache =
        super::rendering::checked_internal_dir(project_dir, Path::new("receipts"))
            .ok()
            .and_then(|r| read_cache(&r, "check_source_loudness.json"))
            .unwrap_or_default();
    cache.assets.insert(entry.asset_id.clone(), entry);
    write_cache(project_dir, "check_source_loudness.json", &mut cache);
}

pub(crate) fn record_delivery(project_dir: &Path, mut entry: DeliveryCache) {
    entry.error = cache_safe_error(entry.error.take());
    let _guard = CACHE_WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    write_cache(project_dir, "check_delivery.json", &mut entry);
}

pub(crate) fn record_reframe_qc(project_dir: &Path, mut entry: ReframeQcCache) {
    entry.error = cache_safe_error(entry.error.take());
    let _guard = CACHE_WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    write_cache(project_dir, "check_reframe_qc.json", &mut entry);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_request_caches_persist_outcomes_and_errors_without_cross_interference() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        std::fs::create_dir_all(&receipts).unwrap();

        record_signal_scopes(
            dir.path(),
            SignalScopesCache {
                ts: "2026-11-24T00:00:00Z".into(),
                at_op: "op_000001".into(),
                scope: "timeline".into(),
                asset_id: None,
                asset_hash: None,
                at_ms: 0,
                pass: false,
                flags: vec!["clipped_highlights".into()],
                frame: None,
                error: None,
            },
        );
        record_source_loudness(
            dir.path(),
            SourceLoudnessEntry {
                asset_id: "a1".into(),
                asset_hash: "h1".into(),
                target_lufs: -14.0,
                integrated_lufs: None,
                true_peak_dbtp: None,
                within_tolerance: false,
                true_peak_ok: false,
                recommendation: String::new(),
                error: Some(CutError::new(
                    error_codes::FFMPEG,
                    "loudness probe failed",
                    "corrupt audio stream",
                )),
                ts: "2026-11-24T00:00:00Z".into(),
                at_op: "op_000001".into(),
            },
        );
        record_source_loudness(
            dir.path(),
            SourceLoudnessEntry {
                asset_id: "a2".into(),
                asset_hash: "h2".into(),
                target_lufs: -14.0,
                integrated_lufs: Some(-14.2),
                true_peak_dbtp: Some(-1.5),
                within_tolerance: true,
                true_peak_ok: true,
                recommendation: "ok".into(),
                error: None,
                ts: "2026-11-24T00:00:01Z".into(),
                at_op: "op_000001".into(),
            },
        );
        record_delivery(
            dir.path(),
            DeliveryCache {
                ts: "2026-11-24T00:00:00Z".into(),
                at_op: "op_000001".into(),
                asset: Some("a1".into()),
                asset_hashes: [("a1".into(), "h1".into())].into_iter().collect(),
                word_count: 100,
                pass: true,
                flags: serde_json::json!({}),
                wpm: Some(140.0),
                filler_pct: Some(0.0),
                error: None,
            },
        );

        let loaded = load_all(&receipts);
        assert_eq!(
            loaded.signal_scopes.unwrap().flags,
            vec!["clipped_highlights".to_string()]
        );
        assert_eq!(
            loaded.source_loudness.assets["a1"]
                .error
                .as_ref()
                .map(|e| e.message.as_str()),
            Some("The video tool could not finish this job")
        );
        assert!(loaded.source_loudness.assets["a2"].within_tolerance);
        assert!(loaded.delivery.unwrap().pass);
    }

    #[test]
    fn on_request_caches_store_only_cut_wording_for_outside_errors() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("receipts")).unwrap();
        let raw =
            "[aist#0:0 @ 0x1] /secret-fx205/dir/clip.mp4: Invalid data found when processing input";
        let outside = || {
            CutError::new(error_codes::FFMPEG, "loudness analysis failed", raw).with_outside_cause()
        };
        record_source_loudness(
            dir.path(),
            SourceLoudnessEntry {
                asset_id: "a1".into(),
                asset_hash: "h1".into(),
                target_lufs: -14.0,
                integrated_lufs: None,
                true_peak_dbtp: None,
                within_tolerance: false,
                true_peak_ok: false,
                recommendation: String::new(),
                error: Some(outside()),
                ts: "t".into(),
                at_op: "op_000001".into(),
            },
        );
        record_delivery(
            dir.path(),
            DeliveryCache {
                ts: "t".into(),
                at_op: "op_000001".into(),
                asset: None,
                asset_hashes: BTreeMap::new(),
                word_count: 0,
                pass: false,
                flags: serde_json::Value::Null,
                wpm: None,
                filler_pct: None,
                error: Some(outside()),
            },
        );
        record_reframe_qc(
            dir.path(),
            ReframeQcCache {
                ts: "t".into(),
                at_op: "op_000001".into(),
                reframe_id: "r1".into(),
                review_count: 0,
                scene_count: 0,
                error: Some(outside()),
            },
        );
        record_signal_scopes(
            dir.path(),
            SignalScopesCache {
                ts: "t".into(),
                at_op: "op_000001".into(),
                scope: "timeline".into(),
                asset_id: None,
                asset_hash: None,
                at_ms: 0,
                pass: false,
                flags: vec![],
                frame: None,
                error: Some(outside()),
            },
        );
        for name in [
            "check_source_loudness.json",
            "check_delivery.json",
            "check_reframe_qc.json",
            "check_signal_scopes.json",
        ] {
            let text = std::fs::read_to_string(dir.path().join("receipts").join(name)).unwrap();
            assert!(text.contains("\"code\""), "{name}: {text}");
            for leak in ["secret-fx205", "Invalid data found", "0x1", "clip.mp4"] {
                assert!(!text.contains(leak), "{name} leaked {leak}: {text}");
            }
        }
    }

    const LEGACY_RAW: &str = "Decoder initialization failed /home/x/a.mov";

    fn legacy_error() -> serde_json::Value {
        serde_json::json!({"code": "ffmpeg", "message": "Loudness analysis failed", "cause": LEGACY_RAW})
    }

    #[test]
    fn loading_maps_every_stored_cause_by_code_and_keep_only_the_code() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        std::fs::create_dir_all(&receipts).unwrap();
        let loud = serde_json::json!({"assets": {"a1": {
            "asset_id": "a1", "asset_hash": "h1", "target_lufs": -14.0,
            "integrated_lufs": null, "true_peak_dbtp": null,
            "within_tolerance": false, "true_peak_ok": false,
            "error": legacy_error(), "ts": "t", "at_op": "op_1"}}});
        std::fs::write(
            receipts.join("check_source_loudness.json"),
            loud.to_string(),
        )
        .unwrap();
        let delivery = serde_json::json!({"ts": "t", "at_op": "op_1", "word_count": 1,
            "pass": false, "error": {"code": "io", "message": "Delivery check failed", "cause": LEGACY_RAW}});
        std::fs::write(receipts.join("check_delivery.json"), delivery.to_string()).unwrap();
        let loaded = load_all(&receipts);
        let e = loaded.source_loudness.assets["a1"].error.as_ref().unwrap();
        assert_eq!(e.code, error_codes::FFMPEG);
        assert_eq!(e.message, "The video tool could not finish this job");
        assert!(
            !e.cause.contains("a.mov") && !e.cause.contains("Decoder"),
            "{}",
            e.cause
        );
        let d = loaded.delivery.unwrap().error.unwrap();
        assert_eq!(d.code, error_codes::IO);
        assert!(!d.cause.contains("a.mov"), "{}", d.cause);
    }

    #[test]
    fn a_later_write_removes_older_raw_causes_from_every_entry() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        std::fs::create_dir_all(&receipts).unwrap();
        let loud = serde_json::json!({"assets": {"old": {
            "asset_id": "old", "asset_hash": "h1", "target_lufs": -14.0,
            "integrated_lufs": null, "true_peak_dbtp": null,
            "within_tolerance": false, "true_peak_ok": false,
            "error": legacy_error(), "ts": "t", "at_op": "op_1"}}});
        std::fs::write(
            receipts.join("check_source_loudness.json"),
            loud.to_string(),
        )
        .unwrap();
        record_source_loudness(
            dir.path(),
            SourceLoudnessEntry {
                asset_id: "new".into(),
                asset_hash: "h2".into(),
                target_lufs: -14.0,
                integrated_lufs: Some(-14.0),
                true_peak_dbtp: Some(-2.0),
                within_tolerance: true,
                true_peak_ok: true,
                recommendation: String::new(),
                error: None,
                ts: "t".into(),
                at_op: "op_2".into(),
            },
        );
        let text = std::fs::read_to_string(receipts.join("check_source_loudness.json")).unwrap();
        assert!(
            text.contains("\"old\"") && text.contains("The video tool could not finish this job"),
            "{text}"
        );
        for leak in ["Decoder initialization", "/home/x", "a.mov"] {
            assert!(!text.contains(leak), "leaked {leak}: {text}");
        }
    }

    #[test]
    fn a_rewrite_of_a_single_entry_ledger_maps_its_error_by_code_too() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("receipts")).unwrap();
        // An unmarked error (as read from an older file) with raw text and no path.
        record_delivery(
            dir.path(),
            DeliveryCache {
                ts: "t".into(),
                at_op: "op_1".into(),
                asset: None,
                asset_hashes: BTreeMap::new(),
                word_count: 0,
                pass: false,
                flags: serde_json::Value::Null,
                wpm: None,
                filler_pct: None,
                error: Some(CutError::new(
                    error_codes::FFMPEG,
                    "Delivery check failed",
                    "Decoder initialization failed",
                )),
            },
        );
        let text =
            std::fs::read_to_string(dir.path().join("receipts/check_delivery.json")).unwrap();
        assert!(!text.contains("Decoder initialization"), "{text}");
        assert!(
            text.contains("The video tool could not finish this job"),
            "{text}"
        );
        assert!(!text.contains("Delivery check failed"), "{text}");
    }

    const CRAFTED_MESSAGE: &str = "Decoder initialization failed for private stream";
    const CRAFTED_ACTION: &str = "/home/x/secret";

    fn crafted_error(code: &str) -> serde_json::Value {
        serde_json::json!({"code": code, "message": CRAFTED_MESSAGE,
            "cause": LEGACY_RAW, "suggested_action": CRAFTED_ACTION,
            "clip_id": "clip with private words",
            "requirement": {"id": "ffmpeg", "name": "private name", "get": "private way"}})
    }

    fn assert_only_fixed_text(text: &str) {
        for leak in [
            "Decoder initialization",
            "private",
            "/home/x",
            "a.mov",
            "secret",
        ] {
            assert!(!text.contains(leak), "leaked {leak}: {text}");
        }
    }

    #[test]
    fn a_crafted_ledger_keeps_only_its_code_after_read_and_after_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        std::fs::create_dir_all(&receipts).unwrap();
        let loud = serde_json::json!({"assets": {"old": {
            "asset_id": "old", "asset_hash": "h1", "target_lufs": -14.0,
            "integrated_lufs": null, "true_peak_dbtp": null,
            "within_tolerance": false, "true_peak_ok": false,
            "error": crafted_error("ffmpeg"), "ts": "t", "at_op": "op_1"},
            "odd": {
            "asset_id": "odd", "asset_hash": "h1", "target_lufs": -14.0,
            "integrated_lufs": null, "true_peak_dbtp": null,
            "within_tolerance": false, "true_peak_ok": false,
            "error": crafted_error("/home/x/secret private code"), "ts": "t", "at_op": "op_1"},
            "unknown": {
            "asset_id": "unknown", "asset_hash": "h1", "target_lufs": -14.0,
            "integrated_lufs": null, "true_peak_dbtp": null,
            "within_tolerance": false, "true_peak_ok": false,
            "error": crafted_error("crafted_code"), "ts": "t", "at_op": "op_1"}}});
        std::fs::write(
            receipts.join("check_source_loudness.json"),
            loud.to_string(),
        )
        .unwrap();
        let loaded = load_all(&receipts);
        let assets = &loaded.source_loudness.assets;
        let e = assets["old"].error.as_ref().unwrap();
        assert_eq!(e.code, error_codes::FFMPEG);
        assert_eq!(e.message, "The video tool could not finish this job");
        assert_eq!(
            e.cause,
            "The video tool stopped before the work was complete."
        );
        let action = "Check that the source media plays, then try again.";
        assert_eq!(e.suggested_action.as_deref(), Some(action));
        assert!(e.clip_id.is_none() && e.requirement.is_none());
        let u = assets["unknown"].error.as_ref().unwrap();
        assert_eq!(u.code, "crafted_code");
        assert_eq!(u.message, "Cut could not finish this job");
        assert_eq!(
            u.cause,
            "A tool or the computer reported a problem before the work was complete."
        );
        let odd = assets["odd"].error.as_ref().unwrap();
        assert_eq!(odd.code, error_codes::JOB_FAILED);
        assert_only_fixed_text(&serde_json::to_string(&loaded.source_loudness).unwrap());

        // The next write of any asset rewrites the whole file from mapped entries.
        record_source_loudness(
            dir.path(),
            SourceLoudnessEntry {
                asset_id: "new".into(),
                asset_hash: "h2".into(),
                target_lufs: -14.0,
                integrated_lufs: Some(-14.0),
                true_peak_dbtp: Some(-2.0),
                within_tolerance: true,
                true_peak_ok: true,
                recommendation: String::new(),
                error: None,
                ts: "t".into(),
                at_op: "op_2".into(),
            },
        );
        let text = std::fs::read_to_string(receipts.join("check_source_loudness.json")).unwrap();
        assert!(
            text.contains("The video tool could not finish this job") && text.contains(action),
            "{text}"
        );
        assert_only_fixed_text(&text);
    }

    const PRIVATE_TEXT: &str = "/home/x/secret private advice";

    fn crafted_text_ledgers(receipts: &Path) {
        // Current entries without an error whose free-text fields carry words.
        let loud = serde_json::json!({"assets": {
            "quiet": {"asset_id": "quiet", "asset_hash": "h1", "target_lufs": -14.0,
                "integrated_lufs": -20.0, "true_peak_dbtp": -3.0,
                "within_tolerance": false, "true_peak_ok": true,
                "recommendation": PRIVATE_TEXT, "ts": "t", "at_op": "op_1"},
            "fine": {"asset_id": PRIVATE_TEXT, "asset_hash": "h2", "target_lufs": -14.0,
                "integrated_lufs": -14.2, "true_peak_dbtp": -3.0,
                "within_tolerance": true, "true_peak_ok": true,
                "recommendation": PRIVATE_TEXT, "ts": "t", "at_op": "op_1"},
            "peak": {"asset_id": "peak", "asset_hash": "h3", "target_lufs": -14.0,
                "integrated_lufs": -14.0, "true_peak_dbtp": -0.2,
                "within_tolerance": true, "true_peak_ok": false,
                "recommendation": PRIVATE_TEXT, "ts": "t", "at_op": "op_1"},
            "bare": {"asset_id": "bare", "asset_hash": "h4", "target_lufs": -14.0,
                "integrated_lufs": null, "true_peak_dbtp": null,
                "within_tolerance": false, "true_peak_ok": false,
                "recommendation": PRIVATE_TEXT, "ts": "t", "at_op": "op_1"}}});
        std::fs::write(
            receipts.join("check_source_loudness.json"),
            loud.to_string(),
        )
        .unwrap();
        let scopes = serde_json::json!({"ts": "t", "at_op": "op_1", "scope": "timeline",
            "at_ms": 0, "pass": false,
            "flags": ["clipped_highlights", PRIVATE_TEXT, "colour_cast", "clipped_highlights"]});
        std::fs::write(
            receipts.join("check_signal_scopes.json"),
            scopes.to_string(),
        )
        .unwrap();
        let delivery = serde_json::json!({"ts": "t", "at_op": "op_1", "word_count": 9,
            "pass": false, "flags": {"too_fast": true, "too_slow": PRIVATE_TEXT,
            "high_fillers": false, "note": PRIVATE_TEXT, "nested": {"x": PRIVATE_TEXT}}});
        std::fs::write(receipts.join("check_delivery.json"), delivery.to_string()).unwrap();
    }

    fn assert_cleaned_text(loaded: &LoadedOnRequestCaches) {
        let loud = &loaded.source_loudness.assets;
        assert_eq!(
            loud["quiet"].recommendation,
            "render.final {normalize_loudness: -14} — source is 6.0 LU quieter than the target"
        );
        assert_eq!(
            loud["fine"].recommendation,
            "ok — -14.2 LUFS is within 1 LU of the -14 target"
        );
        assert_eq!(
            loud["peak"].recommendation,
            "true peak -0.2 dBTP exceeds -1 dBTP — render.final {normalize_loudness: -14} (loudnorm targets -1.5 dBTP before encoding)"
        );
        assert_eq!(loud["bare"].recommendation, "");
        assert_eq!(loud["fine"].asset_id, "fine");
        assert_eq!(
            loaded.signal_scopes.as_ref().unwrap().flags,
            vec!["clipped_highlights".to_string(), "colour_cast".to_string()]
        );
        assert_eq!(
            loaded.delivery.as_ref().unwrap().flags,
            serde_json::json!({"too_fast": true, "high_fillers": false})
        );
    }

    #[test]
    fn loading_ignores_free_text_in_recommendation_scope_flags_and_delivery_flags() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        std::fs::create_dir_all(&receipts).unwrap();
        crafted_text_ledgers(&receipts);
        let loaded = load_all(&receipts);
        assert_cleaned_text(&loaded);
        for name in [
            "check_source_loudness.json",
            "check_signal_scopes.json",
            "check_delivery.json",
        ] {
            let text = std::fs::read_to_string(receipts.join(name)).unwrap();
            assert!(
                text.contains("secret"),
                "the file on disk is still the crafted one"
            );
        }
    }

    #[test]
    fn the_next_writes_store_only_rebuilt_recommendation_and_known_flags() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        std::fs::create_dir_all(&receipts).unwrap();
        crafted_text_ledgers(&receipts);
        // A later write of each ledger rewrites it from the mapped value.
        record_source_loudness(
            dir.path(),
            SourceLoudnessEntry {
                asset_id: "new".into(),
                asset_hash: "h9".into(),
                target_lufs: -14.0,
                integrated_lufs: Some(-14.0),
                true_peak_dbtp: Some(-2.0),
                within_tolerance: true,
                true_peak_ok: true,
                recommendation: PRIVATE_TEXT.into(),
                error: None,
                ts: "t".into(),
                at_op: "op_2".into(),
            },
        );
        record_signal_scopes(
            dir.path(),
            SignalScopesCache {
                ts: "t".into(),
                at_op: "op_2".into(),
                scope: "timeline".into(),
                asset_id: None,
                asset_hash: None,
                at_ms: 0,
                pass: false,
                flags: vec!["over_saturated".into(), PRIVATE_TEXT.into()],
                frame: None,
                error: None,
            },
        );
        record_delivery(
            dir.path(),
            DeliveryCache {
                ts: "t".into(),
                at_op: "op_2".into(),
                asset: None,
                asset_hashes: BTreeMap::new(),
                word_count: 9,
                pass: false,
                flags: serde_json::json!({"too_slow": true, "note": PRIVATE_TEXT}),
                wpm: None,
                filler_pct: None,
                error: None,
            },
        );
        for name in [
            "check_source_loudness.json",
            "check_signal_scopes.json",
            "check_delivery.json",
        ] {
            let text = std::fs::read_to_string(receipts.join(name)).unwrap();
            for leak in ["secret", "private", "/home/x"] {
                assert!(!text.contains(leak), "{name} leaked {leak}: {text}");
            }
        }
        let loaded = load_all(&receipts);
        assert_eq!(
            loaded.source_loudness.assets["quiet"].recommendation,
            "render.final {normalize_loudness: -14} — source is 6.0 LU quieter than the target"
        );
        assert_eq!(
            loaded.signal_scopes.unwrap().flags,
            vec!["over_saturated".to_string()]
        );
        assert_eq!(
            loaded.delivery.unwrap().flags,
            serde_json::json!({"too_slow": true})
        );
    }

    fn reframe_ledger(reframe_id: &str) -> ReframeQcCache {
        ReframeQcCache {
            ts: "t".into(),
            at_op: "op_1".into(),
            reframe_id: reframe_id.into(),
            review_count: 1,
            scene_count: 2,
            error: None,
        }
    }

    #[test]
    fn a_reframe_ledger_with_an_invalid_id_is_not_read_and_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        std::fs::create_dir_all(&receipts).unwrap();
        let write = |id: &str| {
            std::fs::write(
                receipts.join("check_reframe_qc.json"),
                serde_json::to_string(&reframe_ledger(id)).unwrap(),
            )
            .unwrap()
        };
        for bad in ["/home/x/private", "a\\b", "../x", "", "   "] {
            write(bad);
            assert!(load_all(&receipts).reframe_qc.is_none(), "read `{bad}`");
        }
        write(" reframe_001 ");
        assert_eq!(
            load_all(&receipts).reframe_qc.unwrap().reframe_id,
            "reframe_001"
        );
        // A write with an invalid id leaves the existing file as it was.
        write("reframe_002");
        record_reframe_qc(dir.path(), reframe_ledger("/home/x/private"));
        let text = std::fs::read_to_string(receipts.join("check_reframe_qc.json")).unwrap();
        assert!(
            text.contains("reframe_002") && !text.contains("/home/x"),
            "{text}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn planted_symlink_on_request_cache_is_never_read() {
        let dir = tempfile::tempdir().unwrap();
        let receipts = dir.path().join("receipts");
        std::fs::create_dir_all(&receipts).unwrap();
        let outside = dir.path().join("outside.json");
        std::fs::write(
            &outside,
            br#"{"ts":"x","at_op":"op_1","scope":"timeline","at_ms":0,"pass":true}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, receipts.join("check_signal_scopes.json")).unwrap();
        let loaded = load_all(&receipts);
        assert!(loaded.signal_scopes.is_none());
    }
}
