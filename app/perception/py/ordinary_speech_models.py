#!/usr/bin/env python3
"""Prepare and load ordinary installed-app speech models without a host cache.

Runner-native input stays separate: when its context exists, the caller must
use the sealed model chosen by native_runtime_models. Ordinary installed apps
keep downloaded ONNX files below the app-data perception directory that the
Rust sidecar provisioner owns.
"""
from __future__ import annotations

import argparse
from contextlib import contextmanager
import gc
import hashlib
import inspect
import json
import os
from pathlib import Path
import shutil
import stat
import sys
import tempfile
from urllib.request import urlopen

from native_runtime_models import context_requested


class OrdinarySpeechModelError(RuntimeError):
    """An ordinary installed-app speech model cannot be prepared safely."""


class WhisperxVadIntegrityError(OrdinarySpeechModelError):
    """The packaged voice detector does not match the pinned publication."""


def default_model_root() -> Path:
    """Return Rust's appdata_sidecar_dir()/models location."""
    if sys.platform == "win32":
        base = os.environ.get("LOCALAPPDATA")
        if not base:
            raise OrdinarySpeechModelError("LOCALAPPDATA is required for the speech model directory")
        return Path(base) / "ShellX Cut" / "perception" / "models"
    if sys.platform == "darwin":
        home = os.environ.get("HOME")
        if not home:
            raise OrdinarySpeechModelError("HOME is required for the speech model directory")
        return Path(home) / "Library" / "Application Support" / "ShellX Cut" / "perception" / "models"
    base = os.environ.get("XDG_DATA_HOME")
    if base:
        return Path(base) / "shellx-cut" / "perception" / "models"
    home = os.environ.get("HOME")
    if not home:
        raise OrdinarySpeechModelError("HOME or XDG_DATA_HOME is required for the speech model directory")
    return Path(home) / ".local" / "share" / "shellx-cut" / "perception" / "models"


def _checked_root(root: Path | str | None) -> Path:
    candidate = default_model_root() if root is None else Path(root)
    if not candidate.is_absolute() or ".." in candidate.parts:
        raise OrdinarySpeechModelError("speech model root must be an absolute path without parent traversal")
    if candidate.is_symlink():
        raise OrdinarySpeechModelError("The model folder is a link; remove the link and retry.")
    return candidate


def _safe_child(root: Path, path: Path) -> None:
    """Refuse links and traversal before a preparer writes, moves or deletes."""
    try:
        relative = path.relative_to(root)
        if ".." in relative.parts or root.is_symlink():
            raise ValueError("link or parent traversal")
        current = root
        for part in relative.parts:
            current = current / part
            if current.is_symlink():
                raise ValueError("link")
        if not path.parent.resolve().is_relative_to(root.resolve()):
            raise ValueError("outside model root")
    except (OSError, ValueError) as error:
        raise OrdinarySpeechModelError(
            f"The model folder contains a link or path outside its safe directory: {path}; remove the link and retry."
        ) from error


def _safe_stage(root: Path, stage: Path) -> None:
    _safe_child(root, stage)
    if stage.exists() and not stage.is_dir():
        raise OrdinarySpeechModelError("The model staging path is not a safe directory.")
    if stage.is_dir():
        def fail_walk(error):
            raise error
        try:
            for parent, directories, files in os.walk(stage, followlinks=False, onerror=fail_walk):
                for name in directories + files:
                    _safe_child(root, Path(parent) / name)
        except OSError as error:
            raise OrdinarySpeechModelError("The model staging folder could not be checked safely; check its permissions and retry.") from error


def _safe_model_paths(root: Path, final: Path, stage: Path, lock: Path, files: list[dict]) -> None:
    _safe_child(root, lock)
    _safe_child(root, final)
    _safe_stage(root, stage)
    for item in files:
        relative = Path(item["path"])
        if relative.is_absolute() or ".." in relative.parts:
            raise OrdinarySpeechModelError("The model file path is outside its safe directory.")
        _safe_child(root, final / relative)
        _safe_child(root, stage / relative)


def _checked_model(model: str) -> str:
    if not isinstance(model, str):
        raise OrdinarySpeechModelError("speech model identifier must be a nonempty string")
    model = model.strip()
    if not model or "\0" in model:
        raise OrdinarySpeechModelError("speech model identifier must be a nonempty string without NUL")
    return model


