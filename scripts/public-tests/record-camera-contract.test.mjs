import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')
const read = (path) => readFileSync(resolve(root, path), 'utf8')

test('Recorder camera discovery stays passive and Start owns explicit native use', () => {
  const schema = JSON.parse(read('schema/verbs.json'))
  const doctor = schema.verbs.find((verb) => verb.name === 'screen_record.doctor')
  const start = schema.verbs.find((verb) => verb.name === 'screen_record.start')
  const capability = read('app/server/src/screen_record/camera_public.rs')
  const sidecar = read('app/server/src/screen_record/camera_capture_sidecar.rs')
  const native = read('app/recorder/record-capture/src/macos_camera_native.mm')
  const nativeRust = read('app/recorder/record-capture/src/macos_camera_native.rs')
  const macAdapter = read('app/recorder/record-capture/src/macos_camera.rs')
  const recorderBuild = read('app/recorder/record-capture/build.rs')
  const macInfo = read('app/desktop/src-tauri/Info.plist')
  const macEntitlements = read('app/desktop/src-tauri/macos-entitlements.plist')
  const tauriConfig = read('app/desktop/src-tauri/tauri.conf.json')

  assert.match(doctor.result, /camera:\{supported,devices:/)
  assert.ok(start.args.properties.camera_id)
  assert.match(start.args.properties.camera_id.description, /explicit Use camera action/)
  assert.match(capability, /private_camera_owner::devices\(\)/)
  assert.match(capability, /private_camera_owner::readiness\(device_id\)/)
  assert.match(capability, /cfg\(any\(windows, target_os = "macos", target_os = "linux"\)\)/)
  assert.doesNotMatch(capability, /use_camera\(/)
  assert.match(sidecar, /owner\.use_camera\(&device_id, &clock, &stop\)/)
  assert.match(sidecar, /cfg\(any\(windows, target_os = "macos", target_os = "linux"\)\)/)
  const linuxAdapter = read('app/recorder/record-capture/src/linux_camera.rs')
  assert.match(linuxAdapter, /fn private_readiness\(device_id: &str\)[\s\S]*selected\(device_id\)/)
  assert.match(linuxAdapter, /fn selected\(id: &str\)[\s\S]*linux_camera_devices::devices\(\)/)
  assert.match(sidecar, /finish_for_screen/)
  assert.match(native, /requestAccessForMediaType/)
  assert.ok(
    native.indexOf('requestAccessForMediaType') > native.indexOf('static bool sxc_authorize'),
    'permission request must remain inside the explicit start helper',
  )
  assert.match(native, /AVErrorRecordingSuccessfullyFinishedKey/)
  assert.match(native, /_movieStopRequested/)
  assert.match(native, /\(AVCaptureMovieFileOutput \*\)output stopRecording/)
  assert.match(native, /@available\(macOS 12\.3, \*\)/)
  assert.match(native, /synchronizationClock[\s\S]*CFRetain\(movieClock\)/)
  const stopBody = native.slice(native.indexOf('extern "C" int32_t sxc_macos_camera_stop'))
  assert.match(stopBody, /_movieStopRequestClockNs[\s\S]*CMClockGetTime[\s\S]*_movieStopRequested\.store\(true\)/)
  const finishBody = native.slice(native.indexOf('didFinishRecordingToOutputFileAtURL'), native.indexOf('- (void)captureDeviceDisconnected'))
  assert.match(finishBody, /_movieFinishClockNs[\s\S]*CMClockGetTime[\s\S]*dispatch_semaphore_signal\(_finished\)/)
  assert.match(nativeRust, /if status == 0[\s\S]*if timing\.finish_clock_ns == 0/)
  for (const field of ['stop_request_clock', 'finish_clock']) {
    assert.match(native, new RegExp(`uint64_t \\*movie_${field}_ns`))
    assert.match(nativeRust, new RegExp(`movie_${field}_ns: \\*mut u64`))
    assert.match(nativeRust, new RegExp(`&mut timing\\.${field}_ns`))
  }
  assert.match(native, /sxc_wait_camera_event\(handle\.delegate->_finished, 15\)/)
  assert.match(native, /\[\[NSRunLoop currentRunLoop\] runMode:NSDefaultRunLoopMode/)
  assert.doesNotMatch(native, /dispatch_semaphore_wait\(handle\.delegate->_finished/)
  assert.match(native, /AVCaptureDeviceWasDisconnectedNotification/)
  assert.match(native, /AVCaptureSessionRuntimeErrorNotification/)
  assert.match(nativeRust, /device_lost: bool/)
  assert.match(macAdapter, /fn terminal_state[\s\S]*CameraTerminalState::DeviceLost/)
  assert.match(native, /renameatx_np\(.+RENAME_EXCL/)
  assert.match(recorderBuild, /\.file\("src\/macos_camera_native\.mm"\)/)
  assert.match(recorderBuild, /rustc-link-lib=framework=AVFoundation/)
  assert.match(macInfo, /<key>NSCameraUsageDescription<\/key>/)
  assert.match(macEntitlements, /<key>com\.apple\.security\.device\.camera<\/key>/)
  assert.match(tauriConfig, /"entitlements": "macos-entitlements\.plist"/)
})

test('Recorder presents a selectable camera and preserves a separate editable take', () => {
  const panel = read('ui/src/panels/Record/index.tsx')
  const session = read('ui/src/app/useRecordingSession.ts')
  const control = read('ui/src/panels/Record/CameraControl.tsx')
  const preview = read('ui/src/panels/Record/StudioPreview.tsx')
  const placement = read('app/server/src/dispatch/screen_record_handlers/camera_foundation.rs')

  for (const selector of [
    'data-cut-rec-camera-toggle',
    'data-cut-rec-camera-device',
    'data-cut-rec-camera-state',
  ]) assert.match(control, new RegExp(selector))
  assert.match(control, /Include a camera take/)
  assert.match(control, /Edit the camera later \(own track\)/)
  assert.match(control, /The camera gets its own Camera track in Edit; you can move, resize, cut or hide it\./)
  assert.match(control, /The camera is drawn into the video as recorded\./)
  assert.match(control, /data-cut-rec-camera-separate/)
  const preset = read('ui/src/app/recordingPreset.ts')
  assert.match(
    session,
    /callVerb\('screen_record\.polish',\s*\{\s*\.\.\.recordingPolishArgs\(result\.source, result\.plan, preset\),\s*expected_project_origin_sha256:\s*targetProjectIdentity\.origin_path_sha256,\s*\}\)/,
  )
  assert.match(preset, /preset\.cameraId && !preset\.raw\s*\? \{ camera: preset\.cameraSeparate === false \? 'baked' as const : 'separate' as const \} : \{\}/)
  assert.doesNotMatch(control, /type="text"/)
  assert.match(panel, /return normalizeRecordingPresetForStart\(\{[^}]*\bcameraSeparate,/)
  assert.match(panel, /\.\.\.\(studio\.camera\.enabled && cameraDeviceId && !rawCapture \? \{ cameraId: cameraDeviceId \} : \{\}\)/)
  assert.match(panel, /session\.requestStart\(preset\)/)
  assert.match(session, /if \(preset\.cameraId && !preset\.raw\) \{\s*args\.camera_id = preset\.cameraId\s*args\.camera_presentation = preset\.cameraSeparate === false \? 'baked' : 'separate'\s*\}/)
  assert.match(panel, /screen_record\.studio_event/)
  assert.match(preview, /data-cut-rec-camera-layout-preview/)
  // The whole recording (screen clip and its sound, clip markers, camera track and clip, take link,
  // system sound) enters the project as ONE history step: the server's landing stages every part on
  // one copy of the project and commits it with one store call, so one Undo removes all of it.
  const landing = read('app/server/src/dispatch/screen_record_handlers/landing.rs')
  const polish = read('app/server/src/dispatch/screen_record_handlers.rs')
  const store = read('app/core/src/store/recording_landing.rs')
  const live = (source) => source
    .replace(/#\[cfg\(test\)\]\nmod placement_window_tests \{[\s\S]*?\n\}\n/, '')
    .split('#[cfg(test)]\nmod tests')[0]
  const stage = landing.indexOf('cut_core::RecordingLanding::new(&store.project)')
  const commit = landing.indexOf('store.commit_recording_landing(landing,')
  assert.ok(stage > 0 && commit > stage, 'the landing stages on one copy of the project, then commits it')
  assert.equal(landing.match(/commit_recording_landing\(/g)?.length, 1, 'the landing commits exactly once')
  for (const part of [/stage_screen\s*\(\s*&\s*mut\s+landing\s*,/, /camera_foundation::stage_camera\(\s*&mut landing,/,
    /take_edit::stage_polished_link\(\s*&mut landing,/, /stage_system_audio\(\s*&mut landing,/]) {
    const at = landing.search(part)
    assert.ok(at > stage && at < commit, `${part} is staged inside the one landing`)
  }
  // The landing records no timeline step of its own: track and insert verbs are staged steps of the
  // one record (landing.apply), files are registered off the timeline (media_import, auto_place:false).
  assert.equal(landing.match(/"edit\.add_track"/g)?.length, landing.match(/\.apply\(\s*"edit\.add_track"/g)?.length)
  const inserts = [...landing.matchAll(/\blanding\s*\.\s*apply\s*\(\s*"edit\.insert"\s*,/g)]
  assert.equal(landing.match(/"edit\.insert"/g)?.length ?? 0, inserts.length, 'every insert is staged with landing.apply')
  const insideLanding = ({ index }) => index > stage && index < commit
  const helperInserts = inserts.filter((insert) => !insideLanding(insert))
  if (helperInserts.length > 0) {
    // The tail microphone helper is defined below the commit. Its calls must stage on the same landing before it commits.
    const tailMic = landing.match(/^fn stage_tail_mic\s*\(\s*landing:\s*&mut\s+cut_core::RecordingLanding,[\s\S]*?^\}/m)
    assert.ok(tailMic && helperInserts.every(({ index }) => index > tailMic.index && index < tailMic.index + tailMic[0].length),
      'inserts outside the staging block belong to the tail microphone helper')
    const tailMicCalls = [...landing.matchAll(/\bstage_tail_mic\b/g)]
      .filter(({ index }) => index !== tailMic.index + 'fn '.length)
    assert.ok(tailMicCalls.length > 0 && tailMicCalls.every((call) =>
      insideLanding(call) && /^stage_tail_mic\s*\(\s*&mut\s+landing\s*,/.test(landing.slice(call.index))),
    'every tail microphone insert runs inside the one landing')
  }
  assert.doesNotMatch(landing, /dispatch\([^)]*"edit\.|store\.apply\(|apply_lowered\(|commit_staged\(|commit_insert_dispatch\(/)
  assert.doesNotMatch(landing, /"ripple"\s*:\s*true\b/, 'recording landing never ripples')
  assert.match(landing, /"auto_place": false/)
  // The polish verb hands the placement to the landing and places nothing itself.
  assert.match(polish, /landing::land\(/)
  assert.doesNotMatch(live(polish), /"edit\.add_track"|"edit\.insert"|"screen_record\.take_link"|place_camera_artifact/)
  // The camera part is staged inside that landing; its file only registers its asset off the timeline.
  assert.match(placement, /landing\s*\.place_camera\(cut_core::CameraStaging \{/)
  assert.doesNotMatch(live(placement), /"edit\.add_track"|"edit\.insert"|commit_recording_landing\(|apply_atomic_camera_placement|store\.apply\(/)
  assert.match(placement, /camera_track_id/)
  // The core commits all staged steps as one replayable journal record.
  assert.match(store, /pub fn commit_recording_landing\(/)
  assert.equal(live(store).match(/self\.commit_staged\(/g)?.length, 1, 'one journal record per landing')
  assert.match(store, /pub fn place_camera\(&mut self, camera: CameraStaging\)/)
})
