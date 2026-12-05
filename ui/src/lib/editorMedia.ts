// The owned window uses its private session to mint media links.
import { privateEditorSession } from './editorSession'
import { createPrivateMediaClient } from './privateMediaHandle'

export const editorMedia = createPrivateMediaClient(privateEditorSession)