def _model_key(model: str) -> str:
    """Give any library-supported model identifier a deterministic safe leaf."""
    return hashlib.sha256(model.encode("utf-8")).hexdigest()


@contextmanager
def _exclusive_lock(path: Path, timeout_seconds: float = 120.0):
    """Serialize one model stage, publish, and load cycle with filelock."""
    from filelock import FileLock, Timeout

    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        with FileLock(str(path), timeout=timeout_seconds):
            yield
    except Timeout as error:
        raise OrdinarySpeechModelError(f"timed out waiting for speech model lock: {path}") from error


def _strict_local_load(model: str, directory: Path, providers):
    import onnx_asr

    return onnx_asr.load_model(model, path=directory, providers=providers)


def _load_published_model(model: str, directory: Path, providers):
    try:
        return _strict_local_load(model, directory, providers)
    except Exception as error:  # noqa: BLE001 - preserve the loader cause without an online fallback
        raise OrdinarySpeechModelError(
            f"ordinary local speech model is unusable at {directory}; it was preserved and was not replaced: {error}"
        ) from error


def _resumable_stage_load(model: str, directory: Path, providers, missing: list[dict]):
    """Download only required pinned files; verification happens before loading."""
    del providers
    entry = _model_manifest(model)
    if entry is None:
        raise OrdinarySpeechModelError("This custom model must already exist locally; Cut cannot download an unpinned model.")
    _download_hf(entry, directory, missing)


def _model_paths(model: str, root: Path) -> tuple[Path, Path, Path]:
    key = _model_key(model)
    return root / key, root / f".{key}.staging", root / f".{key}.lock"


_MANIFEST = json.loads(Path(__file__).with_name("caption_model_manifest.json").read_text(encoding="utf-8"))


def _model_manifest(model: str) -> dict | None:
    return _MANIFEST["onnx"].get(model)


def _file_has_size(path: Path, size: int) -> bool:
    try:
        return path.is_file() and path.stat().st_size == size
    except OSError:
        return False


def _files_complete(directory: Path, files: list[dict]) -> bool:
    return bool(files) and all(_file_has_size(directory / item["path"], item["size"]) for item in files)


def _known_model_missing_files(model: str, final: Path) -> bool:
    entry = _model_manifest(model)
    return entry is not None and not _files_complete(final, entry["files"])


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as src:
        for chunk in iter(lambda: src.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _file_identity(path: Path, size: int) -> dict | None:
    try:
        stat = path.stat()
        if not path.is_file() or stat.st_size != size:
            return None
        return {"size": size, "mtime_ns": stat.st_mtime_ns, "ctime_ns": stat.st_ctime_ns,
                "device": stat.st_dev, "inode": stat.st_ino}
    except OSError:
        return None


def _verification_record(root: Path, directory: Path, entry: dict) -> tuple[Path, dict]:
    identity = {"directory": str(directory.resolve()), "publication": entry}
    key = hashlib.sha256(json.dumps(identity, sort_keys=True).encode()).hexdigest()
    path = root / ".cut-verified" / f"{key}.json"
    _safe_child(root, path)
    try:
        record = json.loads(path.read_text(encoding="utf-8"))
        if record.get("identity") != identity or not isinstance(record.get("files"), dict):
            raise ValueError("wrong verification record")
    except (OSError, ValueError, TypeError, AttributeError):
        record = {"identity": identity, "files": {}}
    return path, record


def _write_verification_record(root: Path, path: Path, record: dict) -> None:
    _safe_child(root, path)
    path.parent.mkdir(parents=True, exist_ok=True)
    # A fresh exclusive temporary file prevents writing through a planted link.
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent,
                                     prefix=".verify-", delete=False) as tmp:
        temporary = Path(tmp.name)
        try:
            json.dump(record, tmp, sort_keys=True)
        except BaseException:
            temporary.unlink(missing_ok=True)
            raise
    try:
        _safe_child(root, path)
        _safe_child(root, temporary)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def _unverified_files(root: Path, directory: Path, entry: dict) -> list[dict]:
    """Hash exact-length unrecorded files once, without changing Doctor's length-only check."""
    record_path, record = _verification_record(root, directory, entry)
    missing, changed = [], False
    for item in entry["files"]:
        path = directory / item["path"]
        identity = _file_identity(path, item["size"])
        if identity is None:
            missing.append(item)
            continue
        if record["files"].get(item["path"]) == identity:
            continue
        try:
            matches = _sha256_file(path) == item["sha256"] and _file_identity(path, item["size"]) == identity
        except OSError as error:
            raise OrdinarySpeechModelError(f"The model file could not be read for verification: {path}; check permissions and retry.") from error
        if matches:
            record["files"][item["path"]] = identity
            changed = True
        else:
            missing.append(item)
    if changed:
        _write_verification_record(root, record_path, record)
    return missing


