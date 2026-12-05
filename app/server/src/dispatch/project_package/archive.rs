//! The sendable file stores one bounded snapshot and a stream of checked media.
//! It carries no executable journal, directory entries, or filesystem metadata.

use super::*;

const MAGIC: &[u8; 8] = b"CUTPKG1\n";
const PREFIX_BYTES: u64 = 8 + 4 + 32;
const MAX_HEADER_BYTES: usize = 8 * 1024 * 1024;
const MAX_MEMBERS: usize = 32_768;

#[derive(Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    pub(super) project: Project,
    pub(super) members: Vec<Member>,
}

#[derive(Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Member {
    pub(super) path: String,
    pub(super) bytes: u64,
    pub(super) sha256: String,
}

pub(super) fn write(
    mut output: &File,
    package_dir: &Path,
    project: Project,
    manifest: &PackageManifest,
    cancel: &crate::jobs::JobCancellation,
    mut progress: impl FnMut(f32),
) -> Result<(String, usize, u64), CutError> {
    let header = Header {
        project,
        members: manifest
            .members
            .iter()
            .filter(|member| member.role == "media")
            .map(|member| Member {
                path: member.path.clone(),
                bytes: member.bytes,
                sha256: member.sha256.clone(),
            })
            .collect(),
    };
    let total = validate_header(&header)?;
    validate_recording_plans(package_dir, &header)?;
    let data = serde_json::to_vec(&header).map_err(|_| invalid_archive())?;
    if data.len() > MAX_HEADER_BYTES {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "This project is too large to save as one package.",
            "The project details exceed the package limit.",
        )
        .with_suggested_action(
            "Divide the edit into smaller projects and save each as a package.",
        ));
    }
    let hash = Sha256::digest(&data);
    output.write_all(MAGIC).map_err(write_error)?;
    output
        .write_all(&(data.len() as u32).to_le_bytes())
        .map_err(write_error)?;
    output.write_all(&hash).map_err(write_error)?;
    output.write_all(&data).map_err(write_error)?;
    let mut transferred = 0;
    let mut buffer = vec![0; 1024 * 1024];
    for member in &header.members {
        let mut input = cut_core::store::open_plain_file(&package_dir.join(&member.path))
            .map_err(|_| invalid_archive())?;
        transfer(
            &mut input,
            &mut output,
            member,
            cancel,
            &mut buffer,
            |count| {
                transferred += count;
                progress(transferred as f32 / total.max(1) as f32);
            },
        )?;
        if input.read(&mut [0]).map_err(read_error)? != 0 {
            return Err(invalid_archive());
        }
    }
    output.sync_all().map_err(write_error)?;
    Ok((
        format!("sha256:{hash:x}"),
        header.members.len(),
        PREFIX_BYTES + data.len() as u64 + total,
    ))
}

pub(super) fn read_header(input: &mut File) -> Result<(Header, u64), CutError> {
    let file_size = input.metadata().map_err(read_error)?.len();
    let mut magic = [0; 8];
    let mut size = [0; 4];
    let mut expected = [0; 32];
    input.read_exact(&mut magic).map_err(read_error)?;
    input.read_exact(&mut size).map_err(read_error)?;
    input.read_exact(&mut expected).map_err(read_error)?;
    let size = u32::from_le_bytes(size) as usize;
    if &magic != MAGIC
        || size == 0
        || size > MAX_HEADER_BYTES
        || PREFIX_BYTES + size as u64 > file_size
    {
        return Err(invalid_archive());
    }
    let mut data = vec![0; size];
    input.read_exact(&mut data).map_err(read_error)?;
    if Sha256::digest(&data)[..] != expected {
        return Err(invalid_archive());
    }
    let header = serde_json::from_slice(&data).map_err(|_| invalid_archive())?;
    let total = validate_header(&header)?;
    if total.checked_add(PREFIX_BYTES + size as u64) != Some(file_size) {
        return Err(invalid_archive());
    }
    Ok((header, total))
}

pub(super) fn read_media(
    input: &mut File,
    header: &Header,
    root: &Path,
    cancel: &crate::jobs::JobCancellation,
    mut progress: impl FnMut(u64),
) -> Result<(), CutError> {
    let mut buffer = vec![0; 1024 * 1024];
    let mut directories = BTreeSet::new();
    for member in &header.members {
        let path = root.join(&member.path);
        let parent = path
            .parent()
            .expect("validated archive member has a parent");
        fs::create_dir_all(parent).map_err(write_error)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(write_error)?;
        transfer(
            input,
            &mut output,
            member,
            cancel,
            &mut buffer,
            &mut progress,
        )?;
        output.sync_all().map_err(write_error)?;
        for directory in parent
            .ancestors()
            .take_while(|directory| *directory != root)
        {
            directories.insert(directory.to_path_buf());
        }
    }
    if input.read(&mut [0]).map_err(read_error)? != 0 {
        return Err(invalid_archive());
    }
    validate_recording_plans(root, header)?;
    for directory in directories.iter().rev() {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        sync_dir(directory).map_err(|_| save_error())?;
    }
    Ok(())
}

fn transfer(
    source: &mut impl Read,
    target: &mut impl Write,
    member: &Member,
    cancel: &crate::jobs::JobCancellation,
    buffer: &mut [u8],
    mut progress: impl FnMut(u64),
) -> Result<(), CutError> {
    let mut remaining = member.bytes;
    let mut hash = Sha256::new();
    while remaining > 0 {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let count = remaining.min(buffer.len() as u64) as usize;
        let chunk = &mut buffer[..count];
        source.read_exact(chunk).map_err(read_error)?;
        target.write_all(chunk).map_err(write_error)?;
        hash.update(chunk);
        remaining -= count as u64;
        progress(count as u64);
    }
    if format!("sha256:{:x}", hash.finalize()) == member.sha256 {
        Ok(())
    } else {
        Err(invalid_archive())
    }
}

