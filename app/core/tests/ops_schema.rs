//! ops_schema.rs — drift guard between `OpRecord` (the line of `ops.jsonl`) and the
//! published contract `schema/ops.schema.json`.
//!
//! The schema declares the record's fields, which of them are required, and the
//! two closed value sets (`status`, `actor.kind`); it lists no operation kinds
//! (the verb is a free string checked against `schema/verbs.json`). So the guard
//! compares exactly what the schema states with what the engine writes and reads,
//! in both directions: a field added to or removed from the Rust types, a changed
//! required field, or a new status or actor kind without a schema edit fails here.

use cut_core::ops::{Actor, ActorKind, InverseOp, OpEffect, OpRecord, OpStatus};
use cut_core::MutationRequest;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

fn schema() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schema/ops.schema.json");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    serde_json::from_str(&text).expect("ops.schema.json must parse")
}

fn names(map: &Map<String, Value>) -> BTreeSet<String> {
    map.keys().cloned().collect()
}

fn declared(node: &Value) -> BTreeSet<String> {
    names(node["properties"].as_object().expect("properties object"))
}

fn declared_required(node: &Value) -> BTreeSet<String> {
    node["required"]
        .as_array()
        .expect("required array")
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

/// A record with every optional field filled, so every field the engine can write is present.
fn full_record() -> OpRecord {
    let mut actor = Actor {
        kind: ActorKind::Agent,
        name: "claude".into(),
        via: "mcp".into(),
        request: None,
    };
    actor.request = Some(MutationRequest {
        caller: "caller".into(),
        request_id: "req".into(),
        fingerprint: format!("sha256:{}", "0".repeat(64)),
        expected_revision: Some("op_000001".into()),
    });
    let mut detail = Map::new();
    detail.insert("removed_ms".into(), json!([0, 10]));
    OpRecord {
        op_id: "op_000002".into(),
        ts: "2026-11-25T10:00:00.000Z".into(),
        actor,
        verb: "edit.trim".into(),
        args: json!({"clip": "c1"}),
        rationale: Some("why".into()),
        effects: vec![OpEffect {
            track: Some("v1".into()),
            detail,
        }],
        inverse: Some(InverseOp {
            verb: "edit.trim".into(),
            args: json!({}),
        }),
        status: OpStatus::Applied,
    }
}

/// The keys of `node` that the engine refuses to read without.
fn required_when_reading<T: serde::de::DeserializeOwned>(node: &Value) -> BTreeSet<String> {
    node.as_object()
        .unwrap()
        .keys()
        .filter(|key| {
            let mut copy = node.clone();
            copy.as_object_mut().unwrap().remove(*key);
            serde_json::from_value::<T>(copy).is_err()
        })
        .cloned()
        .collect()
}

#[test]
fn op_record_fields_and_required_keys_match_the_published_schema() {
    let schema = schema();
    let written = serde_json::to_value(full_record()).unwrap();

    assert_eq!(
        names(written.as_object().unwrap()),
        declared(&schema),
        "OpRecord fields and schema/ops.schema.json properties differ"
    );
    // `effects` is always written but read with a default, so it is not required to read.
    assert_eq!(
        required_when_reading::<OpRecord>(&written),
        declared_required(&schema),
        "required keys of OpRecord and the schema differ"
    );

    let actor = &schema["properties"]["actor"];
    assert_eq!(
        names(written["actor"].as_object().unwrap()),
        declared(actor),
        "Actor fields and the schema's actor properties differ"
    );
    assert_eq!(
        required_when_reading::<Actor>(&written["actor"]),
        declared_required(actor)
    );

    let request = &actor["properties"]["request"];
    assert_eq!(
        names(written["actor"]["request"].as_object().unwrap()),
        declared(request),
        "MutationRequest fields and the schema's actor.request properties differ"
    );
    assert_eq!(
        required_when_reading::<MutationRequest>(&written["actor"]["request"]),
        declared_required(request)
    );

    let inverse = &schema["properties"]["inverse"];
    assert_eq!(
        names(written["inverse"].as_object().unwrap()),
        declared(inverse),
        "InverseOp fields and the schema's inverse properties differ"
    );
    assert_eq!(
        required_when_reading::<InverseOp>(&written["inverse"]),
        declared_required(inverse)
    );
}

#[test]
fn status_and_actor_kind_values_match_the_published_schema() {
    // An exhaustive match: a new variant stops compiling here until it is listed below.
    fn every_status(status: OpStatus) -> OpStatus {
        match status {
            OpStatus::Applied | OpStatus::Rejected => status,
        }
    }
    fn every_kind(kind: ActorKind) -> ActorKind {
        match kind {
            ActorKind::Agent | ActorKind::Human | ActorKind::System => kind,
        }
    }
    let schema = schema();
    let values = |node: &Value| -> BTreeSet<String> {
        node["enum"]
            .as_array()
            .expect("enum array")
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    };
    let wire = |v: Value| v.as_str().unwrap().to_string();

    let statuses: BTreeSet<String> = [OpStatus::Applied, OpStatus::Rejected]
        .into_iter()
        .map(|s| wire(serde_json::to_value(every_status(s)).unwrap()))
        .collect();
    assert_eq!(statuses, values(&schema["properties"]["status"]));

    let kinds: BTreeSet<String> = [ActorKind::Agent, ActorKind::Human, ActorKind::System]
        .into_iter()
        .map(|k| wire(serde_json::to_value(every_kind(k)).unwrap()))
        .collect();
    assert_eq!(
        kinds,
        values(&schema["properties"]["actor"]["properties"]["kind"])
    );
}
