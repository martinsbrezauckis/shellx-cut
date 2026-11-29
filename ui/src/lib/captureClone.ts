import { cloneNode } from 'html-to-image/lib/clone-node'
import { clonePseudoElements } from 'html-to-image/lib/clone-pseudos'
import { embedWebFonts } from 'html-to-image/lib/embed-webfonts'
import { embedImages } from 'html-to-image/lib/embed-images'
import { applyStyle } from 'html-to-image/lib/apply-style'
import { getImageSize, nodeToDataURL } from 'html-to-image/lib/util'
import type { Options } from 'html-to-image/lib/types'

let sequence = 0

// Split CSS layers without splitting the commas inside gradient functions.
function backgroundLayers(value: string): string[] {
  let depth = 0, start = 0
  const layers: string[] = []
  for (let i = 0; i < value.length; i++) {
    if (value[i] === '(') depth++
    else if (value[i] === ')') depth--
    else if (value[i] === ',' && depth === 0) { layers.push(value.slice(start, i).trim()); start = i + 1 }
  }
  layers.push(value.slice(start).trim())
  return layers
}

type ScrollBackground = { image: string, shadows: Array<{ side: 'top' | 'bottom', image: string, height: string }> }

function visibleScrollBackground(element: HTMLElement): ScrollBackground | null {
  const style = getComputedStyle(element)
  const images = backgroundLayers(style.backgroundImage)
  const attachments = backgroundLayers(style.backgroundAttachment)
  const positions = backgroundLayers(style.backgroundPositionY)
  const sizes = backgroundLayers(style.backgroundSize)
  const edge = (index: number) => {
    const position = positions[index % positions.length]
    return position === '0%' || position === 'top' ? 'top' : position === '100%' || position === 'bottom' ? 'bottom' : null
  }
  const covers = images.map((image, i) => attachments[i % attachments.length] === 'local' && image.includes('gradient(') ? edge(i) : null)
  if (!covers.some(Boolean)) return null
  const scrolls = images.map((image, i) => attachments[i % attachments.length] === 'scroll' && image.includes('gradient(') ? edge(i) : null)
  const paired = new Set(covers.filter((side): side is 'top' | 'bottom' => side !== null && scrolls.includes(side)))
  if (!paired.size) return null
  const scrollable = element.scrollHeight > element.clientHeight
  const topVisible = scrollable && element.scrollTop > 0.5
  const bottomVisible = scrollable && element.scrollTop + element.clientHeight < element.scrollHeight - 0.5
  const shadows: ScrollBackground['shadows'] = []
  const image = images.map((image, i) => {
    if (covers[i] && paired.has(covers[i]!)) return 'none'
    const side = scrolls[i]
    if (side && paired.has(side)) {
      if (side === 'top' ? topVisible : bottomVisible) {
        const size = sizes[i % sizes.length].split(/\s+/)
        shadows.push({ side, image, height: size[1] || size[0] })
      }
      return 'none'
    }
    return image
  }).join(', ')
  return { image, shadows }
}

// Own each copied node even if a later child fails. The library's video
// clone draws a second, unowned canvas; use the sampled frame instead.
async function clonePage(node: Node, options: Options, frames: Map<HTMLVideoElement | HTMLImageElement, string>, owned: Set<Node>, isRoot = false): Promise<Node | null> {
  if (!isRoot && options.filter && !options.filter(node as HTMLElement)) return null
  if (node instanceof HTMLVideoElement) {
    const image = document.createElement('img')
    owned.add(image)
    const frame = frames.get(node)
    if (!frame) throw new Error('the app view changed while taking the picture; try the picture again')
    image.src = frame
    const style = getComputedStyle(node)
    for (const name of Array.from(style)) image.style.setProperty(name, style.getPropertyValue(name), style.getPropertyPriority(name))
    clonePseudoElements<HTMLElement>(node, image, options)
    return image
  }
  // Preserve library styles, pseudo elements, input values and SVG symbols,
  // while owning recursion so it cannot allocate a hidden video canvas.
  const copy = await cloneNode(node as HTMLElement, { ...options, filter: () => false }, true)
  if (!copy) return null
  owned.add(copy)
  if (node instanceof SVGElement && node.tagName.toLowerCase() === 'svg') return copy
  const children = node instanceof HTMLSlotElement ? node.assignedNodes()
    : node instanceof HTMLIFrameElement && node.contentDocument?.body ? node.contentDocument.body.childNodes
    : (node instanceof Element && node.shadowRoot ? node.shadowRoot : node).childNodes
  for (const child of Array.from(children)) {
    const childCopy = await clonePage(child, options, frames, owned)
    if (childCopy) copy.appendChild(childCopy)
  }
  return copy
}

