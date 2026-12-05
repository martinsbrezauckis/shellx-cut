import { strict as assert } from 'node:assert'
import {
  finalQualityLabel,
  qualityCapability,
  qualityResolution,
} from '../src/panels/Record/recordingQuality'

const capability = qualityCapability({
  supported: true,
  output_sizes: ['source', '1080p', '720p'],
  profiles: ['standard', 'high'],
})
assert.deepEqual(capability?.output_sizes, ['source', '1080p', '720p'])
assert.deepEqual(capability?.profiles, ['standard', 'high'])
assert.equal(
  qualityCapability({ supported: true, output_sizes: ['720p'], profiles: ['high'] }),
  null,
  'a stale Doctor response cannot grow a picker without novice-safe defaults',
)
assert.equal(
  qualityCapability({ supported: false, output_sizes: ['source'], profiles: ['standard'] }),
  null,
  'unsupported backends must omit the picker',
)

const resolution = qualityResolution({
  schema: 'shellx-record/capture-quality/1',
  requested: { output_size: '720p', profile: 'high' },
  width: 1280,
  height: 720,
  encoder: 'libx264',
})
assert.equal(finalQualityLabel(resolution!, null), 'Resolved 1280 × 720')
assert.equal(
  qualityResolution({
    schema: 'shellx-record/capture-quality/1',
    requested: { output_size: '720p', profile: 'high' },
    width: 0,
    height: 720,
    encoder: 'libx264',
  }),
  null,
  'unmeasured dimensions cannot become a completed quality result',
)

console.log('PASS recording quality capability and verified output facts')
