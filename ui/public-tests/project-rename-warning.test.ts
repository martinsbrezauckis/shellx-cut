import assert from 'node:assert/strict'
import { publishRenameIndexWarning } from '../src/topbar/projectRenameFeedback'
import { USER_ACTION_FEEDBACK_EVENT } from '../src/lib/userActionFeedback'

const events: Array<{ message: string; source: string; code: string; tone: string }> = []
const documentEvents = new EventTarget()
documentEvents.addEventListener(USER_ACTION_FEEDBACK_EVENT, (event) => {
  events.push((event as CustomEvent).detail)
})
Object.assign(globalThis, { document: documentEvents })

publishRenameIndexWarning([{ code: 'unrelated', message: 'Ignore me' }])
assert.deepEqual(events, [], 'an unrelated warning does not raise a rename notice')

publishRenameIndexWarning([{
  code: 'projects_index_stale',
  message: 'Your project was renamed, but the recent project list may still show its old name.',
  suggested_action: 'Reopen the project to refresh its name in the recent project list.',
}])
assert.deepEqual(events, [{
  message: 'Your project was renamed, but the recent project list may still show its old name. · Reopen the project to refresh its name in the recent project list.',
  source: 'project.rename', code: 'projects_index_stale', tone: 'info',
}])

events.length = 0
publishRenameIndexWarning([
  { code: 'projects_index_unavailable', message: 'The recent project list could not be updated.' },
  { code: 'projects_index_stale', message: 'duplicate' },
])
assert.equal(events.length, 1, 'one successful rename shows one index notice')
assert.equal(events[0].tone, 'info', 'a successful rename is not announced as a failure')
