import contextlib
import hashlib
import io
import os
import sys
import types
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import ordinary_speech_models as models


class OrdinarySpeechRecoveryTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.root = self.base / 'models'
        self.root.mkdir()

    def test_models_module_comes_from_this_source_tree(self):
        self.assertEqual(Path(models.__file__).resolve(), Path(__file__).with_name('ordinary_speech_models.py').resolve())

    def test_old_same_size_unpinned_model_is_not_admitted(self):
        model = 'test-model'
        payload = b'good'
        entry = {'repo': 'vendor/model', 'revision': 'a' * 40,
                 'files': [{'path': 'weights', 'size': len(payload), 'sha256': hashlib.sha256(payload).hexdigest()}]}
        final, _, _ = models._model_paths(model, self.root)
        final.mkdir()
        (final / 'weights').write_bytes(b'evil')
        def download(_entry, stage, missing):
            self.assertEqual([item['path'] for item in missing], ['weights'])
            (stage / 'weights').write_bytes(payload)
        with mock.patch.object(models, '_MANIFEST', {'onnx': {model: entry}}), \
             mock.patch.object(models, '_download_hf', side_effect=download) as fetch:
            result = models._prepare_locked(model, self.root, None)
        fetch.assert_called_once()
        self.assertEqual((result / 'weights').read_bytes(), payload)
        self.assertNotEqual((result / 'weights').read_bytes(), b'evil')
        self.assertEqual(hashlib.sha256((result / 'weights').read_bytes()).hexdigest(), entry['files'][0]['sha256'])

    def test_canary_failure_still_uses_parakeet_if_whisper_download_fails(self):
        import attempt_evidence
        import instruments
        expected = {'asset': 'asset', 'model': 'parakeet', 'words': []}
        torch = types.SimpleNamespace(cuda=types.SimpleNamespace(is_available=lambda: False))
        with mock.patch.object(attempt_evidence, 'binary_version', return_value=(None, 'disabled in fixture')), \
             mock.patch.dict(sys.modules, {'torch': torch}), \
             mock.patch.dict(os.environ, {'SHELLX_CUT_STT_MODEL': 'nemo-canary-1b-v2', 'SHELLX_CUT_STT_LANG': 'lv'}), \
             mock.patch.object(instruments, 'context_requested', return_value=False), \
             mock.patch.object(instruments, '_words_via_canary', side_effect=RuntimeError('canary failed')), \
             mock.patch.object(instruments, '_words_via_parakeet', return_value=expected), \
             mock.patch.object(instruments, 'find_prepared_whisper_dir', return_value=None), \
             mock.patch.object(instruments, 'prepare_whisper_model', side_effect=RuntimeError('offline')):
            self.assertEqual(instruments.instrument_words('fixture.wav', 'asset', 'large-v3'), expected)

    def test_stage_symlink_does_not_replace_outside_file(self):
        outside = self.base / 'person-folder'
        outside.mkdir()
        original = b'person data'
        (outside / 'model.pt').write_bytes(original)
        (self.root / '.mms-fa.staging').symlink_to(outside, target_is_directory=True)
        payload = b'good'
        entry = {'url': 'https://example.invalid/model.pt',
                 'files': [{'path': 'model.pt', 'size': len(payload), 'sha256': hashlib.sha256(payload).hexdigest()}]}
        with mock.patch.object(models, '_MANIFEST', {'mms_fa': entry}), \
             mock.patch.object(models, '_exclusive_lock', return_value=contextlib.nullcontext()), \
             mock.patch.object(models, 'existing_mms_fa_dir', return_value=None), \
             mock.patch.object(models, 'context_requested', return_value=False), \
             mock.patch.object(models, 'urlopen', return_value=io.BytesIO(payload)) as fetch:
            with self.assertRaisesRegex(models.OrdinarySpeechModelError, 'link|outside|safe'):
                models.prepare_mms_fa(self.root)
        fetch.assert_not_called()
        self.assertTrue((outside / 'model.pt').exists(), 'outside file was deleted')
        self.assertEqual((outside / 'model.pt').read_bytes(), original)


if __name__ == '__main__':
    unittest.main(verbosity=2)
