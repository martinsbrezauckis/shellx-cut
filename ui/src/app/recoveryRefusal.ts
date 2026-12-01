// Adapt agent-oriented recovery actions for the controls on the person's notice.
import { displayMediaPath } from '../lib/mediaPath'
import { recoverOutcome } from './recordingRecoveryModel'

interface Refusal {
  code?: string
  message?: string
  cause?: string | null
  suggested_action?: string | null
}

export function humanRecoveryRefusal(error: Refusal | undefined, filesFolder: string | null): string {
  const displayError = error?.code === 'invalid_args' && error.message === 'capture_id is not valid'
    ? { ...error, message: "This recording's identifier is invalid", cause: 'The recording could not be identified', suggested_action: 'Dismiss this notice or contact support.' }
    : error?.code === 'invalid_args' && error.message === 'verb args did not match the schema'
      ? { ...error, message: 'The recording could not be requested', cause: 'The recovery request was invalid', suggested_action: 'Contact support for help with this recovery.' }
      : error?.code === 'ffmpeg' && error.cause?.startsWith('ffmpeg or ffprobe ')
        ? { ...error, cause: `FFmpeg${error.cause.slice(6)}` }
        : error
  const action = displayError?.suggested_action ?? ''
  const known = action.trim().toLowerCase().replace(/[.!]$/, '')
  let humanAction = action
  if (displayError?.code === 'nothing_recoverable' || known === 'dismiss the notice with screen_record.pending_dismiss; the leftover files stay in files_folder') humanAction = 'Dismiss this notice.'
  else if (displayError?.code === 'ffmpeg' && known === 'install or configure ffmpeg and ffprobe, then call screen_record.recover again') {
    humanAction = 'Open Settings > Video & performance to install or set up FFmpeg and ffprobe, then try again.'
  } else if (displayError?.code === 'ffmpeg' && known === 'call screen_record.pending for the original take; recover it or retry screen_record.polish after checking its audio files') {
    humanAction = "Keep the original recording and check the recording's audio files, then try adding the recording again."
  } else if (displayError?.code === 'tool_missing' && /^(ffmpeg|ffprobe) is not installed$/.test(displayError.message ?? '') && action.includes('system.set_ffmpeg')) {
    humanAction = 'Open Settings > Video & performance to install or set up FFmpeg and ffprobe, then try again.'
  } else if (displayError?.code === 'ffmpeg' && (known === 'choose a working video tool with its matching media inspector in settings > video tool, then retry the media check' || known === 'check that the source file is readable, then check settings > video tool and retry the media check')) {
    humanAction = action.replace('Settings > Video tool', 'Settings > Video & performance')
  } else if (known === 'call project.create to start a project, or project.open to resume one' || known === "open the recording's project (project_path in screen_record.pending) with project.open, then recover again" || known === 'open the recording project with project.open, then recover again') humanAction = "Open the recording's project, then try again."
  else if (known === 'stop it with screen_record.stop') humanAction = 'Stop the recording, then try again.'
  else {
    // Check before inserting the actual path, which may itself contain dots or underscores.
    const withoutFolder = action.replaceAll('files_folder', 'the recording folder')
    const identifiers = withoutFolder.match(/\b[a-z][a-z0-9_]*(?:\.[a-z0-9_]+)+\b|\b[a-z]+(?:_[a-z]+)+\b/gi) ?? []
    const agentSyntax = identifiers.some((word) => !/\.(?:mp4|mov|wav|json|part|cutproj)$/i.test(word))
    humanAction = agentSyntax ? 'Contact support for help with this recovery.'
      : action.replaceAll('files_folder', filesFolder ? displayMediaPath(filesFolder) : 'the recording folder')
  }
  const result = recoverOutcome({ ok: false, error: { ...displayError, suggested_action: humanAction } })
  const folder = filesFolder ? displayMediaPath(filesFolder) : null
  return folder && !result.includes(folder) ? `${result} The files stay in ${folder}.` : result
}
