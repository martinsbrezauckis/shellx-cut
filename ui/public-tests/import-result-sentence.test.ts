import assert from 'node:assert/strict'
import { userActionFailureDetail } from '../src/lib/userActionFeedback'
import { importResultSentence } from '../src/panels/Assets/importResultSentence'

const broken = { message: 'This picture file is damaged and cannot be used: broken.png', suggested_action: 'Choose a readable copy.', cause: '/secret/tool output' }
assert.equal(importResultSentence(2, []), 'Imported 2 files.')
assert.equal(importResultSentence(0, [broken]), 'This picture file is damaged and cannot be used: broken.png · Choose a readable copy.')
assert.equal(importResultSentence(0, [broken, broken, broken]), 'This picture file is damaged and cannot be used: broken.png · Choose a readable copy. And 2 more files were not imported.')
assert.equal(importResultSentence(2, [broken]), 'Imported 2 files. 1 file was not imported: This picture file is damaged and cannot be used: broken.png · Choose a readable copy.')
assert.equal(importResultSentence(0, []), null) // Missing tools uses the existing setup notice, not this summary.
assert.equal(importResultSentence(1, [], 1), 'Imported 1 file; 1 were not added to Library.')

const missing = { ok: false as const, error: { code: 'tool_missing', message: 'ffmpeg is not installed', cause: '/secret/tool output' } }
assert.deepEqual(userActionFailureDetail('media.import', missing, 'Import failed'), { message: 'ffmpeg is not installed. Set up video processing to import, preview and export.', setupSurface: 'settings-video-performance' })
console.log('import result sentence: refusals and missing-tools setup')
