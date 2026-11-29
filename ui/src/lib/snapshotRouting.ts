import type { CaptureResult } from './capture'

/** Keep the page capture available when the desktop picture cannot be taken. */
export async function captureWithRoute(
  nativeCapture: (() => Promise<string>) | null,
  pageCapture: () => Promise<CaptureResult>,
  verifyNative?: (png: string) => Promise<CaptureResult>,
): Promise<CaptureResult> {
  let reason = 'The desktop app is not available in this browser.'
  if (nativeCapture) {
    try {
      const png = await nativeCapture()
      if (!png) throw new Error('The desktop picture was empty.')
      const result = verifyNative ? await verifyNative(png) : { png_base64: png, notes: [] }
      return { ...result, notes: ['route: native', ...result.notes] }
    } catch (error) {
      reason = error instanceof Error ? error.message : typeof error === 'string' ? error : 'The desktop picture could not be taken.'
    }
  }
  const result = await pageCapture()
  return { ...result, notes: ['route: page', reason || 'The desktop picture could not be taken.', ...result.notes] }
}
