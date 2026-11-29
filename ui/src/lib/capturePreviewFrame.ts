// A black frame can be legitimate, so treat it as uncertain rather than missing.
// The check is intentionally conservative: neither a black sample nor a black
// resulting region can establish that the page picture contains the frame.
export function previewFrameUnverified(sample: Uint8ClampedArray, picture: Uint8ClampedArray): boolean {
  const hasLight = (pixels: Uint8ClampedArray) => {
    let bright = 0
    for (let i = 0; i + 3 < pixels.length; i += 4) {
      if (pixels[i + 3] > 0 && Math.max(pixels[i], pixels[i + 1], pixels[i + 2]) > 24) bright++
    }
    return bright >= Math.max(1, Math.ceil(pixels.length / 4 * 0.02))
  }
  if (sample.length === 0 || sample.length !== picture.length || !hasLight(sample) || !hasLight(picture)) return true
  let difference = 0, matchingBright = 0
  for (let i = 0; i < sample.length; i += 4) {
    let pixelDifference = 0
    for (let channel = 0; channel < 3; channel++) pixelDifference += Math.abs(sample[i + channel] - picture[i + channel])
    difference += pixelDifference
    if (sample[i + 3] > 0 && picture[i + 3] > 0 && Math.max(sample[i], sample[i + 1], sample[i + 2]) > 24
      && Math.max(picture[i], picture[i + 1], picture[i + 2]) > 24 && pixelDifference <= 180) matchingBright++
  }
  return matchingBright < Math.max(1, Math.ceil(sample.length / 4 * 0.02)) || difference / (sample.length / 4 * 3) > 35
}

/** Locate the whole video picture inside its element, excluding letterboxing. */
export function previewContentRect(
  rect: { left: number, top: number, width: number, height: number },
  sourceWidth: number, sourceHeight: number, fit: string, position: string,
): { left: number, top: number, width: number, height: number } | null {
  if (!['contain', 'fill'].includes(fit) || position !== '50% 50%' ||
      sourceWidth <= 0 || sourceHeight <= 0 || rect.width <= 0 || rect.height <= 0) return null
  const scale = fit === 'contain' ? Math.min(rect.width / sourceWidth, rect.height / sourceHeight) : 0
  const width = scale ? sourceWidth * scale : rect.width
  const height = scale ? sourceHeight * scale : rect.height
  return { left: rect.left + (rect.width - width) / 2, top: rect.top + (rect.height - height) / 2, width, height }
}

export function atPreviewTime(currentMs: number, targetMs: number, frameMs: number): boolean {
  return Number.isFinite(currentMs) && Number.isFinite(targetMs) && Number.isFinite(frameMs)
    && frameMs > 0 && Math.abs(currentMs - targetMs) <= frameMs / 2
}