def _record_published(root: Path, directory: Path, entry: dict, files: list[dict]) -> None:
    if not files:
        return
    record_path, record = _verification_record(root, directory, entry)
    for item in files:
        identity = _file_identity(directory / item["path"], item["size"])
        if identity is None:
            raise OrdinarySpeechModelError("The verified model file changed while being saved; retry the download.")
        record["files"][item["path"]] = identity
    _write_verification_record(root, record_path, record)


def _download_hf(entry: dict, stage: Path, missing: list[dict]) -> None:
    if not missing:
        return
    from huggingface_hub import snapshot_download

    # The hub also writes private resume files below .cache. Unlink any
    # existing hard links there (and elsewhere in the stage) before handing it
    # the directory; single-link resume data remains available.
    def fail_walk(error):
        raise error
    try:
        for parent, _directories, files in os.walk(stage, followlinks=False, onerror=fail_walk):
            for name in files:
                path = Path(parent) / name
                if path.lstat().st_nlink > 1:
                    path.unlink()
    except OSError as error:
        raise OrdinarySpeechModelError("The model staging folder could not be checked safely; check its permissions and retry.") from error
    # Preserve single-link regular outputs so the hub can reuse a completed
    # download. Remove unsafe entries without following links; nonempty
    # directories are refused rather than recursively deleted.
    for item in missing:
        path = stage / item["path"]
        try:
            info = path.lstat()
        except FileNotFoundError:
            continue
        try:
            if stat.S_ISDIR(info.st_mode):
                path.rmdir()
            elif not stat.S_ISREG(info.st_mode) or info.st_nlink > 1:
                path.unlink()
        except OSError as error:
            raise OrdinarySpeechModelError(f"The model staging entry could not be removed safely: {path}; check it and retry.") from error
    options = {"repo_id": entry["repo"], "revision": entry["revision"], "local_dir": str(stage),
               "allow_patterns": [item["path"] for item in missing]}
    # Older hub releases defaulted to symlinks into their global cache. Newer
    # releases removed this option and already write regular local files.
    if "local_dir_use_symlinks" in inspect.signature(snapshot_download).parameters:
        options["local_dir_use_symlinks"] = False
    snapshot_download(**options)


def _verify_downloads(stage: Path, files: list[dict]) -> None:
    """Verify all stage bytes before replacing even one existing file."""
    for item in files:
        path = stage / item["path"]
        try:
            if path.is_symlink() or not path.resolve().is_relative_to(stage.resolve()) or not _file_has_size(path, item["size"]):
                raise ValueError("wrong file size")
            if _sha256_file(path) != item["sha256"]:
                raise ValueError("wrong SHA-256")
        except (OSError, ValueError) as error:
            try:
                if path.parent.resolve().is_relative_to(stage.resolve()) and (path.is_file() or path.is_symlink()):
                    path.unlink(missing_ok=True)
            except OSError:
                pass
            raise OrdinarySpeechModelError(f"The model download failed its integrity check for {item['path']}; retry the download.") from error


def _publish_missing(stage: Path, final: Path, files: list[dict]) -> None:
    final.mkdir(parents=True, exist_ok=True)
    for item in files:
        target = final / item["path"]
        if not target.resolve().is_relative_to(final.resolve()):
            raise OrdinarySpeechModelError("speech model repair would leave its directory")
        try:
            target.parent.mkdir(parents=True, exist_ok=True)
            os.replace(stage / item["path"], target)
        except OSError as error:
            raise OrdinarySpeechModelError(f"The downloaded model file {item['path']} could not be saved; check disk space and retry.") from error