function releaseCopies(owned: Set<Node>): void {
  const elements = new Set<Element>()
  for (const node of owned) if (node instanceof Element) {
    elements.add(node)
    for (const child of node.querySelectorAll('*')) elements.add(child)
  }
  for (const element of elements) {
    if (element instanceof HTMLImageElement) {
      element.onload = null; element.onerror = null
      element.removeAttribute('srcset')
      // An absent src keeps detached fallback image trees alive in Chromium.
      // Empty src releases the pixels without retaining those trees.
      element.src = ''
      // embedImages installs a decode callback on some cloned images.
      if (Object.hasOwn(element, 'decode')) delete (element as Partial<HTMLImageElement>).decode
    }
    if (element instanceof HTMLCanvasElement) { element.width = 0; element.height = 0 }
    if (element instanceof SVGElement) { element.removeAttribute('href'); element.removeAttribute('xlink:href') }
    if (element instanceof HTMLElement || element instanceof SVGElement) element.style.cssText = ''
    element.replaceChildren()
    element.remove()
  }
  owned.clear()
}

/** Replace media only in the detached copy, retaining its page position and styles. */
export async function mediaSvg(
  root: HTMLElement,
  frames: Map<HTMLVideoElement | HTMLImageElement, string>,
  options: Options,
  backgrounds: Map<Element, string> = new Map(),
): Promise<string> {
  const originals: Element[] = []
  const vectors: SVGElement[] = []
  const attribute = `data-cut-background-${++sequence}`
  const scrollAttribute = `${attribute}-scroll`
  const offsetAttribute = `${attribute}-offset`
  const contentAttribute = `${attribute}-content`
  const bounds = root.getBoundingClientRect()
  const visibleContent = [root, ...Array.from(root.querySelectorAll('*'))].filter((element): element is HTMLElement => {
    if (!(element instanceof HTMLElement) || getComputedStyle(element).contentVisibility !== 'auto') return false
    const rect = element.getBoundingClientRect()
    return rect.width > 0 && rect.height > 0 && rect.right > bounds.left && rect.left < bounds.right && rect.bottom > bounds.top && rect.top < bounds.bottom
  })
  visibleContent.forEach((element, index) => element.setAttribute(contentAttribute, String(index)))
  // These shared overlays and the Settings body contain ordinary scrolling
  // children. DOM scroll offsets are properties and are lost in SVG markup.
  const offsetSelector = '.ds-menu, .ds-select__list, .ds-drawer__body, .settings-body'
  const offsets = [root, ...Array.from(root.querySelectorAll(offsetSelector))]
    .filter((element): element is HTMLElement => element instanceof HTMLElement && element.matches(offsetSelector) && (element.scrollTop !== 0 || element.scrollLeft !== 0))
    .map(element => ({ element, top: element.scrollTop, left: element.scrollLeft }))
  offsets.forEach(({ element }, index) => element.setAttribute(offsetAttribute, String(index)))
  const scrollBackgrounds = [root, ...Array.from(root.querySelectorAll('*')).filter((element): element is HTMLElement => element instanceof HTMLElement)]
    .map(element => ({ element, image: visibleScrollBackground(element) }))
    .filter((entry): entry is { element: HTMLElement, image: ScrollBackground } => entry.image !== null)
  scrollBackgrounds.forEach(({ element }, index) => element.setAttribute(scrollAttribute, String(index)))
  let number = 0
  for (const element of backgrounds.keys()) element.setAttribute(attribute, String(number++))
  const owned = new Set<Node>()
  let clone: HTMLElement | null = null
  try {
    try {
      clone = await clonePage(root, {
      ...options,
      filter: (node) => {
        const include = !options.filter || options.filter(node)
        if (include && node instanceof SVGElement && node.tagName.toLowerCase() === 'svg') vectors.push(node)
        if (include && (node instanceof HTMLImageElement || node instanceof HTMLVideoElement || node instanceof HTMLCanvasElement)) originals.push(node)
        return include
      },
      }, frames, owned, true) as HTMLElement | null
    } finally {
      for (const element of backgrounds.keys()) element.removeAttribute(attribute)
      for (const { element } of scrollBackgrounds) element.removeAttribute(scrollAttribute)
      for (const { element } of offsets) element.removeAttribute(offsetAttribute)
      for (const element of visibleContent) element.removeAttribute(contentAttribute)
    }
    if (!clone) throw new Error('the app picture could not be copied')
    const page = clone
    visibleContent.forEach((_, index) => {
      const selector = `[${contentAttribute}="${index}"]`
      const element = page.matches(selector) ? page : page.querySelector(selector)
      if (!(element instanceof HTMLElement)) throw new Error('visible content could not be placed in the app picture')
      element.removeAttribute(contentAttribute)
      element.style.setProperty('content-visibility', 'visible')
    })
    offsets.forEach(({ top, left }, index) => {
      const selector = `[${offsetAttribute}="${index}"]`
      const element = page.matches(selector) ? page : page.querySelector(selector)
      if (!(element instanceof HTMLElement)) throw new Error('a scrolled view could not be placed in the app picture')
      element.removeAttribute(offsetAttribute)
      for (const child of Array.from(element.children)) {
        if (!(child instanceof HTMLElement)) continue
        const transform = child.style.transform
        child.style.transform = `translate(${-left}px, ${-top}px)${transform && transform !== 'none' ? ` ${transform}` : ''}`
      }
    })
    scrollBackgrounds.forEach(({ image }, index) => {
      const selector = `[${scrollAttribute}="${index}"]`
      const element = page.matches(selector) ? page : page.querySelector(selector)
      if (!(element instanceof HTMLElement)) throw new Error('a scroll shadow could not be placed in the app view')
      element.removeAttribute(scrollAttribute)
      element.style.setProperty('background-image', image.image)
      if (image.shadows.length && element.style.position === 'static') element.style.position = 'relative'
      for (const shadow of image.shadows) {
        const overlay = document.createElement('div')
        overlay.setAttribute('data-cut-scroll-shadow', shadow.side)
        overlay.setAttribute('aria-hidden', 'true')
        overlay.style.cssText = `position:absolute;${shadow.side}:0;left:0;right:0;height:${shadow.height};pointer-events:none;z-index:2147483647;background-image:${shadow.image};background-repeat:no-repeat;background-size:100% 100%`
        element.appendChild(overlay)
      }
    })
    // A preview can be replaced while the asynchronous page copy is made. Do
    // not claim that a sampled frame was placed if its video has disappeared,
    // or use a newly arrived video's unverified frame from the cloning library.
    const copiedVideos = originals.filter((element): element is HTMLVideoElement => element instanceof HTMLVideoElement)
    const sampledVideos = Array.from(frames.keys()).filter((element): element is HTMLVideoElement => element instanceof HTMLVideoElement)
    if (copiedVideos.length !== sampledVideos.length || copiedVideos.some(video => !frames.has(video))) {
      throw new Error('the app view changed while taking the picture; try the picture again')
    }
    number = 0
    for (const picture of backgrounds.values()) {
      const element = page.querySelector(`[${attribute}="${number++}"]`)
      if (!(element instanceof HTMLElement)) throw new Error('a background picture could not be placed in the app view')
      element.removeAttribute(attribute)
      element.style.setProperty('background-image', `url("${picture}")`)
      element.style.setProperty('background-size', '100% 100%')
      element.style.setProperty('background-position', '0 0')
      element.style.setProperty('background-repeat', 'no-repeat')
      element.style.setProperty('background-origin', 'border-box')
    }
    // The cloning library copies SVG trees without their descendants' computed
    // styles. Preserve those styles so, for example, unfilled guide rectangles
    // do not turn into solid black rectangles over the picture.
    const vectorCopies = Array.from(page.querySelectorAll('svg')).filter(svg => !svg.parentElement?.closest('svg'))
    if (vectorCopies.length < vectors.length) throw new Error('the picture guides could not be copied')
    vectors.forEach((vector, index) => {
      const source = Array.from(vector.querySelectorAll('*'))
      const target = Array.from(vectorCopies[index].querySelectorAll('*'))
      if (source.length !== target.length) throw new Error('the picture guides could not be copied')
      source.forEach((element, childIndex) => {
        const copied = target[childIndex] as SVGElement
        const style = getComputedStyle(element)
        for (const name of Array.from(style)) copied.style.setProperty(name, style.getPropertyValue(name), style.getPropertyPriority(name))
      })
    })
    const copies = Array.from(page.querySelectorAll('img, canvas'))
    if (copies.length !== originals.length) throw new Error('the media pictures could not be placed in the app view')
    originals.forEach((original, index) => {
      const frame = frames.get(original as HTMLVideoElement | HTMLImageElement)
      if (!frame) return
      const copy = copies[index]
      if (!(copy instanceof HTMLImageElement)) throw new Error('a media picture could not be placed in the app view')
      const style = original instanceof HTMLVideoElement ? getComputedStyle(original) : null
      // WebKit can paint a detached video copy black even though the sampled
      // frame is valid. An SVG image keeps that frame in the same page layer.
      if (original instanceof HTMLVideoElement && style?.objectPosition === '50% 50%'
        && ['contain', 'cover', 'fill'].includes(style.objectFit)) {
        const picture = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
        picture.setAttribute('data-cut-captured-video', '')
        picture.setAttribute('viewBox', `0 0 ${original.videoWidth} ${original.videoHeight}`)
        picture.setAttribute('preserveAspectRatio', style.objectFit === 'fill' ? 'none' : `xMidYMid ${style.objectFit === 'cover' ? 'slice' : 'meet'}`)
        picture.style.cssText = copy.style.cssText
        const image = document.createElementNS('http://www.w3.org/2000/svg', 'image')
        image.setAttribute('width', String(original.videoWidth))
        image.setAttribute('height', String(original.videoHeight))
        image.setAttribute('href', frame)
        picture.appendChild(image)
        copy.replaceWith(picture)
      } else copy.src = frame
      // WebKit can leave decode() pending forever for a detached image. The
      // prepared data is loaded when the serialized SVG is rasterized instead.
    })
    await embedWebFonts(page, options)
    await embedImages(page, options)
    applyStyle(page, options)
    const { width, height } = getImageSize(root, options)
    return await nodeToDataURL(page, width, height)
  } finally {
    releaseCopies(owned)
  }
}
