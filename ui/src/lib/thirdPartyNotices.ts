// thirdPartyNotices.ts — load the bundled THIRD-PARTY-NOTICES.txt for Settings > About.
//
// Role: the installers ship a generated list of the libraries compiled into the app (with their copyright lines and
// licence texts) next to NOTICE; the engine serves that one file as plain text at /api/third-party-notices. This
// loader returns the text or an honest, specific failure — it never invents text or swallows a refusal.
// Callers: panels/Environment/ThirdPartyNotices.tsx. Pure: the fetch function is injected for tests.

import { API_BASE } from './clientUrls'
import { editorFetch } from './editorSession'

export const THIRD_PARTY_NOTICES_URL = `${API_BASE}/api/third-party-notices`

export type ThirdPartyNoticesResult = { ok: true; text: string } | { ok: false; message: string }

// One plain sentence for every load failure: a person is not shown a status number or a network error text.
const NOTICES_NOT_LOADED = 'The notices could not be loaded. Try again, or read THIRD-PARTY-NOTICES.txt next to the installed app or in the public repository.'

export async function loadThirdPartyNotices(
  fetcher: (url: string) => Promise<{ ok: boolean; status: number; text: () => Promise<string> }> = (url) => editorFetch(url),
): Promise<ThirdPartyNoticesResult> {
  let response
  try {
    response = await fetcher(THIRD_PARTY_NOTICES_URL)
  } catch {
    return {
      ok: false,
      message: NOTICES_NOT_LOADED,
    }
  }
  const body = await response.text().catch(() => '')
  if (!response.ok) {
    return {
      ok: false,
      message: body.trim() || NOTICES_NOT_LOADED,
    }
  }
  if (!body.trim()) return { ok: false, message: 'The third-party notices file is empty. Reinstall ShellX Cut, or read THIRD-PARTY-NOTICES.txt in the public repository.' }
  return { ok: true, text: body }
}