def _prepare_locked(model: str, root: Path, providers) -> Path:
    final, stage, lock = _model_paths(model, root)
    entry = _model_manifest(model)
    _safe_model_paths(root, final, stage, lock, entry["files"] if entry else [])
    if final.exists() and not final.is_dir():
        raise OrdinarySpeechModelError(f"ordinary speech model path is not a directory: {final}")
    if entry is None:
        if final.is_dir():
            return final
        raise OrdinarySpeechModelError("This custom model must already exist locally; Cut cannot download an unpinned model.")
    missing = _unverified_files(root, final, entry)
    if not missing:
        return final
    stage.mkdir(parents=True, exist_ok=True)
    _resumable_stage_load(model, stage, providers, missing)
    _safe_model_paths(root, final, stage, lock, entry["files"])
    _verify_downloads(stage, missing)
    _publish_missing(stage, final, missing)
    _record_published(root, final, entry, missing)
    return final


def _checked_inputs(model: str, root: Path | str | None) -> tuple[str, Path]:
    if context_requested():
        raise OrdinarySpeechModelError("Runner native context requires its admitted speech model route")
    return _checked_model(model), _checked_root(root)


def prepare_model(model: str, root: Path | str | None = None, providers=None) -> Path:
    """Resume and publish a model; the caller can then strict-load the final leaf."""
    model, root = _checked_inputs(model, root)
    final, stage, lock = _model_paths(model, root)
    entry = _model_manifest(model)
    _safe_model_paths(root, final, stage, lock, entry["files"] if entry else [])
    with _exclusive_lock(lock):
        return _prepare_locked(model, root, providers)


def load_ordinary_model(model: str, root: Path | str | None = None, providers=None):
    """Prepare if needed, then load the published local leaf once under its lock."""
    model, root = _checked_inputs(model, root)
    final, stage, lock = _model_paths(model, root)
    entry = _model_manifest(model)
    _safe_model_paths(root, final, stage, lock, entry["files"] if entry else [])
    with _exclusive_lock(lock):
        final = _prepare_locked(model, root, providers)
        adapter = _load_published_model(model, final, providers)
        if model not in {"nemo-parakeet-tdt-0.6b-v2", "nemo-parakeet-tdt-0.6b-v3", "nemo-canary-1b-v2"} and any(p.is_file() for p in final.rglob("*")):
            files = _aligner_inventory(final)
            temporary = final / ".inventory.tmp"
            inventory = final / ".cut-inventory.json"
            _safe_child(root, temporary)
            _safe_child(root, inventory)
            temporary.unlink(missing_ok=True)
            with temporary.open("x", encoding="utf-8") as output:
                json.dump({"language": model, "files": files}, output, sort_keys=True)
            os.replace(temporary, inventory)
        return adapter


def mms_fa_dir(root: Path | str | None = None) -> Path:
    """Return the ordinary app-owned MMS_FA aligner directory."""
    return _checked_root(root) / "mms-fa"


def existing_mms_fa_dir(root: Path | str | None = None) -> Path | None:
    """Return an existing local directory holding MMS_FA `model.pt`, if any."""
    app_dir = mms_fa_dir(root)
    if _files_complete(app_dir, _MANIFEST["mms_fa"]["files"]):
        return app_dir
    try:
        import torch.hub

        hub_checkpoints = Path(torch.hub.get_dir()) / "checkpoints"
        if _files_complete(hub_checkpoints, _MANIFEST["mms_fa"]["files"]):
            return hub_checkpoints
    except Exception:  # noqa: BLE001
        pass
    return None


def prepare_mms_fa(root: Path | str | None = None) -> Path:
    """Prepare and verify torchaudio MMS_FA aligner weights without partial publishes."""
    if context_requested():
        raise OrdinarySpeechModelError("Runner native context requires its admitted speech model route")
    root_path = _checked_root(root)
    final_dir = mms_fa_dir(root_path)
    stage_dir = root_path / ".mms-fa.staging"
    lock = root_path / ".mms-fa.lock"
    entry = _MANIFEST["mms_fa"]
    _safe_model_paths(root_path, final_dir, stage_dir, lock, entry["files"])
    with _exclusive_lock(lock):
        _safe_model_paths(root_path, final_dir, stage_dir, lock, entry["files"])
        existing = existing_mms_fa_dir(root_path)
        if existing is not None and not _unverified_files(root_path, existing, entry):
            import torchaudio

            verify_mms_bundle(torchaudio.pipelines.MMS_FA)
            model = torchaudio.pipelines.MMS_FA.get_model(dl_kwargs={"model_dir": str(existing)})
            del model
            gc.collect()
            return existing
        stage_dir.mkdir(parents=True, exist_ok=True)
        staged_file = stage_dir / entry["files"][0]["path"]
        if not _file_has_size(staged_file, entry["files"][0]["size"]):
            staged_file.unlink(missing_ok=True)
            with urlopen(entry["url"]) as source, staged_file.open("xb") as target:
                shutil.copyfileobj(source, target, length=1024 * 1024)
        _safe_model_paths(root_path, final_dir, stage_dir, lock, entry["files"])
        _verify_downloads(stage_dir, entry["files"])
        _publish_missing(stage_dir, final_dir, entry["files"])
        _record_published(root_path, final_dir, entry, entry["files"])
        return final_dir


