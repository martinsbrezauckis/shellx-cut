fn validate_header(header: &Header) -> Result<u64, CutError> {
    let mut names = BTreeSet::new();
    let mut by_path = BTreeMap::new();
    let mut bytes = 0u64;
    if header.project.schema != cut_core::types::PROJECT_SCHEMA
        || header.members.len() > MAX_MEMBERS
    {
        return Err(invalid_archive());
    }
    for member in &header.members {
        if !valid_member_path(&member.path)
            || !is_exact_sha256(&member.sha256)
            || !names.insert(member.path.to_ascii_lowercase())
        {
            return Err(invalid_archive());
        }
        bytes = bytes
            .checked_add(member.bytes)
            .ok_or_else(invalid_archive)?;
        if let Some(media) = member.path.strip_prefix("media/sha256/") {
            if media.split_once('.').map(|(stem, _)| stem) != member.sha256.strip_prefix("sha256:")
            {
                return Err(invalid_archive());
            }
        }
        by_path.insert(member.path.as_str(), member.sha256.as_str());
    }
    for path in &names {
        let mut ancestor = path.as_str();
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            if names.contains(parent) {
                return Err(invalid_archive());
            }
            ancestor = parent;
        }
    }
    check_supported_project(&header.project).map_err(|_| invalid_archive())?;
    crate::dispatch::edit_tools::validate_portable_overlays(&header.project)
        .map_err(|_| invalid_archive())?;
    let referenced = referenced_asset_ids(&header.project, &[])?;
    if referenced.len() != header.project.assets.len()
        || referenced
            .iter()
            .any(|id| !header.project.assets.contains_key(id))
    {
        return Err(invalid_archive());
    }
    let mut claimed = BTreeSet::new();
    for asset in header.project.assets.values() {
        let digest = asset_digest(asset);
        if !asset.path.starts_with("media/sha256/")
            || by_path.get(asset.path.as_str()).copied() != Some(digest)
            || !is_expected_media_stage_file(asset.path.rsplit('/').next().unwrap_or(""))
        {
            return Err(invalid_archive());
        }
        claimed.insert(asset.path.as_str());
    }
    for take in &header.project.recordings {
        let expected = format!(
            "cache/screen_record/take-{:x}",
            Sha256::digest(take.id.as_bytes())
        );
        if take.capture_folder != expected
            || !header.project.assets.contains_key(&take.asset)
            || take
                .camera_asset
                .as_ref()
                .is_some_and(|id| !header.project.assets.contains_key(id))
        {
            return Err(invalid_archive());
        }
        for path in [
            &take.source,
            &take.events,
            &take.pending_plan,
            &take.applied_plan,
        ] {
            if !within_take(path, &expected) || !take.member_sha256.contains_key(path) {
                return Err(invalid_archive());
            }
        }
        for (path, digest) in &take.member_sha256 {
            if (!within_take(path, &expected) && !path.starts_with("media/sha256/"))
                || by_path.get(path.as_str()).copied() != Some(digest.as_str())
            {
                return Err(invalid_archive());
            }
            claimed.insert(path.as_str());
        }
    }
    if claimed.len() != by_path.len() {
        return Err(invalid_archive());
    }
    Ok(bytes)
}

pub(super) fn check_supported_project(project: &Project) -> Result<(), CutError> {
    let sequences = &project.sequences;
    let tracks = project
        .tracks
        .iter()
        .chain(project.nests.iter().flat_map(|nest| &nest.tracks))
        .chain(sequences.iter().flat_map(|sequence| &sequence.tracks))
        .chain(
            sequences
                .iter()
                .flat_map(|sequence| &sequence.nests)
                .flat_map(|nest| &nest.tracks),
        );
    let clip_lut = tracks.flat_map(|track| &track.clips).any(|clip| {
        let cut_core::Clip::Media(media) = clip else {
            return false;
        };
        media
            .grade
            .iter()
            .chain(media.grade_stack.iter())
            .chain(media.grade_windows.iter().map(|window| &window.grade))
            .any(|grade| grade.lut.is_some())
    });
    let adjustment_lut = project
        .adjustments
        .iter()
        .chain(sequences.iter().flat_map(|sequence| &sequence.adjustments))
        .any(|adjustment| {
            adjustment
                .grade
                .as_ref()
                .is_some_and(|grade| grade.lut.is_some())
        });
    let preset_lut = project
        .grade_presets
        .iter()
        .any(|preset| preset.grade.lut.is_some());
    if clip_lut || adjustment_lut || preset_lut {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "This project uses a linked color lookup table that cannot travel in a package.",
            "Cut cannot verify these linked color files as project media.",
        )
        .with_suggested_action(
            "Remove the linked color lookup tables before saving the package.",
        ));
    }
    Ok(())
}

fn within_take(path: &str, capture_folder: &str) -> bool {
    path.strip_prefix(capture_folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn validate_recording_plans(root: &Path, header: &Header) -> Result<(), CutError> {
    for take in &header.project.recordings {
        let contains = |path: &str| take.member_sha256.contains_key(path);
        if let Some(artifact) = &take.camera_artifact {
            // Portable camera artifacts name their copied file relative to
            // either the capture directory or the project.
            let video = artifact["video"].as_str().ok_or_else(invalid_archive)?;
            if !contains(video) && !contains(&format!("{}/{}", take.capture_folder, video)) {
                return Err(invalid_archive());
            }
        }
        for path in BTreeSet::from([&take.pending_plan, &take.applied_plan]) {
            let cut_core::store::BoundedCacheRead::Bytes(data) =
                cut_core::store::read_bounded_cache(&root.join(path), MAX_RECORDING_PLAN_BYTES)
            else {
                return Err(invalid_archive());
            };
            let plan: record_core::EditPlan =
                serde_json::from_slice(&data).map_err(|_| invalid_archive())?;
            if plan
                .webcam
                .as_ref()
                .is_some_and(|webcam| !contains(&webcam.source))
                || matches!(&plan.background, record_core::Background::Image { path } if !contains(path))
                || plan
                    .captions
                    .as_ref()
                    .is_some_and(|captions| !contains(&captions.words_path))
            {
                return Err(invalid_archive());
            }
        }
    }
    Ok(())
}

fn asset_digest(asset: &cut_core::Asset) -> &str {
    if is_exact_sha256(&asset.hash) {
        &asset.hash
    } else {
        asset.full_file_digest.as_deref().unwrap_or_default()
    }
}

fn valid_member_path(value: &str) -> bool {
    let parts: Vec<_> = value.split('/').collect();
    if value.len() > 256 || !parts.iter().all(|part| safe_component(part)) {
        return false;
    }
    match parts.as_slice() {
        ["media", "sha256", file] => is_expected_media_stage_file(file),
        ["cache", "screen_record", take, rest @ ..] => {
            !rest.is_empty()
                && take.strip_prefix("take-").is_some_and(|id| {
                    id.len() == 64
                        && id
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                })
        }
        _ => false,
    }
}

fn safe_component(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 120
        || name.starts_with('.')
        || name.ends_with('.')
        || !name
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'-' | b'_'))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|ch: char| matches!(ch, '1'..='9')))
}
