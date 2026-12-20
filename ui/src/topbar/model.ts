import { callVerb } from '../lib/client'
import type { WorkspaceMode } from '../layout/useLayout'

/** The workspace modes in production order. */
export const WORKSPACE_MODES: { id: WorkspaceMode; label: string; hint: string }[] = [
  { id: 'edit', label: 'Edit', hint: 'The full timeline editor' },
  { id: 'record', label: 'Record', hint: 'Capture your screen → polished clip' },
]

/**
 * Export menu entries, each mapping to one public verb call.
 * The render-backed entries ('video' + every publish) additionally accept the
 * footage QC `profile` (second `run` arg — export.publish{profile} passes it
 * through to render.final's check battery; the 'video' entry sends it to
 * render.final directly). undefined = engine default; the topbar maps its
 * shared 'auto' choice to undefined at the call site (onExport). The other
 * entries (audio/gif/frame/interchange/text) have no check battery — no arg.
 */
export const EXPORT_OPTIONS = [
  { id: 'video', group: 'deliver', label: 'Video (.mp4) — render the timeline', defaultPath: 'ShellX Cut render.mp4', filters: [{ name: 'MP4 video', extensions: ['mp4'] }], run: (path?: string, profile?: PublishProfile, origin?: string) => callVerb('render.final', { preset: 'standard', ...(profile ? { profile } : {}), ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'audio', group: 'deliver', label: 'Audio (.mp3) — timeline audio only', defaultPath: 'audio.mp3', filters: [{ name: 'MP3 audio', extensions: ['mp3'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.audio', { format: 'mp3', ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'gif', group: 'deliver', label: 'GIF (looping — first 15s)', defaultPath: 'clip.gif', filters: [{ name: 'GIF image', extensions: ['gif'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.gif', { ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'frame', group: 'deliver', label: 'Still frame at playhead (→ Assets)', defaultPath: 'frame.jpg', filters: [{ name: 'JPEG image', extensions: ['jpg', 'jpeg'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.frame', { at_ms: 0, ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'pub_youtube', group: 'publish', label: 'Export for YouTube (1080p 16:9)', defaultPath: 'youtube.mp4', filters: [{ name: 'MP4 video', extensions: ['mp4'] }], run: (path?: string, profile?: PublishProfile, origin?: string) => callVerb('export.publish', { platform: 'youtube', ...(profile ? { profile } : {}), ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'pub_tiktok', group: 'publish', label: 'Export for TikTok / Shorts (9:16)', defaultPath: 'tiktok.mp4', filters: [{ name: 'MP4 video', extensions: ['mp4'] }], run: (path?: string, profile?: PublishProfile, origin?: string) => callVerb('export.publish', { platform: 'tiktok', ...(profile ? { profile } : {}), ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'pub_reels', group: 'publish', label: 'Export for Instagram Reels (9:16)', defaultPath: 'reels.mp4', filters: [{ name: 'MP4 video', extensions: ['mp4'] }], run: (path?: string, profile?: PublishProfile, origin?: string) => callVerb('export.publish', { platform: 'reels', ...(profile ? { profile } : {}), ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'pub_x', group: 'publish', label: 'Export for X / Twitter (16:9)', defaultPath: 'x-twitter.mp4', filters: [{ name: 'MP4 video', extensions: ['mp4'] }], run: (path?: string, profile?: PublishProfile, origin?: string) => callVerb('export.publish', { platform: 'x', ...(profile ? { profile } : {}), ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'fcpxml', group: 'interchange', label: 'Final Cut Pro XML', defaultPath: 'timeline.fcpxml', filters: [{ name: 'Final Cut Pro XML', extensions: ['fcpxml'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.xml', { format: 'fcpxml', ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'premiere', group: 'interchange', label: 'Premiere XML', defaultPath: 'premiere.xml', filters: [{ name: 'Premiere XML', extensions: ['xml'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.xml', { format: 'premiere', ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'resolve', group: 'interchange', label: 'Resolve XML', defaultPath: 'resolve.fcpxml', filters: [{ name: 'Resolve XML', extensions: ['fcpxml', 'xml'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.xml', { format: 'resolve', ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'otio', group: 'interchange', label: 'OpenTimelineIO (.otio)', defaultPath: 'timeline.otio', filters: [{ name: 'OpenTimelineIO', extensions: ['otio'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.otio', { ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'edl', group: 'interchange', label: 'CMX3600 EDL (.edl)', defaultPath: 'timeline.edl', filters: [{ name: 'CMX3600 EDL', extensions: ['edl'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.edl', { ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'srt', group: 'text', label: 'Captions (.srt)', defaultPath: 'captions.srt', filters: [{ name: 'SRT captions', extensions: ['srt'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.srt', { ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'vtt', group: 'text', label: 'Captions (.vtt — web)', defaultPath: 'captions.vtt', filters: [{ name: 'WebVTT captions', extensions: ['vtt'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.vtt', { ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'ass', group: 'text', label: 'Styled captions (.ass)', defaultPath: 'captions.ass', filters: [{ name: 'ASS captions', extensions: ['ass'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.ass', { karaoke: false, ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'ass_karaoke', group: 'text', label: 'Karaoke (.ass · estimated timing)', defaultPath: 'captions-karaoke.ass', filters: [{ name: 'ASS captions', extensions: ['ass'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.ass', { karaoke: true, ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'chapters', group: 'text', label: 'Chapters (YouTube/podcast)', defaultPath: 'chapters.txt', filters: [{ name: 'Chapter list', extensions: ['txt'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.chapters', { ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
  { id: 'transcript', group: 'text', label: 'Transcript (.md)', defaultPath: 'transcript.md', filters: [{ name: 'Markdown transcript', extensions: ['md'] }], run: (path?: string, _profile?: PublishProfile, origin?: string) => callVerb('export.transcript', { format: 'md', timestamps: true, ...(path ? { path } : {}), ...(origin ? { expected_project_origin_sha256: origin } : {}) }) },
] as const

export const EXPORT_GROUPS = [
  { id: 'deliver', label: 'Deliver' },
  { id: 'publish', label: 'Platform exports' },
  { id: 'interchange', label: 'Interchange' },
  { id: 'text', label: 'Visible caption tracks and chapters' },
] as const

export const ASYNC_RENDER_IDS = new Set<string>(['video', 'pub_youtube', 'pub_tiktok', 'pub_reels', 'pub_x'])

export const PRESETS = ['draft', 'standard', 'high'] as const
export type Preset = (typeof PRESETS)[number]

export const PROFILES = ['auto', 'talking_head', 'silent_screen_demo'] as const
export type Profile = (typeof PROFILES)[number]
/** The wire subset of Profile: what export.publish{profile} accepts ('auto' is
 *  a UI-only value meaning "omit the arg — engine default + auto-detect"). */
export type PublishProfile = Exclude<Profile, 'auto'>

export const ASPECTS = ['project', '16:9', '9:16', '1:1', '4:5'] as const
export type Aspect = (typeof ASPECTS)[number]

export const REFRAME_PRESETS = ['talking_head', 'sports', 'pets', 'cars', 'general'] as const
export type ReframePreset = (typeof REFRAME_PRESETS)[number]

export const FORMATS = ['h264', 'hevc', 'vp9', 'prores', 'av1'] as const
export type FileFormat = (typeof FORMATS)[number]

export const FORMAT_LABELS: Record<FileFormat, string> = {
  h264: 'Video (.mp4) — H.264',
  hevc: 'HEVC (.mp4) — smaller',
  vp9: 'WebM (.webm) — VP9',
  prores: 'ProRes (.mov)',
  av1: 'AV1 (.mp4)',
}

export const LOUDNESS = ['off', '-14', '-16', '-23'] as const
export type Loudness = (typeof LOUDNESS)[number]

export const LOUDNESS_LABELS: Record<Loudness, string> = {
  off: 'Off — no normalization',
  '-14': '−14 LUFS — social (YouTube/Spotify)',
  '-16': '−16 LUFS — podcast (Apple)',
  '-23': '−23 LUFS — EBU R128 broadcast',
}

export function selectedOption<T extends string>(options: readonly T[], value: string, fallback: T): T {
  for (const option of options) {
    if (option === value) return option
  }
  return fallback
}