def whisper_model_name(model: str) -> str:
    """Normalize `whisperx-<name>` / `whisper-<name>` (with optional `@device`) to `<name>`."""
    cleaned = _checked_model(model).split("@", 1)[0].strip()
    lowered = cleaned.lower()
    for prefix in ("whisperx-", "whisper-"):
        if lowered.startswith(prefix):
            cleaned = cleaned[len(prefix):].strip()
            break
    if not cleaned:
        raise OrdinarySpeechModelError("whisper model name must be nonempty")
    return cleaned


def _whisper_paths(model_name: str, root: Path) -> tuple[Path, Path, Path]:
    key = _model_key(f"whisper:{model_name}")
    return root / key, root / f".{key}.staging", root / f".{key}.lock"


def _whisper_manifest(model_name: str) -> dict | None:
    name = {"large": "large-v3", "turbo": "large-v3-turbo"}.get(model_name, model_name)
    return _MANIFEST["whisper"].get(name)


def _whisper_dir_complete(directory: Path, model_name: str | None = None) -> bool:
    entry = _whisper_manifest(model_name or "")
    return entry is not None and _files_complete(directory, entry["files"])


def find_prepared_whisper_dir(model_name: str, root: Path | str | None = None) -> Path | None:
    """Return a complete app-owned Whisper CTranslate2 directory if present."""
    if context_requested():
        return None
    normalized = whisper_model_name(model_name)
    final, _, _ = _whisper_paths(normalized, _checked_root(root))
    if _whisper_dir_complete(final, normalized):
        return final
    entry = _whisper_manifest(normalized)
    if entry is None:
        return None
    hub = os.environ.get("HF_HUB_CACHE")
    if not hub:
        hf_home = os.environ.get("HF_HOME")
        cache_home = os.environ.get("XDG_CACHE_HOME") or str(Path.home() / ".cache")
        hub = str(Path(hf_home) / "hub") if hf_home else str(Path(cache_home) / "huggingface" / "hub")
    cached = Path(hub) / f"models--{entry['repo'].replace('/', '--')}" / "snapshots" / entry["revision"]
    return cached if _whisper_dir_complete(cached, normalized) else None


def prepare_whisper_model(model: str, root: Path | str | None = None) -> Path:
    """Download, verify, and atomically publish a Whisper CTranslate2 model."""
    _, root_path = _checked_inputs(model, root)
    name = whisper_model_name(model)
    final, stage, lock = _whisper_paths(name, root_path)
    entry = _whisper_manifest(name)
    if entry is None:
        raise OrdinarySpeechModelError("This Whisper model has no pinned published manifest; choose a supported model.")
    _safe_model_paths(root_path, final, stage, lock, entry["files"])
    with _exclusive_lock(lock):
        _safe_model_paths(root_path, final, stage, lock, entry["files"])
        from faster_whisper import WhisperModel
        existing = find_prepared_whisper_dir(name, root_path)
        if existing is not None and not _unverified_files(root_path, existing, entry):
            try:
                loaded = WhisperModel(str(existing), device="cpu", compute_type="int8")
                del loaded
                gc.collect()
                return existing
            except Exception as error:  # noqa: BLE001 - preserve existing folder
                raise OrdinarySpeechModelError(
                    f"ordinary local whisper model is unusable at {existing}; it was preserved and was not replaced: {error}"
                ) from error

        if final.exists() and not final.is_dir():
            raise OrdinarySpeechModelError(f"ordinary whisper model path is not a directory: {final}")
        missing = _unverified_files(root_path, final, entry)
        stage.mkdir(parents=True, exist_ok=True)
        _download_hf(entry, stage, missing)
        _safe_model_paths(root_path, final, stage, lock, entry["files"])
        _verify_downloads(stage, missing)
        _publish_missing(stage, final, missing)
        _record_published(root_path, final, entry, missing)
        loaded = WhisperModel(str(final), device="cpu", compute_type="int8")
        del loaded
        gc.collect()
        return final


