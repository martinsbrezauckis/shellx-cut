//! Corpus replay tool (test code only; does nothing unless `CORPUS_DIR` is set).
//!
//! Walks `CORPUS_DIR` for project folders (a folder holding `ops.jsonl`) and
//! for bare `*.jsonl` journals, copies each into a scratch folder and replays
//! it three ways: a warm `ProjectStore::open` (cached project.json and cached
//! snapshots as shipped), a cold `ProjectStore::open` (caches removed, so the
//! whole journal is replayed), and `rebuild_from_log` on the parsed records.
//! One TSV line per project goes to `CORPUS_OUT` (default: stdout), followed
//! by a summary line. Used to prove that a validator change refuses no
//! project that an earlier build opened.

use std::path::{Path, PathBuf};

use cut_core::{rebuild_from_log, OpRecord, ProjectStore};

fn collect(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.path());
    if root.join("ops.jsonl").is_file() {
        out.push(root.to_path_buf());
    }
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == ".history-snapshots") {
                continue;
            }
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "jsonl")
            && path.file_name().is_some_and(|n| n != "ops.jsonl")
        {
            out.push(path);
        }
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\n', '\t', '\r'], " ")
}

fn parse_records(path: &Path) -> Result<Vec<OpRecord>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<OpRecord>(line).map_err(|e| e.to_string()))
        .collect()
}

#[test]
fn replay_corpus_when_asked() {
    let Ok(root) = std::env::var("CORPUS_DIR") else {
        return;
    };
    let mut found = Vec::new();
    collect(Path::new(&root), &mut found);
    let scratch = tempfile::tempdir().unwrap();
    let mut lines = Vec::new();
    let (mut projects, mut records, mut refused, mut unparsable) = (0usize, 0usize, 0usize, 0usize);
    for (i, item) in found.iter().enumerate() {
        let dir = scratch.path().join(format!("w{i}"));
        let journal = if item.is_dir() {
            copy_tree(item, &dir);
            dir.join("ops.jsonl")
        } else {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::copy(item, dir.join("ops.jsonl")).unwrap();
            dir.join("ops.jsonl")
        };
        let parsed = parse_records(&journal);
        let rebuild = match &parsed {
            Ok(recs) => match rebuild_from_log(recs) {
                Ok(_) => "ok".to_string(),
                Err(e) => format!("REFUSED {}: {}", e.code, one_line(&e.cause)),
            },
            Err(e) => format!("UNPARSABLE {}", one_line(e)),
        };
        let count = parsed.as_ref().map(Vec::len).unwrap_or(0);
        let warm = match ProjectStore::open(&dir) {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("REFUSED {}: {}", e.code, one_line(&e.cause)),
        };
        // Cold: drop every cache so the open replays the whole journal.
        let cold_dir = scratch.path().join(format!("c{i}"));
        std::fs::create_dir_all(&cold_dir).unwrap();
        std::fs::copy(&journal, cold_dir.join("ops.jsonl")).unwrap();
        let cold = match ProjectStore::open(&cold_dir) {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("REFUSED {}: {}", e.code, one_line(&e.cause)),
        };
        projects += 1;
        records += count;
        if parsed.is_err() {
            unparsable += 1;
        } else if rebuild != "ok" || warm != "ok" || cold != "ok" {
            refused += 1;
        }
        lines.push(format!(
            "{}\t{}\twarm={}\tcold={}\trebuild={}",
            item.display(),
            count,
            warm,
            cold,
            rebuild
        ));
    }
    lines.push(format!(
        "SUMMARY projects={projects} records={records} refused_or_failed={refused} unparsable={unparsable}"
    ));
    let body = lines.join("\n") + "\n";
    match std::env::var("CORPUS_OUT") {
        Ok(path) => std::fs::write(path, body).unwrap(),
        Err(_) => print!("{body}"),
    }
}
