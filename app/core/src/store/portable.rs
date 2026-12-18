//! Replayable baseline records for a Cut-native portable project package.
//!
//! A portable package deliberately starts a fresh operation journal instead of
//! copying a source project's historical absolute paths.  The baseline is an
//! internal core record, not a public edit verb: it materializes the reduced
//! project snapshot that a package publisher has already validated.

use super::*;
use std::path::{Component, Path};

pub const PORTABLE_SNAPSHOT_SCHEMA: &str = "shellx-cut/portable-project-snapshot/1";

impl Asset {
    /// A sampled cache key alone cannot establish that a relink kept the movie.
    pub(crate) fn portable_sha256(&self) -> Option<&str> {
        if is_exact_sha256(&self.hash) {
            Some(&self.hash)
        } else if is_usable_asset_hash(&self.hash) && self.hash.starts_with("sha256s:") {
            self.full_file_digest
                .as_deref()
                .filter(|digest| is_exact_sha256(digest))
        } else {
            None
        }
    }
}

impl ProjectStore {
    /// Append the one package-local baseline after `project.create`.
    ///
    /// Callers must construct `snapshot` from referenced media only.  This
    /// method enforces the invariants that make it safe to replay on another
    /// host: package-relative media paths, full content claims (separate from
    /// sampled cache keys for large media), and no source-machine cache pointers.
    pub fn record_portable_snapshot(
        &mut self,
        mut snapshot: Project,
        manifest_path: &str,
        actor: Actor,
    ) -> Result<OpRecord, CutError> {
        prepare_snapshot(&mut snapshot, manifest_path).map_err(|message| {
            CutError::new(
                codes::INVALID_ARGS,
                "The project copy cannot be opened",
                message,
            )
            .with_suggested_action("Create the project copy again from the original project, or restore a trusted earlier copy.")
        })?;
        let rec = OpRecord {
            op_id: self.log.next_id()?,
            ts: OpRecord::now_ts(),
            actor,
            // The package's journal records the public package action only in
            // its destination project.  The source action itself never appends
            // an op, while replay recognizes the private baseline effect.
            verb: "project.package_create".into(),
            args: json!({"manifest": manifest_path}),
            rationale: None,
            effects: vec![edit::fx(
                None,
                json!({"schema": PORTABLE_SNAPSHOT_SCHEMA, "project": snapshot}),
            )],
            inverse: None,
            status: OpStatus::Applied,
        };
        self.commit_staged(snapshot, &rec)?;
        Ok(rec)
    }
}

pub(super) fn replay_snapshot(project: &mut Project, op: &OpRecord) -> Result<(), CutError> {
    let detail = op
        .effects
        .iter()
        .map(|effect| &effect.detail)
        .find(|detail| {
            detail.get("schema").and_then(Value::as_str) == Some(PORTABLE_SNAPSHOT_SCHEMA)
        })
        .ok_or_else(|| replay_corrupt(op, "portable snapshot effect payload is missing"))?;
    let mut snapshot = detail
        .get("project")
        .cloned()
        .ok_or_else(|| replay_corrupt(op, "portable snapshot project is missing"))
        .and_then(|value| {
            serde_json::from_value::<Project>(value).map_err(|error| {
                replay_corrupt(op, format!("portable snapshot is invalid: {error}"))
            })
        })?;
    prepare_snapshot(&mut snapshot, "package.manifest.json")
        .map_err(|message| replay_corrupt(op, format!("portable snapshot is unsafe: {message}")))?;
    *project = snapshot;
    Ok(())
}

fn prepare_snapshot(snapshot: &mut Project, manifest_path: &str) -> Result<(), String> {
    if snapshot.name.trim().is_empty() {
        return Err("project name is empty".into());
    }
    if manifest_path != "package.manifest.json" {
        return Err("portable baseline must name package.manifest.json".into());
    }
    for (asset_id, asset) in &snapshot.assets {
        if asset.portable_sha256().is_none() {
            return Err(format!(
                "asset '{asset_id}' does not have a full SHA-256 identity"
            ));
        }
        if !is_portable_media_path(&asset.path) {
            return Err(format!(
                "asset '{asset_id}' path is not package-relative media"
            ));
        }
        if asset.probe.is_some()
            || asset.transcript.is_some()
            || asset.perception.is_some()
            || asset.proxy.is_some()
            || asset.filmstrip.is_some()
        {
            return Err(format!(
                "asset '{asset_id}' retains a derived cache pointer"
            ));
        }
    }
    if !snapshot.portable_overlays.is_empty() {
        let live = crate::asset_references::all(snapshot)
            .into_iter()
            .filter(|reference| reference.primary && reference.track.id.starts_with("title"))
            .map(|reference| (reference.clip.id.as_str(), reference.asset))
            .collect::<std::collections::BTreeSet<_>>();
        for (clip, overlay) in &snapshot.portable_overlays {
            if !live.contains(&(clip.as_str(), overlay.asset.as_str())) {
                return Err("portable overlay does not match a title track clip".into());
            }
        }
    }
    // Recover the original binding even for journals written before it was
    // stored on the overlay. Never infer it from a later relink destination.
    for overlay in snapshot.portable_overlays.values_mut() {
        let digest = snapshot
            .assets
            .get(&overlay.asset)
            .and_then(Asset::portable_sha256)
            .ok_or("portable overlay has no source asset")?;
        if overlay
            .source_sha256
            .as_deref()
            .is_some_and(|saved| saved != digest)
        {
            return Err("portable overlay does not match the packaged movie".into());
        }
        overlay.source_sha256 = Some(digest.to_owned());
    }
    crate::edit::validate_project_timeline(snapshot).map_err(|error| error.cause)?;
    Ok(())
}