def _aligner_language(language: str) -> str:
    if not isinstance(language, str):
        raise OrdinarySpeechModelError("Choose a supported transcription language before preparing its word aligner")
    language = language.strip().lower()
    if not language or len(language) > 8 or not language.isascii() or not language.isalpha():
        raise OrdinarySpeechModelError("Choose a supported transcription language before preparing its word aligner")
    return language


def _whisper_aligner_paths(language: str, root: Path) -> tuple[Path, Path, Path]:
    key = _model_key(_aligner_language(language))
    parent = root / "whisper-aligners"
    return parent / key, parent / f".{key}.staging", parent / f".{key}.lock"


def _aligner_inventory(directory: Path) -> list[dict]:
    root = directory.resolve()
    entries = []
    for path in sorted(directory.rglob("*")):
        relative = path.relative_to(directory)
        if any(part in {".cache", ".locks"} for part in relative.parts) or relative.name in {"inventory.json", ".cut-inventory.json", ".inventory.tmp"}:
            continue
        if not path.is_file():
            continue
        if not path.resolve().is_relative_to(root):
            raise OrdinarySpeechModelError("word aligner cache contains a path outside its directory")
        size = path.stat().st_size
        if size > 0:
            entries.append({"path": relative.as_posix(), "size": size})
    if not entries or len(entries) > 4096:
        raise OrdinarySpeechModelError("word aligner has no usable local files")
    return entries


def find_prepared_whisper_aligner(language: str, root: Path | str | None = None) -> Path | None:
    """Locate the exact pinned language aligner, without network access."""
    try:
        language = _aligner_language(language)
        final, _, _ = _whisper_aligner_paths(language, _checked_root(root))
        entry = _MANIFEST["torch_aligner"].get(language) or _MANIFEST["whisper_aligner"].get(language)
        if entry is None:
            return None
        if _files_complete(final, entry["files"]):
            return final
        if "repo" in entry:
            cached = final / f"models--{entry['repo'].replace('/', '--')}" / "snapshots" / entry["revision"]
            if _files_complete(cached, entry["files"]):
                return cached
        return None
    except (OSError, ValueError, TypeError, OrdinarySpeechModelError):
        return None


def prepare_whisper_aligner(language: str, root: Path | str | None = None) -> Path:
    """Fetch and hash-check the selected language's pinned word aligner."""
    if context_requested():
        raise OrdinarySpeechModelError("Runner native context requires its admitted speech model route")
    language = _aligner_language(language)
    root_path = _checked_root(root)
    final, stage, lock = _whisper_aligner_paths(language, root_path)
    entry = _MANIFEST["torch_aligner"].get(language) or _MANIFEST["whisper_aligner"].get(language)
    if entry is None:
        raise OrdinarySpeechModelError(f"No pinned word aligner is available for language {language}.")
    _safe_model_paths(root_path, final, stage, lock, entry["files"])
    with _exclusive_lock(lock):
        _safe_model_paths(root_path, final, stage, lock, entry["files"])
        existing = find_prepared_whisper_aligner(language, root_path)
        if existing is not None and not _unverified_files(root_path, existing, entry):
            return existing
        if final.exists() and not final.is_dir():
            raise OrdinarySpeechModelError(f"word aligner path is not a directory: {final}")
        missing = _unverified_files(root_path, final, entry)
        stage.mkdir(parents=True, exist_ok=True)
        if "repo" in entry:
            _download_hf(entry, stage, missing)
        else:
            for item in missing:
                target = stage / item["path"]
                if not _file_has_size(target, item["size"]):
                    target.unlink(missing_ok=True)
                    with urlopen(entry["url"]) as source, target.open("xb") as output:
                        shutil.copyfileobj(source, output, length=1024 * 1024)
        _safe_model_paths(root_path, final, stage, lock, entry["files"])
        _verify_downloads(stage, missing)
        _publish_missing(stage, final, missing)
        _record_published(root_path, final, entry, missing)
        import whisperx
        kwargs = whisper_aligner_load_args(language, final)
        model, metadata = whisperx.load_align_model(language_code=language, device="cpu", **kwargs)
        del model, metadata
        gc.collect()
        return final


