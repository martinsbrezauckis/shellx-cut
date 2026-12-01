"""Pinned caption model tests: all network and loaders are stand-ins."""
from __future__ import annotations

from contextlib import nullcontext
import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import types
import unittest
from unittest import mock

import ordinary_speech_models as models
from native_runtime_models import CONTEXT_ENV


def entry(payloads):
    return {"repo": "example/pinned", "revision": "a" * 40, "files": [
        {"path": name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        for name, data in payloads.items()
    ]}


class OrdinarySpeechModelsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = (Path(temp.name) / "models").resolve()
        env = mock.patch.dict(os.environ, {}, clear=True)
        env.start()
        self.addCleanup(env.stop)
        network = mock.patch.object(models, "urlopen", side_effect=AssertionError("unexpected real network"))
        network.start()
        self.addCleanup(network.stop)
        hub = mock.patch.dict(sys.modules, {"huggingface_hub": types.SimpleNamespace(
            snapshot_download=mock.Mock(side_effect=AssertionError("unexpected real network")))})
        hub.start()
        self.addCleanup(hub.stop)

    def no_lock(self):
        return mock.patch.object(models, "_exclusive_lock", return_value=nullcontext())

    def fake_hub(self, payloads, calls):
        def snapshot_download(**kwargs):
            calls.append(kwargs)
            out = Path(kwargs["local_dir"])
            for name in kwargs["allow_patterns"]:
                (out / name).parent.mkdir(parents=True, exist_ok=True)
                (out / name).write_bytes(payloads[name])
        return mock.patch.dict(sys.modules, {"huggingface_hub": types.SimpleNamespace(snapshot_download=snapshot_download)})

    def test_shared_manifest_has_pinned_publication_data(self):
        raw = Path(models.__file__).with_name("caption_model_manifest.json").read_bytes()
        self.assertEqual(hashlib.sha256(raw).hexdigest(), "e925eeb37bf2d9eb34fd53861424cdbe61685a91838d1990334c8e1d05078cee")
        manifest = json.loads(raw)
        self.assertEqual(manifest, models._MANIFEST)
        self.assertEqual(manifest["version"], 1)
        self.assertEqual(len(manifest["onnx"]), 3)
        self.assertGreaterEqual(len(manifest["whisper"]), 17)
        self.assertGreaterEqual(len(manifest["whisper_aligner"]), 34)
        self.assertEqual(len(manifest["torch_aligner"]), 5)
        for category in ("onnx", "whisper", "whisper_aligner"):
            for spec in manifest[category].values():
                self.assertEqual(len(spec["revision"]), 40)
                for file in spec["files"]:
                    self.assertGreater(file["size"], 0)
                    self.assertEqual(len(file["sha256"]), 64)
                    self.assertFalse(Path(file["path"]).is_absolute())
                    self.assertNotIn("..", Path(file["path"]).parts)
        self.assertEqual(manifest["mms_fa"]["files"][0]["size"], 1_262_047_414)

    def test_manifest_is_in_the_installed_sidecar_resource_map(self):
        repo = Path(__file__).resolve().parents[3]
        config = json.loads((repo / "app/desktop/src-tauri/tauri.conf.json").read_text())
        resources = config["bundle"]["resources"]
        self.assertEqual(resources["../../perception/py/caption_model_manifest.json"], "perception/caption_model_manifest.json")

    def test_hash_leaf_is_safe_for_arbitrary_model_identifier(self):
        model = "org/example-model-v7"
        final, stage, lock = models._model_paths(model, self.root)
        key = hashlib.sha256(model.encode()).hexdigest()
        self.assertEqual((final, stage, lock), (self.root / key, self.root / f".{key}.staging", self.root / f".{key}.lock"))
        self.assertNotIn("/", final.name)

    def test_pinned_download_resumes_stage_with_explicit_revision(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        payloads = {"config.json": b"config", "weights.bin": b"weights"}
        spec, calls = entry(payloads), []
        final, stage, _ = models._model_paths(model, self.root)
        stage.mkdir(parents=True)
        (stage / "partial.bin").write_bytes(b"partial")
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub(payloads, calls):
            self.assertEqual(models.prepare_model(model, self.root), final)
        self.assertEqual(calls[0]["repo_id"], spec["repo"])
        self.assertEqual(calls[0]["revision"], spec["revision"])
        self.assertEqual(set(calls[0]["allow_patterns"]), set(payloads))
        self.assertEqual((final / "weights.bin").read_bytes(), b"weights")
        self.assertEqual((stage / "partial.bin").read_bytes(), b"partial")

    def test_retry_keeps_completed_single_link_staged_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'models'
            final, stage, _ = models._model_paths('model', root)
            stage.mkdir(parents=True)
            contents = {'large': b'complete', 'remaining': b'new'}
            spec = {'repo': 'test/repo', 'revision': 'a' * 40, 'files': [
                {'path': name, 'size': len(data), 'sha256': hashlib.sha256(data).hexdigest()}
                for name, data in contents.items()
            ]}
            (stage / 'large').write_bytes(contents['large'])
            metadata = stage / '.cache/huggingface/download/large.metadata'
            metadata.parent.mkdir(parents=True)
            metadata.write_text('cached metadata')
            fetched = []
            def snapshot_download(*, repo_id, revision, local_dir, allow_patterns):
                for name in allow_patterns:
                    path = Path(local_dir) / name
                    if not path.is_file():
                        fetched.append(name)
                        path.write_bytes(contents[name])
            with mock.patch.object(models, 'context_requested', return_value=False), \
                 mock.patch.object(models, '_exclusive_lock', return_value=nullcontext()), \
                 mock.patch.object(models, '_model_manifest', return_value=spec), \
                 mock.patch.dict(sys.modules, {'huggingface_hub': types.SimpleNamespace(snapshot_download=snapshot_download)}):
                models.prepare_model('model', root)
            self.assertEqual(fetched, ['remaining'])
            self.assertEqual((final / 'large').read_bytes(), contents['large'])
            self.assertEqual(metadata.read_text(), 'cached metadata')

    def test_incomplete_single_link_stage_can_resume(self):
        model = 'test-model'
        final, stage, _ = models._model_paths(model, self.root)
        stage.mkdir(parents=True)
        (stage / 'weights').write_bytes(b'com')
        spec = entry({'weights': b'complete'})
        def snapshot_download(*, repo_id, revision, local_dir, allow_patterns):
            path = Path(local_dir) / 'weights'
            self.assertEqual(path.read_bytes(), b'com')
            with path.open('ab') as output:
                output.write(b'plete')
        with self.no_lock(), mock.patch.object(models, '_model_manifest', return_value=spec), \
             mock.patch.dict(sys.modules, {'huggingface_hub': types.SimpleNamespace(snapshot_download=snapshot_download)}):
            models.prepare_model(model, self.root)
        self.assertEqual((final / 'weights').read_bytes(), b'complete')

    def test_reused_staged_file_still_requires_pinned_hash(self):
        model = 'test-model'
        final, stage, _ = models._model_paths(model, self.root)
        stage.mkdir(parents=True)
        (stage / 'weights').write_bytes(b'evil')
        spec = entry({'weights': b'good'})
        def snapshot_download(*, repo_id, revision, local_dir, allow_patterns):
            for name in allow_patterns:
                path = Path(local_dir) / name
                if not path.is_file():
                    path.write_bytes(b'good')
        with self.no_lock(), mock.patch.object(models, '_model_manifest', return_value=spec), \
             mock.patch.dict(sys.modules, {'huggingface_hub': types.SimpleNamespace(snapshot_download=snapshot_download)}):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, 'integrity'):
                models.prepare_model(model, self.root)
        self.assertFalse((final / 'weights').exists())

    def test_hub_replaces_unsafe_staged_output_entries(self):
        stage = self.root.parent / 'stage-unsafe'
        stage.mkdir()
        outside = self.root.parent / 'outside'
        outside.write_bytes(b'PERSON DATA')
        (stage / 'linked').symlink_to(outside)
        (stage / 'directory').mkdir()
        spec = entry({'linked': b'good', 'directory': b'data'})
        def snapshot_download(*, repo_id, revision, local_dir, allow_patterns):
            for name in allow_patterns:
                (Path(local_dir) / name).write_bytes({'linked': b'good', 'directory': b'data'}[name])
        with mock.patch.dict(sys.modules, {'huggingface_hub': types.SimpleNamespace(snapshot_download=snapshot_download)}):
            models._download_hf(spec, stage, spec['files'])
        self.assertEqual(outside.read_bytes(), b'PERSON DATA')
        self.assertEqual((stage / 'linked').read_bytes(), b'good')
        self.assertEqual((stage / 'directory').read_bytes(), b'data')

    def test_hub_refuses_nonempty_staged_output_directory(self):
        stage = self.root.parent / 'stage-nonempty'
        directory = stage / 'weights'
        directory.mkdir(parents=True)
        (directory / 'keep').write_bytes(b'keep')
        spec = entry({'weights': b'good'})
        fetch = mock.Mock()
        with mock.patch.dict(sys.modules, {'huggingface_hub': types.SimpleNamespace(snapshot_download=fetch)}):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, 'removed safely'):
                models._download_hf(spec, stage, spec['files'])
        fetch.assert_not_called()
        self.assertEqual((directory / 'keep').read_bytes(), b'keep')

    def test_hub_download_does_not_overwrite_hardlinked_stage_file(self):
        stage = self.root.parent / 'stage-hardlink'
        stage.mkdir()
        outside = self.root.parent / 'person-data'
        outside.write_bytes(b'PERSON DATA')
        os.link(outside, stage / 'weights.bin')
        spec = entry({'weights.bin': b'good'})
        def snapshot_download(*, repo_id, revision, local_dir, allow_patterns):
            (Path(local_dir) / 'weights.bin').write_bytes(b'good')
        with mock.patch.dict(sys.modules, {'huggingface_hub': types.SimpleNamespace(snapshot_download=snapshot_download)}):
            models._download_hf(spec, stage, spec['files'])
        self.assertEqual(outside.read_bytes(), b'PERSON DATA')
        self.assertEqual((stage / 'weights.bin').read_bytes(), b'good')

    def test_hub_download_does_not_overwrite_hardlinked_cache_temp(self):
        stage = self.root.parent / 'stage-cache-hardlink'
        temporary = stage / '.cache/huggingface/download/weights.bin.incomplete'
        temporary.parent.mkdir(parents=True)
        outside = self.root.parent / 'person-cache-data'
        outside.write_bytes(b'PERSON DATA')
        os.link(outside, temporary)
        spec = entry({'weights.bin': b'good'})
        def snapshot_download(*, repo_id, revision, local_dir, allow_patterns):
            temporary.write_bytes(b'partial')
            (Path(local_dir) / 'weights.bin').write_bytes(b'good')
        with mock.patch.dict(sys.modules, {'huggingface_hub': types.SimpleNamespace(snapshot_download=snapshot_download)}):
            models._download_hf(spec, stage, spec['files'])
        self.assertEqual(outside.read_bytes(), b'PERSON DATA')
        self.assertEqual(temporary.read_bytes(), b'partial')

    def test_older_hub_snapshot_download_cannot_publish_cache_symlinks(self):
        spec, observed = entry({"weights.bin": b"weights"}), []
        def snapshot_download(*, repo_id, revision, local_dir, allow_patterns, local_dir_use_symlinks="auto"):
            observed.append(local_dir_use_symlinks)
        stage = self.root / "stage"
        stage.mkdir(parents=True)
        with mock.patch.dict(sys.modules, {"huggingface_hub": types.SimpleNamespace(snapshot_download=snapshot_download)}):
            models._download_hf(spec, stage, spec["files"])
        self.assertEqual(observed, [False])

    def test_custom_model_requires_existing_local_files_and_records_successful_load(self):
        model = "org/example-model-v7"
        with self.no_lock():
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "already exist locally"):
                models.prepare_model(model, self.root)
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "custom.onnx").write_bytes(b"custom")
        adapter = object()
        load = mock.Mock(return_value=adapter)
        with self.no_lock(), mock.patch.dict(sys.modules, {"onnx_asr": types.SimpleNamespace(load_model=load)}):
            self.assertIs(models.load_ordinary_model(model, self.root, providers=["CPUExecutionProvider"]), adapter)
        load.assert_called_once_with(model, path=final, providers=["CPUExecutionProvider"])
        inventory = json.loads((final / ".cut-inventory.json").read_text())
        self.assertEqual(inventory["language"], model)
        self.assertEqual(inventory["files"][0]["path"], "custom.onnx")

    def test_unusable_custom_model_is_preserved_without_network(self):
        model = "org/example-model-v7"
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        load = mock.Mock(side_effect=ValueError("bad model"))
        with self.no_lock(), mock.patch.dict(sys.modules, {"onnx_asr": types.SimpleNamespace(load_model=load)}):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "was preserved and was not replaced"):
                models.load_ordinary_model(model, self.root)
        self.assertTrue(final.is_dir())

    def test_runtime_loads_published_model_once_after_verified_publish(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        payloads = {"encoder.onnx": b"downloaded"}
        spec, calls, adapter = entry(payloads), [], object()
        load = mock.Mock(return_value=adapter)
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub(payloads, calls), mock.patch.dict(sys.modules, {"onnx_asr": types.SimpleNamespace(load_model=load)}):
            self.assertIs(models.load_ordinary_model(model, self.root), adapter)
        final, _, _ = models._model_paths(model, self.root)
        load.assert_called_once_with(model, path=final, providers=None)
        self.assertEqual((final / "encoder.onnx").read_bytes(), b"downloaded")

    def test_wrong_hash_in_stage_is_rejected_without_replacing_old_file(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        final, stage, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "config.json").write_bytes(b"old")
        files = ["config.json", "vocab.txt", "encoder-model.onnx", "encoder-model.onnx.data", "decoder_joint-model.onnx"]
        spec = entry({name: b"correct" for name in files})
        def download(_model, directory, _providers, _missing):
            for name in files:
                (directory / name).write_bytes(b"wrong!!")
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), mock.patch.object(models, "_resumable_stage_load", side_effect=download):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "integrity|hash|download"):
                models.prepare_model(model, self.root)
        self.assertEqual((final / "config.json").read_bytes(), b"old")
        self.assertFalse((stage / "config.json").exists())

    def test_escaping_stage_parent_does_not_delete_an_outside_file(self):
        stage = self.root / "stage"
        outside = self.root / "outside"
        stage.mkdir(parents=True)
        outside.mkdir()
        (outside / "file.bin").write_bytes(b"outside")
        (stage / "nested").symlink_to(outside, target_is_directory=True)
        spec = entry({"nested/file.bin": b"correct"})
        with self.assertRaisesRegex(models.OrdinarySpeechModelError, "integrity"):
            models._verify_downloads(stage, spec["files"])
        self.assertEqual((outside / "file.bin").read_bytes(), b"outside")

    def test_wrong_size_in_stage_is_deleted_and_old_file_is_kept(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        final, stage, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "weights.bin").write_bytes(b"old")
        spec = entry({"weights.bin": b"complete"})
        def download(_model, directory, _providers, _missing):
            (directory / "weights.bin").write_bytes(b"short")
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), mock.patch.object(models, "_resumable_stage_load", side_effect=download):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "integrity"):
                models.prepare_model(model, self.root)
        self.assertEqual((final / "weights.bin").read_bytes(), b"old")
        self.assertFalse((stage / "weights.bin").exists())

    def test_retry_downloads_only_incomplete_files_and_keeps_exact_size_files(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        payloads = {"config.json": b"existing", "encoder.onnx": b"newencoder", "encoder.onnx.data": b"weights"}
        spec, calls = entry(payloads), []
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "config.json").write_bytes(b"existing")
        (final / "encoder.onnx.data").write_bytes(b"old")
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub(payloads, calls):
            models.prepare_model(model, self.root)
        self.assertEqual(set(calls[0]["allow_patterns"]), {"encoder.onnx", "encoder.onnx.data"})
        self.assertEqual((final / "config.json").read_bytes(), b"existing")
        self.assertEqual((final / "encoder.onnx.data").read_bytes(), b"weights")
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub(payloads, calls):
            models.prepare_model(model, self.root)
        self.assertEqual(len(calls), 1, "complete install must not download again")

    def test_unverified_same_size_mismatch_is_replaced_by_verified_download(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "model.onnx").write_bytes(b"wrong")
        payloads = {"model.onnx": b"right"}
        spec, calls = entry(payloads), []
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub(payloads, calls):
            self.assertEqual(models.prepare_model(model, self.root), final)
            self.assertEqual(models.prepare_model(model, self.root), final)
        self.assertEqual((final / "model.onnx").read_bytes(), b"right")
        self.assertEqual(len(calls), 1)

    def test_unverified_exact_size_match_hashes_once_then_uses_record(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "model.onnx").write_bytes(b"right")
        spec = entry({"model.onnx": b"right"})
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), mock.patch.object(models, "_sha256_file", wraps=models._sha256_file) as hashed:
            models.prepare_model(model, self.root)
            self.assertEqual(hashed.call_count, 1)
            models.prepare_model(model, self.root)
            self.assertEqual(hashed.call_count, 1)

    def test_changed_file_invalidates_verification_record(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "model.onnx").write_bytes(b"right")
        payloads, calls = {"model.onnx": b"right"}, []
        spec = entry(payloads)
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub(payloads, calls):
            models.prepare_model(model, self.root)
            path = final / "model.onnx"
            previous_mtime = path.stat().st_mtime_ns
            path.write_bytes(b"wrong")
            os.utime(path, ns=(previous_mtime + 2_000_000_000, previous_mtime + 2_000_000_000))
            models.prepare_model(model, self.root)
        self.assertEqual((final / "model.onnx").read_bytes(), b"right")
        self.assertEqual(len(calls), 1)

    def test_bad_staged_replacement_preserves_unverified_same_size_original(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "model.onnx").write_bytes(b"wrong")
        spec = entry({"model.onnx": b"right"})
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub({"model.onnx": b"other"}, []):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "integrity"):
                models.prepare_model(model, self.root)
        self.assertEqual((final / "model.onnx").read_bytes(), b"wrong")

    def test_known_speech_model_requires_all_exact_lengths(self):
        for model in ("nemo-parakeet-tdt-0.6b-v2", "nemo-parakeet-tdt-0.6b-v3", "nemo-canary-1b-v2"):
            with self.subTest(model=model):
                final, _, _ = models._model_paths(model, self.root)
                final.mkdir(parents=True)
                spec = models._model_manifest(model)
                for item in spec["files"]:
                    with (final / item["path"]).open("wb") as out:
                        out.truncate(item["size"])
                self.assertFalse(models._known_model_missing_files(model, final))
                data = next(item for item in spec["files"] if item["path"] == "encoder-model.onnx.data")
                with (final / data["path"]).open("r+b") as out:
                    out.truncate(data["size"] - 1)
                self.assertTrue(models._known_model_missing_files(model, final))

    def test_interrupted_download_keeps_old_and_stage(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        final, stage, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "config.json").write_bytes(b"old")
        spec = entry({"config.json": b"complete"})
        def interrupted(_entry, directory, _missing):
            (directory / "partial").write_bytes(b"partial")
            raise OSError("download interrupted")
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), mock.patch.object(models, "_download_hf", side_effect=interrupted):
            with self.assertRaisesRegex(OSError, "download interrupted"):
                models.prepare_model(model, self.root)
        self.assertEqual((final / "config.json").read_bytes(), b"old")
        self.assertEqual((stage / "partial").read_bytes(), b"partial")

    def test_failed_publish_preserves_stage_and_reports_plain_reason(self):
        model, payloads = "nemo-parakeet-tdt-0.6b-v3", {"model.onnx": b"weights"}
        spec, calls = entry(payloads), []
        final, stage, _ = models._model_paths(model, self.root)
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub(payloads, calls), mock.patch.object(models.os, "replace", side_effect=OSError("disk full")):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "could not be saved"):
                models.prepare_model(model, self.root)
        self.assertFalse((final / "model.onnx").exists())
        self.assertEqual((stage / "model.onnx").read_bytes(), b"weights")

    def test_runner_context_and_invalid_inputs_refuse_before_download(self):
        os.environ[CONTEXT_ENV] = str(self.root / "native-runtime-context.json")
        with self.assertRaisesRegex(models.OrdinarySpeechModelError, "Runner native context"):
            models.prepare_model("org/example", self.root)
        del os.environ[CONTEXT_ENV]
        with self.assertRaisesRegex(models.OrdinarySpeechModelError, "nonempty"):
            models.prepare_model("", self.root)
        with self.assertRaisesRegex(models.OrdinarySpeechModelError, "absolute"):
            models.prepare_model("org/example", "relative-models")

    def test_lock_uses_filelock(self):
        events = []
        class Timeout(Exception):
            pass
        class FileLock:
            def __init__(self, path, timeout): events.append((path, timeout))
            def __enter__(self): events.append("enter"); return self
            def __exit__(self, *_args): events.append("exit")
        path = self.root / ".model.lock"
        with mock.patch.dict(sys.modules, {"filelock": types.SimpleNamespace(FileLock=FileLock, Timeout=Timeout)}):
            with models._exclusive_lock(path): events.append("held")
        self.assertEqual(events, [(str(path), 120.0), "enter", "held", "exit"])
        self.assertFalse(path.exists())

    def test_prepare_cli_strict_loads_once(self):
        model, payloads = "nemo-parakeet-tdt-0.6b-v3", {"model.onnx": b"weights"}
        spec, calls, output = entry(payloads), [], io.StringIO()
        load = mock.Mock(return_value=object())
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=spec), self.fake_hub(payloads, calls), mock.patch.dict(sys.modules, {"onnx_asr": types.SimpleNamespace(load_model=load)}), mock.patch("sys.stdout", output):
            self.assertEqual(models.main(["--prepare", "--model", model, "--root", str(self.root)]), 0)
        final, _, _ = models._model_paths(model, self.root)
        load.assert_called_once_with(model, path=final, providers=["CPUExecutionProvider"])
        self.assertEqual(json.loads(output.getvalue()), {"model": model, "prepared": True, "root": str(final)})

    def test_linked_model_final_is_refused_without_writing_outside(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        outside = self.root.parent / "person-final"
        outside.mkdir(parents=True)
        final, _, _ = models._model_paths(model, self.root)
        self.root.mkdir()
        final.symlink_to(outside, target_is_directory=True)
        payloads = {"weights": b"good"}
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=entry(payloads)), self.fake_hub(payloads, []):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "link|safe|outside"):
                models.prepare_model(model, self.root)
        self.assertEqual(list(outside.iterdir()), [])

    def test_link_inside_stage_is_refused_before_download(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        outside = self.root.parent / "person-stage"
        outside.mkdir(parents=True)
        original = b"person data"
        (outside / "weights").write_bytes(original)
        _, stage, _ = models._model_paths(model, self.root)
        stage.mkdir(parents=True)
        (stage / "nested").symlink_to(outside, target_is_directory=True)
        payloads = {"nested/weights": b"good"}
        calls = []
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=entry(payloads)), self.fake_hub(payloads, calls):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "link|safe|outside"):
                models.prepare_model(model, self.root)
        self.assertEqual(calls, [])
        self.assertEqual((outside / "weights").read_bytes(), original)

    def test_custom_inventory_does_not_overwrite_external_hardlink(self):
        other_file = self.root.parent / 'person-file.txt'
        other_file.write_bytes(b'PERSON DATA')
        final, _, _ = models._model_paths('local-custom', self.root)
        final.mkdir(parents=True)
        (final / 'model.onnx').write_bytes(b'local model')
        os.link(other_file, final / '.inventory.tmp')
        with mock.patch.object(models, 'context_requested', return_value=False), \
             self.no_lock(), \
             mock.patch.object(models, '_load_published_model', return_value=object()):
            models.load_ordinary_model('local-custom', self.root)
        self.assertEqual(other_file.read_bytes(), b'PERSON DATA')

    def test_linked_custom_inventory_temp_is_refused_before_writing(self):
        model = "org/example-model"
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "weights").write_bytes(b"custom")
        outside = self.root.parent / "person-inventory"
        outside.write_bytes(b"person data")
        (final / ".inventory.tmp").symlink_to(outside)
        with self.no_lock(), mock.patch.dict(sys.modules, {"onnx_asr": types.SimpleNamespace(load_model=lambda *_a, **_k: object())}):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "link|safe|outside"):
                models.load_ordinary_model(model, self.root)
        self.assertEqual(outside.read_bytes(), b"person data")

    def test_linked_lock_is_refused_before_lock_creation(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        _, _, lock = models._model_paths(model, self.root)
        self.root.mkdir(parents=True)
        outside = self.root.parent / "person-lock"
        outside.write_bytes(b"person data")
        lock.symlink_to(outside)
        with mock.patch.object(models, "_exclusive_lock") as acquire:
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "link|safe|outside"):
                models.prepare_model(model, self.root)
        acquire.assert_not_called()
        self.assertEqual(outside.read_bytes(), b"person data")

    def test_whisper_linked_stage_is_refused_before_download(self):
        payloads = {"model.bin": b"right"}
        spec = entry(payloads)
        manifest = {**models._MANIFEST, "whisper": {"large-v3": spec}}
        _, stage, _ = models._whisper_paths("large-v3", self.root)
        outside = self.root.parent / "person-whisper"
        outside.mkdir(parents=True)
        (outside / "model.bin").write_bytes(b"person data")
        self.root.mkdir()
        stage.symlink_to(outside, target_is_directory=True)
        calls = []
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), self.fake_hub(payloads, calls):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "link|safe|outside"):
                models.prepare_whisper_model("large-v3", self.root)
        self.assertEqual(calls, [])
        self.assertEqual((outside / "model.bin").read_bytes(), b"person data")

    def test_linked_verification_folder_is_refused_before_writing(self):
        model = "nemo-parakeet-tdt-0.6b-v3"
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir(parents=True)
        (final / "weights").write_bytes(b"right")
        outside = self.root.parent / "person-receipts"
        outside.mkdir()
        (self.root / ".cut-verified").symlink_to(outside, target_is_directory=True)
        with self.no_lock(), mock.patch.object(models, "_model_manifest", return_value=entry({"weights": b"right"})):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "link|safe|outside"):
                models.prepare_model(model, self.root)
        self.assertEqual(list(outside.iterdir()), [])

    def test_mms_symlinked_stage_is_refused_without_touching_external_files(self):
        outside = self.root.parent / "person-folder"
        outside.mkdir(parents=True)
        original = b"person data"
        (outside / "model.pt").write_bytes(original)
        self.root.mkdir()
        (self.root / ".mms-fa.staging").symlink_to(outside, target_is_directory=True)
        payload = b"good"
        spec = {"url": "https://example.invalid/model.pt", "files": entry({"model.pt": payload})["files"]}
        manifest = {**models._MANIFEST, "mms_fa": spec}
        with (self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest),
              mock.patch.object(models, "existing_mms_fa_dir", return_value=None),
              mock.patch.object(models, "urlopen", return_value=io.BytesIO(payload)) as fetch):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "link|safe|outside"):
                models.prepare_mms_fa(self.root)
        fetch.assert_not_called()
        self.assertEqual((outside / "model.pt").read_bytes(), original)

    def test_mms_download_hashes_before_publish_and_reuses_existing(self):
        payload = b"mms-fa-weights"
        spec = {"url": "https://example.invalid/model.pt", "files": entry({"model.pt": payload})["files"]}
        manifest = {**models._MANIFEST, "mms_fa": spec}
        get_model = mock.Mock(return_value=object())
        ta = types.SimpleNamespace(pipelines=types.SimpleNamespace(MMS_FA=types.SimpleNamespace(_path=spec["url"], get_model=get_model)))
        hub = types.SimpleNamespace(get_dir=lambda: str(self.root / "unused_hub"))
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), mock.patch.object(models, "urlopen", return_value=io.BytesIO(payload)) as fetch, mock.patch.dict(sys.modules, {"torchaudio": ta, "torch": types.SimpleNamespace(hub=hub), "torch.hub": hub}):
            final = models.prepare_mms_fa(self.root)
            self.assertEqual((final / "model.pt").read_bytes(), payload)
            self.assertEqual(models.prepare_mms_fa(self.root), final)
            self.assertEqual(fetch.call_count, 1)
        get_model.assert_called_once()

    def test_bad_unverified_mms_hub_cache_is_preserved_and_not_reused(self):
        payload = b"right"
        spec = {"url": "https://example.invalid/model.pt", "files": entry({"model.pt": payload})["files"]}
        manifest = {**models._MANIFEST, "mms_fa": spec}
        cache = self.root.parent / "hub"
        cache.mkdir(parents=True)
        (cache / "model.pt").write_bytes(b"wrong")
        with (self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest),
              mock.patch.object(models, "existing_mms_fa_dir", return_value=cache),
              mock.patch.object(models, "urlopen", return_value=io.BytesIO(payload)) as fetch):
            final = models.prepare_mms_fa(self.root)
        self.assertEqual((cache / "model.pt").read_bytes(), b"wrong")
        self.assertEqual((final / "model.pt").read_bytes(), payload)
        fetch.assert_called_once()

    def test_vad_cli_distinguishes_integrity_mismatch_from_check_failure(self):
        output = io.StringIO()
        with mock.patch.object(models, "verify_whisperx_vad", side_effect=models.WhisperxVadIntegrityError("wrong")), mock.patch("sys.stdout", output):
            self.assertEqual(models.main(["--verify-whisperx-vad", "--root", str(self.root)]), 0)
        self.assertEqual(json.loads(output.getvalue()), {"voice_detector_verified": False})
        with mock.patch.object(models, "verify_whisperx_vad", side_effect=PermissionError("cannot read")):
            with self.assertRaises(PermissionError):
                models.main(["--verify-whisperx-vad", "--root", str(self.root)])

    def test_unverified_packaged_vad_is_hashed_once_and_recorded(self):
        assets = self.root.parent / "runtime" / "assets"
        assets.mkdir(parents=True)
        (assets / "pytorch_model.bin").write_bytes(b"right")
        spec = {"url": "https://example.invalid/whisperx", "files": entry({"pytorch_model.bin": b"right"})["files"]}
        manifest = {**models._MANIFEST, "whisperx_vad": spec}
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), mock.patch.object(models, "_sha256_file", wraps=models._sha256_file) as hashed:
            models.verify_whisperx_vad(self.root, assets)
            self.assertEqual(hashed.call_count, 1)
            models.verify_whisperx_vad(self.root, assets)
            self.assertEqual(hashed.call_count, 1)

    def test_unreadable_vad_is_a_check_error_not_an_integrity_mismatch(self):
        assets = self.root.parent / "runtime" / "assets"
        assets.mkdir(parents=True)
        path = assets / "pytorch_model.bin"
        path.write_bytes(b"right")
        spec = {"url": "https://example.invalid/whisperx", "files": entry({"pytorch_model.bin": b"right"})["files"]}
        manifest = {**models._MANIFEST, "whisperx_vad": spec}
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), mock.patch.object(models, "_sha256_file", side_effect=PermissionError("unreadable")):
            with self.assertRaises(models.OrdinarySpeechModelError) as raised:
                models.verify_whisperx_vad(self.root, assets)
            self.assertNotIsInstance(raised.exception, models.WhisperxVadIntegrityError)
        self.assertEqual(path.read_bytes(), b"right")

    def test_packaged_vad_record_is_invalidated_when_file_changes(self):
        assets = self.root.parent / "runtime" / "assets"
        assets.mkdir(parents=True)
        path = assets / "pytorch_model.bin"
        path.write_bytes(b"right")
        spec = {"url": "https://example.invalid/whisperx", "files": entry({"pytorch_model.bin": b"right"})["files"]}
        manifest = {**models._MANIFEST, "whisperx_vad": spec}
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest):
            models.verify_whisperx_vad(self.root, assets)
            old_mtime = path.stat().st_mtime_ns
            path.write_bytes(b"wrong")
            os.utime(path, ns=(old_mtime + 2_000_000_000, old_mtime + 2_000_000_000))
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "voice|verification"):
                models.verify_whisperx_vad(self.root, assets)
        self.assertEqual(path.read_bytes(), b"wrong")

    def test_wrong_same_size_packaged_vad_is_refused_without_mutation(self):
        assets = self.root.parent / "runtime" / "assets"
        assets.mkdir(parents=True)
        path = assets / "pytorch_model.bin"
        path.write_bytes(b"wrong")
        spec = {"url": "https://example.invalid/whisperx", "files": entry({"pytorch_model.bin": b"right"})["files"]}
        manifest = {**models._MANIFEST, "whisperx_vad": spec}
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "voice|verification"):
                models.verify_whisperx_vad(self.root, assets)
        self.assertEqual(path.read_bytes(), b"wrong")

    def test_missing_mms_runtime_uses_verified_preparer(self):
        import instruments
        path = self.root / "verified"
        loaded = types.SimpleNamespace(to=lambda _device: types.SimpleNamespace(eval=lambda: object()))
        bundle = types.SimpleNamespace(_path=models._MANIFEST["mms_fa"]["url"], get_model=mock.Mock(return_value=loaded), get_tokenizer=lambda: object(), get_aligner=lambda: object())
        torch = types.SimpleNamespace(cuda=types.SimpleNamespace(is_available=lambda: False))
        with (mock.patch.dict(sys.modules, {"torch": torch, "torchaudio": types.SimpleNamespace(pipelines=types.SimpleNamespace(MMS_FA=bundle))}),
              mock.patch.object(instruments, "_MMS_FA_CACHE", None),
              mock.patch.object(instruments, "existing_mms_fa_dir", return_value=None),
              mock.patch.object(instruments, "prepare_mms_fa", return_value=path) as prepare):
            instruments._mms_fa_bundle()
        prepare.assert_called_once_with()
        bundle.get_model.assert_called_once_with(dl_kwargs={"model_dir": str(path)})

    def test_complete_pinned_whisper_hub_cache_is_reused_without_download(self):
        payloads = {"model.bin": b"weights"}
        spec = entry(payloads)
        manifest = {**models._MANIFEST, "whisper": {"large-v3": spec}}
        cache = self.root / "cached"
        cache.mkdir(parents=True)
        (cache / "model.bin").write_bytes(b"weights")
        load = mock.Mock(return_value=object())
        with (self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest),
              mock.patch.object(models, "find_prepared_whisper_dir", return_value=cache),
              mock.patch.dict(sys.modules, {"faster_whisper": types.SimpleNamespace(WhisperModel=load)})):
            self.assertEqual(models.prepare_whisper_model("large-v3", self.root), cache)
        load.assert_called_once_with(str(cache), device="cpu", compute_type="int8")

    def test_whisper_exact_size_old_file_is_verified_and_replaced(self):
        payloads, calls = {"model.bin": b"right"}, []
        spec = entry(payloads)
        manifest = {**models._MANIFEST, "whisper": {"large-v3": spec}}
        final, _, _ = models._whisper_paths("large-v3", self.root)
        final.mkdir(parents=True)
        (final / "model.bin").write_bytes(b"wrong")
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), self.fake_hub(payloads, calls), mock.patch.dict(sys.modules, {"faster_whisper": types.SimpleNamespace(WhisperModel=lambda *_a, **_k: object())}):
            self.assertEqual(models.prepare_whisper_model("large-v3", self.root), final)
            self.assertEqual(models.prepare_whisper_model("large-v3", self.root), final)
        self.assertEqual((final / "model.bin").read_bytes(), b"right")
        self.assertEqual(len(calls), 1)

    def test_whisper_model_pinned_download_and_repair(self):
        payloads = {"config.json": b"existing", "model.bin": b"weights", "tokenizer.json": b"tokenizer"}
        spec, calls, loaded = entry(payloads), [], []
        manifest = {**models._MANIFEST, "whisper": {"large-v3": spec}}
        final, _, _ = models._whisper_paths("large-v3", self.root)
        final.mkdir(parents=True)
        (final / "config.json").write_bytes(b"existing")
        (final / "model.bin").write_bytes(b"bad")
        class FakeWhisperModel:
            def __init__(self, path, **_kwargs): loaded.append(Path(path))
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), self.fake_hub(payloads, calls), mock.patch.dict(sys.modules, {"faster_whisper": types.SimpleNamespace(WhisperModel=FakeWhisperModel)}):
            self.assertEqual(models.prepare_whisper_model("whisperx-large-v3@cuda", self.root), final)
            self.assertEqual(models.find_prepared_whisper_dir("large-v3", self.root), final)
        self.assertEqual(calls[0]["revision"], spec["revision"])
        self.assertEqual(set(calls[0]["allow_patterns"]), {"model.bin", "tokenizer.json"})
        self.assertEqual((final / "config.json").read_bytes(), b"existing")
        self.assertEqual((final / "model.bin").read_bytes(), b"weights")
        self.assertEqual(loaded, [final])

    def test_aligner_exact_size_old_file_is_verified_and_replaced(self):
        payloads, calls = {"config.json": b"right"}, []
        spec = entry(payloads)
        manifest = {**models._MANIFEST, "whisper_aligner": {"nl": spec}}
        final, _, _ = models._whisper_aligner_paths("nl", self.root)
        final.mkdir(parents=True)
        (final / "config.json").write_bytes(b"wrong")
        whisper = types.SimpleNamespace(load_align_model=lambda **_k: (object(), {}))
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), self.fake_hub(payloads, calls), mock.patch.dict(sys.modules, {"whisperx": whisper}):
            self.assertEqual(models.prepare_whisper_aligner("nl", self.root), final)
            self.assertEqual(models.prepare_whisper_aligner("nl", self.root), final)
        self.assertEqual((final / "config.json").read_bytes(), b"right")
        self.assertEqual(len(calls), 1)

    def test_whisper_aligner_download_uses_pinned_revision_before_loading(self):
        payloads = {"config.json": b"correct"}
        spec, calls = entry(payloads), []
        manifest = {**models._MANIFEST, "whisper_aligner": {"nl": spec}}
        final, _, _ = models._whisper_aligner_paths("nl", self.root)
        def load_align_model(**kwargs):
            self.assertEqual(kwargs["model_name"], str(final))
            return object(), {}
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), self.fake_hub(payloads, calls), mock.patch.dict(sys.modules, {"whisperx": types.SimpleNamespace(load_align_model=load_align_model)}):
            self.assertEqual(models.prepare_whisper_aligner("nl", self.root), final)
            self.assertEqual(models.prepare_whisper_aligner("nl", self.root), final)
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0]["revision"], spec["revision"])

    def test_changed_torch_bundle_path_cannot_bypass_hash_verification(self):
        bundle = types.SimpleNamespace(_path="unverified-new-model.pt")
        ta = types.SimpleNamespace(pipelines=types.SimpleNamespace(WAV2VEC2_ASR_BASE_960H=bundle))
        with mock.patch.dict(sys.modules, {"torchaudio": ta}):
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, "changed|pinned"):
                models.whisper_aligner_load_args("en", self.root)

    def test_torch_aligner_arguments_pin_bundle_not_just_language(self):
        filename = models._MANIFEST["torch_aligner"]["en"]["files"][0]["path"]
        ta = types.SimpleNamespace(pipelines=types.SimpleNamespace(WAV2VEC2_ASR_BASE_960H=types.SimpleNamespace(_path=filename)))
        with mock.patch.dict(sys.modules, {"torchaudio": ta}):
            args = models.whisper_aligner_load_args("en", self.root)
        self.assertEqual(args["model_name"], "WAV2VEC2_ASR_BASE_960H")
        self.assertEqual(args["model_dir"], str(self.root))

    def test_fixed_whisper_aligner_repair_and_reuse(self):
        payload = b"weights"
        spec = {"url": "https://example.invalid/aligner.pth", "bundle": "WAV2VEC2_ASR_BASE_960H", "files": entry({"aligner.pth": payload})["files"]}
        manifest = {**models._MANIFEST, "torch_aligner": {"en": spec}}
        load = mock.Mock(return_value=(object(), {}))
        ta = types.SimpleNamespace(pipelines=types.SimpleNamespace(WAV2VEC2_ASR_BASE_960H=types.SimpleNamespace(_path="aligner.pth")))
        with self.no_lock(), mock.patch.object(models, "_MANIFEST", manifest), mock.patch.object(models, "urlopen", side_effect=lambda _url: io.BytesIO(payload)) as fetch, mock.patch.dict(sys.modules, {"whisperx": types.SimpleNamespace(load_align_model=load), "torchaudio": ta}):
            final = models.prepare_whisper_aligner("en", self.root)
            self.assertEqual(models.find_prepared_whisper_aligner("en", self.root), final)
            self.assertEqual(models.prepare_whisper_aligner("en", self.root), final)
            (final / "aligner.pth").write_bytes(b"bad")
            self.assertIsNone(models.find_prepared_whisper_aligner("en", self.root))
            self.assertEqual(models.prepare_whisper_aligner("en", self.root), final)
            self.assertEqual((final / "aligner.pth").read_bytes(), payload)
        self.assertEqual(fetch.call_count, 2)
        self.assertEqual(load.call_count, 2)

    def test_whisper_transcription_does_not_use_unpinned_remote_name(self):
        import instruments
        seen = []
        whisper = types.SimpleNamespace(load_model=lambda model, *_args, **_kwargs: (seen.append(model) or types.SimpleNamespace(transcribe=lambda *_a, **_kw: {"segments": [], "language": "en"})))
        with (mock.patch.dict(sys.modules, {"torch": types.SimpleNamespace(cuda=types.SimpleNamespace(is_available=lambda: False)), "whisperx": whisper}),
              mock.patch.dict(os.environ, {"SHELLX_CUT_STT_MODEL": "whisperx-large-v3"}),
              mock.patch.object(instruments, "find_prepared_whisper_dir", return_value=None),
              mock.patch.object(instruments, "prepare_whisper_model", return_value=self.root / "pinned"),
              mock.patch.object(instruments, "_decode_audio_16k_float", return_value=[0.0])):
            instruments.instrument_words("fixture.wav", "asset", "large-v3")
        self.assertEqual(seen, [str(self.root / "pinned")])

    def test_whisper_transcription_uses_prepared_aligner_offline(self):
        import instruments
        calls = []
        speech, aligner = self.root / "speech", self.root / "aligner"
        def load_align_model(language_code, device, model_dir=None, model_name=None):
            self.assertEqual(model_name, "WAV2VEC2_ASR_BASE_960H")
            calls.append((language_code, Path(model_dir)))
            return object(), {"language": language_code}
        whisper = types.SimpleNamespace(load_align_model=load_align_model,
            load_model=lambda *_a, **_kw: types.SimpleNamespace(transcribe=lambda *_a, **_kw: {"language": "en", "segments": [{"text": "hello"}]}),
            align=lambda *_a, **_kw: {"word_segments": [{"word": "hello", "start": 0.0, "end": 0.5}]})
        filename = models._MANIFEST["torch_aligner"]["en"]["files"][0]["path"]
        ta = types.SimpleNamespace(pipelines=types.SimpleNamespace(WAV2VEC2_ASR_BASE_960H=types.SimpleNamespace(_path=filename)))
        with (mock.patch.dict(sys.modules, {"torch": types.SimpleNamespace(cuda=types.SimpleNamespace(is_available=lambda: False)), "whisperx": whisper, "torchaudio": ta}),
              mock.patch.dict(os.environ, {"SHELLX_CUT_STT_MODEL": "whisperx-large-v3", "SHELLX_CUT_STT_LANG": "en"}),
              mock.patch.object(instruments, "find_prepared_whisper_dir", return_value=speech),
              mock.patch.object(instruments, "find_prepared_whisper_aligner", return_value=aligner),
              mock.patch.object(instruments, "_decode_audio_16k_float", return_value=[0.0])):
            result = instruments.instrument_words("fixture.wav", "asset", "large-v3")
        self.assertEqual(result["words"][0]["word"], "hello")
        self.assertEqual(calls, [("en", aligner)])


if __name__ == "__main__":
    unittest.main()