fn is_portable_media_path(value: &str) -> bool {
    let path = Path::new(value);
    let components = path.components().collect::<Vec<_>>();
    matches!(
        components.as_slice(),
        [Component::Normal(media), Component::Normal(sha256), Component::Normal(file)]
            if *media == "media" && *sha256 == "sha256" && !file.is_empty()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    #[test]
    fn portable_baseline_replays_without_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::create(dir.path(), "portable", None).unwrap();
        let mut snapshot = store.project.clone();
        snapshot.assets.insert(
            "a1".into(),
            Asset {
                full_file_digest: None,
                path: format!("media/sha256/{}.mov", "a".repeat(64)),
                hash: exact(),
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
        );
        store
            .record_portable_snapshot(snapshot, "package.manifest.json", Actor::system())
            .unwrap();
        std::fs::remove_file(store.dir.join("project.json")).unwrap();
        let reopened = ProjectStore::open(&store.dir).unwrap();
        assert_eq!(
            reopened.project.assets["a1"].path,
            format!("media/sha256/{}.mov", "a".repeat(64))
        );
    }

    #[test]
    fn portable_overlay_requires_a_live_title_clip() {
        let project = &mut Project::new("copy", Default::default());
        project.portable_overlays.insert(
            "c1".into(),
            crate::asset_references::PortableOverlay {
                asset: "a1".into(),
                source_sha256: None,
                args: json!({"text":"unused","range_ms":[0,1000]}),
            },
        );
        assert!(prepare_snapshot(project, "package.manifest.json").is_err());
    }

    #[test]
    fn portable_overlay_binds_legacy_settings_to_the_full_digest() {
        let mut project = Project::new("copy", Default::default());
        let asset: Asset = serde_json::from_value(json!({
            "path": format!("media/sha256/{}.mov", "a".repeat(64)),
            "hash": format!("sha256s:{}", "b".repeat(64)),
            "full_file_digest": exact(),
        }))
        .unwrap();
        project.assets.insert("a1".into(), asset.clone());
        project.assets.insert("a2".into(), asset);
        edit::add_track(&mut project, crate::TrackKind::Video, Some("title1")).unwrap();
        edit::insert(&mut project, "a1", "title1", 0, Some([0, 400]), false).unwrap();
        project.portable_overlays = serde_json::from_value(json!({
            "c1": {"asset":"a1","args":{"text":"First take","range_ms":[0,400]}}
        }))
        .unwrap();
        prepare_snapshot(&mut project, "package.manifest.json").unwrap();
        assert!(project.is_portable_overlay("a1"));
        assert!(!project.is_portable_overlay("a2"));

        // An identical sample cannot identify the movie during a relink.
        project.assets.get_mut("a1").unwrap().full_file_digest = None;
        assert!(!project.is_portable_overlay("a1"));
        project.assets.get_mut("a1").unwrap().full_file_digest =
            Some(format!("sha256:{}", "c".repeat(64)));
        assert!(!project.is_portable_overlay("a1"));
        assert!(prepare_snapshot(&mut project, "package.manifest.json").is_err());
        project.assets.get_mut("a1").unwrap().full_file_digest = Some(exact());
        assert!(project.is_portable_overlay("a1"));
    }

    #[test]
    fn portable_large_media_replays_a_claim_without_reading_its_named_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::create(dir.path(), "portable", None).unwrap();
        let mut snapshot = store.project.clone();
        let asset = Asset {
            path: format!("media/sha256/{}.mov", "b".repeat(64)),
            hash: format!("sha256s:{}", "a".repeat(64)),
            full_file_digest: Some(format!("sha256:{}", "b".repeat(64))),
            probe: None,
            transcript: None,
            perception: None,
            proxy: None,
            filmstrip: None,
        };
        snapshot.assets.insert("a1".into(), asset.clone());
        store
            .record_portable_snapshot(snapshot, "package.manifest.json", Actor::system())
            .unwrap();
        std::fs::remove_file(store.dir.join("project.json")).unwrap();
        let reopened = ProjectStore::open(&store.dir).unwrap();
        assert_eq!(reopened.project.assets["a1"], asset);
        assert!(!store.dir.join(&asset.path).exists());
    }

    #[test]
    fn portable_large_media_needs_a_complete_claim() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::create(dir.path(), "portable", None).unwrap();
        let mut snapshot = store.project.clone();
        snapshot.assets.insert(
            "a1".into(),
            Asset {
                path: format!("media/sha256/{}.mov", "b".repeat(64)),
                hash: format!("sha256s:{}", "a".repeat(64)),
                full_file_digest: None,
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
        );
        assert!(store
            .record_portable_snapshot(snapshot, "package.manifest.json", Actor::system())
            .is_err());
    }

    #[test]
    fn portable_baseline_refuses_an_absolute_path_or_cache_pointer() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::create(dir.path(), "portable", None).unwrap();
        let mut snapshot = store.project.clone();
        snapshot.assets.insert(
            "a1".into(),
            Asset {
                full_file_digest: None,
                path: "/host/source.mov".into(),
                hash: exact(),
                probe: Some(json!({"duration_ms": 1})),
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
        );
        let error = store
            .record_portable_snapshot(snapshot, "package.manifest.json", Actor::system())
            .unwrap_err();
        assert_eq!(error.code, codes::INVALID_ARGS);
        assert_eq!(error.suggested_action.as_deref(), Some("Create the project copy again from the original project, or restore a trusted earlier copy."));
    }
}