def verify_whisperx_vad(root: Path | str | None = None, assets_dir: Path | None = None) -> Path:
    """Verify the packaged voice detector once without modifying the runtime."""
    if context_requested():
        raise OrdinarySpeechModelError("Runner native context requires its admitted speech model route")
    root_path = _checked_root(root)
    if assets_dir is None:
        import whisperx.vads.pyannote as vad
        assets_dir = Path(vad.__file__).resolve().parent.parent / "assets"
    assets_dir = Path(assets_dir)
    lock = root_path / ".whisperx-vad.lock"
    _safe_child(root_path, lock)
    with _exclusive_lock(lock):
        if _unverified_files(root_path, assets_dir, _MANIFEST["whisperx_vad"]):
            raise WhisperxVadIntegrityError("The WhisperX voice detector failed verification; repair the captions tools and retry.")
    return assets_dir / _MANIFEST["whisperx_vad"]["files"][0]["path"]


def verify_mms_bundle(bundle) -> None:
    if getattr(bundle, "_path", None) != _MANIFEST["mms_fa"]["url"]:
        raise OrdinarySpeechModelError("The MMS_FA runtime changed its model URL; the pinned aligner cannot be used safely.")


def whisper_aligner_load_args(language: str, directory: Path) -> dict:
    """Use only the verified local aligner; never implicitly fetch an HF main."""
    language = _aligner_language(language)
    if language in _MANIFEST["whisper_aligner"]:
        return {"model_name": str(directory)}
    entry = _MANIFEST["torch_aligner"].get(language)
    if entry is None:
        raise OrdinarySpeechModelError(f"No pinned word aligner is available for language {language}.")
    import torchaudio
    bundle = getattr(torchaudio.pipelines, entry["bundle"], None)
    if getattr(bundle, "_path", None) != entry["files"][0]["path"]:
        raise OrdinarySpeechModelError("The word aligner runtime changed its model path; the pinned aligner cannot be used safely.")
    return {"model_name": entry["bundle"], "model_dir": str(directory)}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="prepare one ordinary ShellX Cut speech model")
    parser.add_argument("--prepare", action="store_true", help="prepare and verify an ONNX model without transcription")
    parser.add_argument("--prepare-aligner", action="store_true", help="prepare and verify the Canary MMS_FA aligner")
    parser.add_argument("--prepare-whisper", action="store_true", help="prepare and verify a Whisper CTranslate2 model")
    parser.add_argument("--prepare-whisper-aligner", action="store_true", help="prepare the selected language's word aligner")
    parser.add_argument("--verify-whisperx-vad", action="store_true", help="verify the packaged WhisperX voice detector")
    parser.add_argument("--language")
    parser.add_argument("--model")
    parser.add_argument("--root", type=Path, help="absolute ordinary speech-model root")
    args = parser.parse_args(argv)
    if args.verify_whisperx_vad:
        try:
            path = verify_whisperx_vad(args.root)
        except WhisperxVadIntegrityError:
            print(json.dumps({"voice_detector_verified": False}, sort_keys=True))
        except OrdinarySpeechModelError as error:
            print(str(error), file=sys.stderr)
            return 1
        else:
            print(json.dumps({"voice_detector_verified": True, "path": str(path)}, sort_keys=True))
        return 0
    if args.prepare_whisper_aligner:
        if not args.language:
            parser.error("--language is required with --prepare-whisper-aligner")
        final = prepare_whisper_aligner(args.language, args.root)
        print(json.dumps({"aligner": args.language, "prepared": True, "root": str(final)}, sort_keys=True))
        return 0
    if args.prepare_aligner:
        final = prepare_mms_fa(args.root)
        print(json.dumps({"aligner": "mms-fa", "root": str(final), "prepared": True}, sort_keys=True))
        return 0
    if args.prepare_whisper:
        if not args.model:
            parser.error("--model is required with --prepare-whisper")
        final = prepare_whisper_model(args.model, args.root)
        print(json.dumps({"model": args.model, "root": str(final), "prepared": True}, sort_keys=True))
        return 0
    if not args.prepare:
        parser.error("--prepare, --prepare-aligner, or --prepare-whisper is required")
    if not args.model:
        parser.error("--model is required with --prepare")
    adapter = load_ordinary_model(args.model, args.root, providers=["CPUExecutionProvider"])
    del adapter
    gc.collect()
    final = prepare_model(args.model, args.root, providers=["CPUExecutionProvider"])
    print(json.dumps({"model": args.model, "root": str(final), "prepared": True}, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
