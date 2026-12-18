"""Filesystem checks for the installed caption model store and its download cache."""
from __future__ import annotations

import os
from pathlib import Path
import shutil
import sys


class OrdinarySpeechModelError(RuntimeError):
    """An ordinary installed-app speech model cannot be prepared safely."""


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


def _check_download_space(stage: Path, files: list[dict], *, hub: bool = False) -> None:
    """Recheck after setup and hash verification, which can change the download size."""
    if not files:
        return
    needed = sum(item["size"] for item in files) + 256 * 1024 * 1024
    paths = [stage]
    if hub:
        cache = stage / ".cache" / "huggingface" / "download"
        while cache != stage and not cache.exists():
            cache = cache.parent
        if cache != stage:
            paths.append(cache)
    for path in paths:
        try:
            free = shutil.disk_usage(path).free
        except OSError:
            continue  # As in the server preflight, unknown space is not a refusal.
        if free < needed:
            shortfall = (needed - free + 1024 * 1024 - 1) // (1024 * 1024)
            raise OrdinarySpeechModelError(
                f"Not enough free disk space for captions. Free at least {shortfall} MiB on {path} and retry."
            )