include!("archive_validation.rs");

pub(super) fn invalid_archive() -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "Cut could not verify the project package.",
        "The package has missing, changed, or unsupported contents.",
    )
    .with_suggested_action("Ask for a new copy of the project package, then open it again.")
}

fn read_error(error: std::io::Error) -> CutError {
    if error.kind() == std::io::ErrorKind::UnexpectedEof {
        return invalid_archive();
    }
    CutError::new(
        error_codes::IO,
        "Cut could not read the project package.",
        "A package file could not be read.",
    )
    .with_suggested_action("Check access to the package and try again.")
}

fn write_error(error: std::io::Error) -> CutError {
    super::log_package_io_error(&error);
    if error.kind() == std::io::ErrorKind::StorageFull {
        return disk_space_error();
    }
    save_error()
}

pub(super) fn save_error() -> CutError {
    CutError::new(
        error_codes::IO,
        "Cut could not save the project package.",
        "A package file could not be saved.",
    )
    .with_suggested_action(
        "Check that the destination is writable and has enough free space, then try again.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;

    #[test]
    fn refuses_a_header_outside_the_size_limit() {
        for size in [0, MAX_HEADER_BYTES + 1] {
            let mut input = tempfile::tempfile().unwrap();
            input.write_all(MAGIC).unwrap();
            input.write_all(&(size as u32).to_le_bytes()).unwrap();
            input.write_all(&[0; 32]).unwrap();
            input.rewind().unwrap();
            assert!(read_header(&mut input).is_err());
        }
    }

    #[test]
    fn checks_total_file_length_and_header_fingerprint() {
        let header = Header {
            project: Project::new("Test package", Default::default()),
            members: Vec::new(),
        };
        let data = serde_json::to_vec(&header).unwrap();
        let mut input = tempfile::tempfile().unwrap();
        input.write_all(MAGIC).unwrap();
        input.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
        input.write_all(&Sha256::digest(&data)).unwrap();
        input.write_all(&data).unwrap();
        input.rewind().unwrap();
        assert_eq!(read_header(&mut input).unwrap().1, 0);

        input.write_all(&[0]).unwrap();
        input.rewind().unwrap();
        assert!(read_header(&mut input).is_err());

        let length = PREFIX_BYTES + data.len() as u64;
        input.set_len(length - 1).unwrap();
        input.rewind().unwrap();
        assert!(read_header(&mut input).is_err());

        input.set_len(length).unwrap();
        input.rewind().unwrap();
        assert!(read_header(&mut input).is_err());
    }

    #[test]
    fn refuses_member_names_that_cannot_travel_between_platforms() {
        let take = format!("cache/screen_record/take-{}", "a".repeat(64));
        assert!(valid_member_path(&format!("{take}/events.json")));
        for component in ["", ".", "..", "C:", "AUX.txt", "events. ", "events."] {
            assert!(!valid_member_path(&format!("{take}/{component}")));
        }
        assert!(!valid_member_path(&format!("/{take}/events.json")));
    }

    #[test]
    fn refuses_more_than_the_maximum_number_of_members() {
        let paths = (0..MAX_MEMBERS - 4).map(|index| format!("caption-{index}.json"));
        assert!(validate_header(&header_with_recording(paths.clone())).is_ok());
        let header = header_with_recording(paths.chain(["extra.json".to_owned()]));
        assert!(validate_header(&header).is_err());
    }

    #[test]
    fn refuses_case_collisions_and_members_beneath_a_file() {
        assert!(validate_header(&header_with_recording([])).is_ok());
        for duplicate in ["events.JSON", "events.json/words.json"] {
            assert!(validate_header(&header_with_recording([duplicate.to_owned()])).is_err());
        }
    }

    fn header_with_recording(paths: impl IntoIterator<Item = String>) -> Header {
        let id = "take";
        let folder = format!("cache/screen_record/take-{:x}", Sha256::digest(id));
        let hex = "a".repeat(64);
        let digest = format!("sha256:{hex}");
        let media = format!("media/sha256/{hex}.mp4");
        let source = format!("{folder}/source.mp4");
        let events = format!("{folder}/events.json");
        let plan = format!("{folder}/plan.json");
        let mut project = Project::new("Test package", Default::default());
        project.assets.insert(
            "baked".into(),
            serde_json::from_value(json!({"path":media,"hash":digest})).unwrap(),
        );
        let mut members = [source.clone(), events.clone(), plan.clone()]
            .into_iter()
            .chain(paths.into_iter().map(|name| format!("{folder}/{name}")))
            .map(|path| Member {
                path,
                bytes: 0,
                sha256: digest.clone(),
            })
            .collect::<Vec<_>>();
        let digests = members
            .iter()
            .map(|member| (&member.path, &member.sha256))
            .collect::<BTreeMap<_, _>>();
        project.recordings.push(serde_json::from_value(json!({
            "id":id,"capture_folder":folder,"source":source,"events":events,"pending_plan":plan,
            "applied_plan":plan,"member_sha256":digests,"clip_ids":[],"asset":"baked","segments":[]
        })).unwrap());
        members.push(Member {
            path: media,
            bytes: 0,
            sha256: digest,
        });
        Header { project, members }
    }
}
