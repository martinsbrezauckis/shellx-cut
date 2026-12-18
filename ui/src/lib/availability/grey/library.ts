import type { GreyRule } from '../types'

// Rules for Library, Assets, Projects use the `library.` prefix.
// Rules shared with other screens live in common.ts.
// Assets and Projects use library.assets- and library.projects-.
export const libraryAssetsProjectsGreyRules: readonly GreyRule[] = [
  { id: 'library.assets-in-use', state: 'not-now', sentence: 'Remove its clips from the timeline first.' },
  { id: 'library.assets-source-loading', state: 'busy', sentence: 'Wait for the source to load.' },
  { id: 'library.assets-no-video-track', state: 'not-now', sentence: 'Add a video track first.', next: { label: 'Add video track', verb: 'edit.add_track' } },
  { id: 'library.assets-no-audio-track', state: 'not-now', sentence: 'Add an audio track first.', next: { label: 'Add audio track', verb: 'edit.add_track' } },
  { id: 'library.assets-no-target', state: 'not-now', sentence: 'Choose a track to overwrite first.' },
  { id: 'library.assets-still-length', state: 'not-now', sentence: 'Fix the still length first.', next: { label: 'Show field' } },
  { id: 'library.assets-crossfade-at-playhead', state: 'not-now', sentence: 'Move the playhead away from the crossfade first.' },
  { id: 'library.assets-nothing-ticked', state: 'not-now', sentence: 'Tick a file to relink first.' },
  { id: 'library.projects-name-empty', state: 'not-now', sentence: 'Name the project first.' },
  { id: 'library.projects-folder-missing', state: 'not-now', sentence: 'The project folder is missing.', next: { label: 'Forget from list', verb: 'project.forget' } },
  { id: 'library.projects-delete-open', state: 'not-now', sentence: 'Close the project before deleting it.', next: { label: 'Close project', verb: 'project.close' } },
  { id: 'library.projects-no-destination', state: 'not-now', sentence: 'Choose a destination folder first.' },
  { id: 'library.projects-copy-name-invalid', state: 'not-now', sentence: 'Fix the copy name first.', next: { label: 'Show field' } },
  { id: 'library.projects-copy-name-taken', state: 'not-now', sentence: 'That name already exists in this folder.' },
  { id: 'library.projects-insufficient-space', state: 'not-now', sentence: 'Choose a destination with more free space.' },
  { id: 'library.projects-sources-not-reviewed', state: 'not-now', sentence: 'Confirm you reviewed the source files first.' },
]

export const libraryGreyRules: readonly GreyRule[] = [...libraryAssetsProjectsGreyRules]
