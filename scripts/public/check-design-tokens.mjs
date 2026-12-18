#!/usr/bin/env node
// check-design-tokens.mjs -- fails the build when a raw colour, radius, font size/weight, shadow colour or
// duration appears outside the token source. Uses the UI's TypeScript parser (npm ci in ui).
//
//   node scripts/public/check-design-tokens.mjs [--root ui/src] [--tokens ui/src/styles/tokens.css]
//        [--baseline file.json] [--write-baseline file.json] [--json report.json] [--verbose] [--strict-warn]
//
// Exit 0: clean, or no file got worse than the baseline.  Exit 1: violations (no baseline) or a ratchet increase.
// Exit 2: usage or I/O error.
import fs from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'

// ---------------------------------------------------------------- arguments
const args = process.argv.slice(2)
const opt = (name, def = null) => { const i = args.indexOf(name); return i >= 0 && i + 1 < args.length ? args[i + 1] : def }
const flag = (name) => args.includes(name)
const ROOT = path.resolve(opt('--root', 'ui/src'))
const TOKENS = path.resolve(opt('--tokens', path.join(ROOT, 'styles', 'tokens.css')))
const BASELINE = opt('--baseline')
const WRITE_BASELINE = opt('--write-baseline')
const JSON_OUT = opt('--json')
const VERBOSE = flag('--verbose')
if (flag('--help') || flag('-h')) { console.log(fs.readFileSync(new URL(import.meta.url), 'utf8').split('\n').slice(1, 9).join('\n')); process.exit(0) }
if (!fs.existsSync(ROOT) || !fs.statSync(ROOT).isDirectory()) { console.error('check-design-tokens: --root is not a directory: ' + ROOT); process.exit(2) }
if (!fs.existsSync(TOKENS)) { console.error('check-design-tokens: token file not found: ' + TOKENS); process.exit(2) }

// ---------------------------------------------------------------- rule table
// severity 'error' fails the build (subject to the baseline ratchet); 'warn' is reported only.
const RULES = {
  'color': ['error', 'raw colour literal (hex, rgb/hsl/..., named; also inside var() fallbacks): use a colour role token'],
  'radius': ['error', 'raw border-radius: use --radius-xs|sm|md|lg|xl|pill|round'],
  'font-size': ['error', 'raw font-size: use --fs-micro|xs|sm|md|lg|xl|2xl'],
  'font-weight': ['error', 'raw font-weight: use --fw-regular|medium|semibold|bold'],
  'font-shorthand': ['error', 'font shorthand with a raw size/weight/line-height or without a family: use font: var(--type-*)'],
  'shadow': ['error', 'raw colour inside box-shadow/text-shadow/drop-shadow: use --shadow-pop|modal|rail or token colours'],
  'motion': ['error', 'raw transition/animation duration: use --motion-* / --transition-control / --spin-duration / --pulse-duration'],
  'outline-none': ['error', 'outline none/0 without a visible replacement (border, box-shadow, outline) in the rule group: use the focus contract'],
  'token-deleted': ['error', 'use or definition of an old token name: the new name is in ui/src/styles/tokens.css; the old names are retired'],
  'var-undefined': ['error', 'var() of a name that is neither in the token file nor defined in the same file'],
  'inline-color': ['error', 'raw colour literal in a style or canvas paint assignment'],
  'inline-type': ['error', 'raw font size/weight or border radius in a TSX style attribute'],
  'allow-without-reason': ['error', 'ds-allow marker without a reason (at least 5 characters) or with an unknown rule'],
  'allow-unused': ['error', 'ds-allow marker did not match a finding'],
  'spacing': ['warn', 'raw gap/padding/margin px: use --space-*'],
  'z-index': ['warn', 'raw z-index: use a --z-* layer'],
  'opacity': ['warn', 'raw opacity: use --opacity-disabled or a colour role'],
  'line-height': ['warn', 'raw line-height: use --lh-*'],
  'letter-spacing': ['warn', 'raw letter-spacing: only --ls-caps on uppercase overlines'],
}

// old token names that the token source does not define (the retired alias file defined them; the names the old source
// used without ever defining them are listed too). A use or a definition of one is an error.
// A test of this script keeps every name here out of tokens.css.
const DELETED = new Set(`--cut-soft --fs-ui-xs --fs-mono-xs --fs-mono --fs-ui-sm --fs-ui --fs-body --fs-tc --fs-title-md --fs-title-lg
--fs-title-sm --fs-ui-lg --radius-clip --radius-chip --radius-button --radius-control --radius-card --radius-panel --radius-modal
--shadow-dropdown --receipt-pass --receipt-fail --receipt-pending --receipt-pass-bg --receipt-fail-bg --receipt-pending-bg --green-soft
--orange-soft --err-brand --ink-1 --line --cut-line --cut-border --line-1 --hairline-1 --surface-0 --bg-0 --surface-1 --cut-text
--cut-text-dim --cut-ok --cut-warn --cut-warning --cut-chip --cut-panel --cut-panel-2 --cut-accent --cut-accent-dim --cut-danger
--cut-error --danger --red --warn --ok --brand --panel-2 --text-primary --font-mono --warm --monitor-ink --ic-success --ic-warn
--ic-danger --ic-brand --bg-grad --clip-video --clip-audio --clip-text --clip-image --clip-fx`.split(/\s+/))

// ---------------------------------------------------------------- helpers
const toPosix = (p) => p.split(path.sep).join('/')
function walk(dir, out = []) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name)
    if (e.isDirectory()) { if (e.name !== 'node_modules' && !e.name.startsWith('.')) walk(p, out) } else out.push(p)
  }
  return out
}
function lineIndex(text) {
  const nl = [0]
  for (let i = 0; i < text.length; i++) if (text.charCodeAt(i) === 10) nl.push(i + 1)
  return (off) => { let lo = 0, hi = nl.length - 1; while (lo < hi) { const mid = (lo + hi + 1) >> 1; if (nl[mid] <= off) lo = mid; else hi = mid - 1 } return lo + 1 }
}

function collectMarker(markers, text, lineOf, start, end) {
  const body = text.slice(start + 2, end).replace(/\*\/$/, '').trim()
  if (!/^ds-allow\b/.test(body)) return
  const [, rule = '', reason = ''] = /^ds-allow\s*:\s*([\w-]+)(?:\s+([\s\S]*))?$/.exec(body) ?? []
  const standalone = !text.slice(text.lastIndexOf('\n', start - 1) + 1, start).trim().replace(/^\{$/, '')
  markers.push({ line: lineOf(start), endLine: lineOf(end), standalone, rule, reason: reason.trim() })
}

// ---------------------------------------------------------------- CSS parser (comments, strings, url(), nested rules)
// Returns { decls: [{prop,value,line,rule,selector,context}], markers: [{line,rule,reason}] }
function parseCss(text) {
  const lineOf = lineIndex(text)
  const decls = [], markers = []
  let ruleSeq = 0
  const n = text.length
  function skipWsAndComments(i) {
    for (;;) {
      while (i < n && /\s/.test(text[i])) i++
      if (text[i] === '/' && text[i + 1] === '*') {
        const end = text.indexOf('*/', i + 2)
        collectMarker(markers, text, lineOf, i, end < 0 ? n : end + 2)
        i = end < 0 ? n : end + 2
      } else break
    }
    return i
  }
  // read up to an unnested ';' '{' or '}' ; returns [text, endIndex, terminator]
  function readPrelude(i) {
    let depth = 0, out = ''
    while (i < n) {
      const c = text[i]
      if (c === '/' && text[i + 1] === '*') {
        const e = text.indexOf('*/', i + 2)
        const next = e < 0 ? n : e + 2
        collectMarker(markers, text, lineOf, i, next)
        i = next
        continue
      }
      if (c === '"' || c === "'") {
        let j = i + 1
        while (j < n && text[j] !== c) { if (text[j] === '\\') j++; j++ }
        out += text.slice(i, j + 1); i = j + 1; continue
      }
      if (c === '(') depth++
      else if (c === ')') depth = Math.max(0, depth - 1)
      else if (depth === 0 && (c === ';' || c === '{' || c === '}')) return [out, i, c]
      out += c; i++
    }
    return [out, i, '']
  }
  function parseList(i, ctx, selector, ruleId) {
    for (;;) {
      i = skipWsAndComments(i)
      if (i >= n) return i
      if (text[i] === '}') return i + 1
      const start = i
      const [pre, end, term] = readPrelude(i)
      const preTrim = pre.trim()
      if (term === '{') {
        const isAt = preTrim.startsWith('@')
        const atName = isAt ? /^@([\w-]+)/.exec(preTrim)?.[1] : null
        const rid = ++ruleSeq
        if (isAt) {
          i = parseList(end + 1, ctx.concat('@' + preTrim.replace(/\s+/g, ' ')), selector, ['font-face', 'page', 'property'].includes(atName) ? rid : ruleId)
        } else {
          i = parseList(end + 1, ctx, selector ? selector + ' ' + preTrim : preTrim, rid)
        }
      } else {
        // declaration or at-rule statement; a custom property value may run to ';' only
        const colon = preTrim.indexOf(':')
        if (preTrim && !preTrim.startsWith('@') && colon > 0) {
          const prop = preTrim.slice(0, colon).trim().toLowerCase()
          const value = preTrim.slice(colon + 1).trim().replace(/\s*!important\s*$/i, '')
          decls.push({ prop, value, line: lineOf(start), rule: ruleId, selector: (selector || '').replace(/\s+/g, ' '), context: ctx })
        }
        i = term === ';' ? end + 1 : end
        if (term === '}') return i + 1
        if (term === '') return i
      }
    }
  }
  parseList(0, [], '', 0)
  return { decls, markers }
}

// ---------------------------------------------------------------- value scanners
function maskValue(v) {
  // blank out string contents and url(...) contents so they never match
  let out = '', i = 0
  while (i < v.length) {
    const c = v[i]
    if (c === '"' || c === "'") {
      let j = i + 1
      while (j < v.length && v[j] !== c) { if (v[j] === '\\') j++; j++ }
      out += c + ' '.repeat(Math.max(0, j - i - 1)) + c; i = j + 1; continue
    }
    if (/^url\(/i.test(v.slice(i, i + 4))) {
      let depth = 0, j = i
      for (; j < v.length; j++) { if (v[j] === '(') depth++; else if (v[j] === ')') { depth--; if (depth === 0) break } }
      out += 'url(' + ' '.repeat(Math.max(0, j - i - 4)) + ')'; i = j + 1; continue
    }
    out += c; i++
  }
  return out
}
const NAMED = 'black white red green blue yellow orange purple pink gray grey silver maroon navy teal aqua fuchsia lime olive'.split(' ')
const NAMED_RE = new RegExp('(?<![\\w#-])(' + NAMED.join('|') + ')(?![\\w-])', 'gi')
function colourLiterals(value) {
  const v = maskValue(value)
  const found = []
  for (const m of v.matchAll(/#[0-9a-fA-F]{3,8}\b/g)) found.push(m[0])
  for (const m of v.matchAll(/\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(/gi)) found.push(m[0])
  const noVars = v.replace(/--[\w-]+/g, (s) => ' '.repeat(s.length))
  for (const m of noVars.matchAll(NAMED_RE)) found.push(m[0])
  return found
}
const stripVars = (v) => { // remove every var(...) span entirely (fallbacks included)
  let out = '', i = 0
  while (i < v.length) {
    if (v.startsWith('var(', i)) {
      let depth = 0, j = i + 3
      for (; j < v.length; j++) { if (v[j] === '(') depth++; else if (v[j] === ')') { depth--; if (depth === 0) break } }
      out += ' '; i = j + 1
    } else { out += v[i]; i++ }
  }
  return out
}
const LEN = /(?<![\w.#-])(-?\d*\.?\d+)(px|rem|em|%|vw|vh|vmax|vmin|pt)(?![\w.])/g
function nonZeroLengths(v) {
  const out = []
  for (const m of v.matchAll(LEN)) if (parseFloat(m[1]) !== 0) out.push({ n: parseFloat(m[1]), unit: m[2] })
  return out
}
const SHADOW_PROPS = new Set(['box-shadow', 'text-shadow'])
const RADIUS_PROPS = new Set(['border-radius', 'border-top-left-radius', 'border-top-right-radius', 'border-bottom-left-radius', 'border-bottom-right-radius'])
const SPACING = /^(gap|row-gap|column-gap|padding(-(top|right|bottom|left|inline|block)(-(start|end))?)?|margin(-(top|right|bottom|left|inline|block)(-(start|end))?)?)$/
const MOTION = new Set(['transition', 'transition-duration', 'transition-delay', 'animation', 'animation-duration', 'animation-delay'])
const rawWeight = /(?<![\w.-])(\d{1,4}(?:\.\d+)?|normal|bold|bolder|lighter)(?![\w-])/i
const withoutNames = (value) => value.replace(/--[\w-]+/g, ' ')

// ---------------------------------------------------------------- checks over one CSS file
function checkCss(rel, text, definedHere, globalDefined, localTsx) {
  const { decls, markers } = parseCss(text)
  const found = []
  const add = (rule, d, message) => found.push({ file: rel, line: d.line, rule, message, prop: d.prop, value: String(d.value).replace(/\s+/g, ' ').slice(0, 100) })
  // rule groups for the outline check
  const byRule = new Map()
  for (const d of decls) { if (!byRule.has(d.rule)) byRule.set(d.rule, []); byRule.get(d.rule).push(d) }
  const base = (sel) => sel.split(',').map((p) => p.replace(/:(focus-visible|focus-within|focus|hover|not\([^)]*\))/g, '').trim())
  for (const d of decls) {
    const { prop, value } = d
    const masked = maskValue(value)
    // custom property definitions: values are still checked for raw colours
    const isShadow = SHADOW_PROPS.has(prop) || (prop === 'filter' && /drop-shadow/.test(masked))
    const lits = colourLiterals(value)
    if (lits.length) add(isShadow ? 'shadow' : 'color', d, 'raw colour ' + lits.join(', '))
    // variables
    for (const m of masked.matchAll(/var\(\s*(--[\w-]+)/g)) {
      const name = m[1]
      if (DELETED.has(name)) add('token-deleted', d, 'deleted token ' + name)
      else if (!globalDefined.has(name) && !definedHere.has(name) && !localTsx.has(name)) add('var-undefined', d, 'undefined token ' + name)
    }
    if (prop.startsWith('--') && DELETED.has(prop)) add('token-deleted', d, 'definition of deleted token ' + prop)
    if (RADIUS_PROPS.has(prop) && nonZeroLengths(masked).length) add('radius', d, 'raw radius')
    if (prop === 'font-size') {
      if (/(?<![\w.#-])-?\d*\.?\d+(px|pt)\b/.test(masked) || (/\b(clamp|calc|min|max)\(/.test(masked) && !/var\(/.test(masked))) add('font-size', d, 'raw font size')
    }
    if (prop === 'font-weight' && rawWeight.test(withoutNames(masked))) add('font-weight', d, 'raw font weight')
    if (prop === 'font') {
      const t = withoutNames(masked)
      const mv = masked.trim()
      const inherits = /^(inherit|initial|unset)$/.test(mv)
      const sizeOnlyVar = /^var\(\s*--fs-[\w-]+\s*(,[^)]*)?\)$/.test(mv)
      const hasNewType = /^var\(\s*--type-[\w-]+\s*\)$/.test(mv)
      const rawNums = rawWeight.test(t) || nonZeroLengths(t).length > 0
      const usesFsVarAlone = /var\(\s*--fs-[\w-]+/.test(mv) && !/var\(\s*--(sans|mono|font)/.test(mv)
      if (!inherits && !hasNewType && (rawNums || sizeOnlyVar || usesFsVarAlone)) add('font-shorthand', d, sizeOnlyVar ? 'size-only font shorthand (invalid CSS)' : 'raw numbers in font shorthand')
    }
    if (MOTION.has(prop) && /(?<![\w.-])(\d*\.?\d+)(ms|s)\b/.test(masked.replace(/--[\w-]+/g, ' ')) && [...masked.replace(/--[\w-]+/g, ' ').matchAll(/(?<![\w.-])(\d*\.?\d+)(ms|s)\b/g)].some((m) => parseFloat(m[1]) !== 0)) add('motion', d, 'raw duration')
    // outline none
    if ((prop === 'outline' || prop === 'outline-style') && /\b(none|0(px)?)\b/i.test(masked)) {
      const sibs = byRule.get(d.rule) || []
      let ok = false
      for (const s of sibs) {
        if (s === d) continue
        if (s.prop === 'box-shadow' && s.value !== 'none') ok = true
        else if (['border-color', 'border', 'background', 'background-color'].includes(s.prop) && /:focus|:hover/.test(d.selector)) ok = true
      }
      if (!ok) {
        const bases = new Set(base(d.selector))
        for (const o of decls) {
          if (o === d || o.prop === 'outline-offset' || !/:focus/.test(o.selector)) continue
          if (!base(o.selector).some((b) => bases.has(b))) continue
          if (o.prop === 'box-shadow' && o.value !== 'none') { ok = true; break }
          if ((o.prop === 'border-color' || o.prop === 'border') && !/none/.test(o.value)) { ok = true; break }
          if (o.prop === 'outline' && !/\b(none|0)\b/.test(o.value)) { ok = true; break }
        }
      }
      if (!ok) add('outline-none', d, 'outline removed, no visible focus replacement found')
    }
    // warn rules (fallbacks ignored)
    const nv = stripVars(masked)
    if (SPACING.test(prop) && !/calc\(|min\(|max\(|clamp\(/.test(nv)) {
      const px = [...nv.matchAll(/(?<![\w.#-])(-?\d*\.?\d+)px\b/g)].map((m) => Math.abs(parseFloat(m[1])))
      if (px.some((x) => x !== 0 && x !== 1 && x <= 48)) add('spacing', d, 'raw spacing')
    }
    if (prop === 'z-index' && /^-?\d+$/.test(nv.trim()) && !['0', '-1'].includes(nv.trim())) add('z-index', d, 'raw z-index')
    if (prop === 'opacity' && /^\d*\.?\d+$/.test(nv.trim()) && !['0', '1', '1.0', '0.0'].includes(nv.trim())) add('opacity', d, 'raw opacity')
    if (prop === 'line-height' && /^(\d*\.?\d+(px)?)$/.test(nv.trim()) && nv.trim() !== '0') add('line-height', d, 'raw line-height')
    if (prop === 'letter-spacing' && /^-?\d*\.?\d+(em|px)$/.test(nv.trim()) && parseFloat(nv) !== 0) add('letter-spacing', d, 'raw letter-spacing')
  }
  return { found, markers, decls }
}

// ---------------------------------------------------------------- script and JSX styles
// Parse syntax rather than looking for style={{. Keep comparisons, ordinary strings and
// comments out of the paint scanner. Only follow local style objects, not arbitrary data.
const requireUi = createRequire(new URL('../../ui/package.json', import.meta.url))
function checkScript(rel, text) {
  const found = [], markers = []
  if (!/\b(?:style|CSSProperties|fillStyle|strokeStyle|shadowColor|ds-allow)\b/.test(text)) return { found, markers }
  const ts = requireUi('typescript')
  const source = ts.createSourceFile(rel, text, ts.ScriptTarget.Latest, true)
  const lineOf = lineIndex(text)
  const styleNames = new Set()
  const objects = new Set()
  const comments = new Set()
  const hasMarkers = text.includes('ds-allow')
  function note(start, end) {
    if (comments.has(start)) return
    comments.add(start)
    collectMarker(markers, text, lineOf, start, end)
  }
  function alternatives(node, consume) {
    if (!node) return
    if (ts.isConditionalExpression(node)) {
      alternatives(node.whenTrue, consume)
      alternatives(node.whenFalse, consume)
    } else if (ts.isBinaryExpression(node) && ['||', '??', '&&'].includes(node.operatorToken.getText(source))) {
      alternatives(node.left, consume)
      alternatives(node.right, consume)
    } else if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isSatisfiesExpression(node)) {
      alternatives(node.expression, consume)
    } else consume(node)
  }
  function checkValue(key, node) {
    alternatives(node, (value) => {
      let literal
      if (ts.isStringLiteralLike(value) || ts.isNumericLiteral(value)) literal = value.text
      else if (ts.isTemplateExpression(value)) literal = [value.head.text, ...value.templateSpans.map((part) => part.literal.text)].join(' ')
      else return
      const add = (rule, message) => found.push({ file: rel, line: lineOf(value.getStart(source)), rule, message, value: literal.slice(0, 100) })
      const colours = colourLiterals(literal)
      if (colours.length) add('inline-color', 'raw colour ' + colours.join(', ') + ' in ' + key)
      const prop = key.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase())
      const masked = withoutNames(maskValue(literal))
      if ((prop === 'font-weight' && rawWeight.test(masked)) ||
          ((prop === 'font-size' || RADIUS_PROPS.has(prop)) && (nonZeroLengths(masked).length || Number(masked)))) {
        add('inline-type', 'raw ' + key)
      }
    })
  }
  function checkStyle(node) {
    alternatives(node, (obj) => {
      if (ts.isIdentifier(obj)) styleNames.add(obj.text)
      if (!ts.isObjectLiteralExpression(obj) || objects.has(obj)) return
      objects.add(obj)
      for (const prop of obj.properties) {
        if (ts.isPropertyAssignment(prop)) checkValue(prop.name.text ?? prop.name.getText(source), prop.initializer)
        if (ts.isSpreadAssignment(prop)) checkStyle(prop.expression)
      }
    })
  }
  const variables = []
  function visit(node) {
    if (hasMarkers) {
      ts.forEachLeadingCommentRange(text, node.pos, note)
      ts.forEachTrailingCommentRange(text, node.end, note)
      // An empty JSX expression holds its comment just after the opening brace.
      if (ts.isJsxExpression(node) && !node.expression) {
        const start = node.getStart(source) + 1
        ts.forEachLeadingCommentRange(text, start, note)
        ts.forEachTrailingCommentRange(text, start, note)
      }
    }
    if (ts.isJsxAttribute(node) && node.name.text === 'style') checkStyle(node.initializer?.expression)
    if (ts.isVariableDeclaration(node) && node.initializer) variables.push(node)
    if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.EqualsToken) {
      const target = node.left
      const key = ts.isPropertyAccessExpression(target) ? target.name.text : ts.isElementAccessExpression(target) ? target.argumentExpression.text : null
      if (key && (['fillStyle', 'strokeStyle', 'shadowColor'].includes(key) || target.expression.name?.text === 'style')) checkValue(key, node.right)
    }
    if (ts.isCallExpression(node) && node.expression.name?.text === 'setProperty' && node.expression.expression.name?.text === 'style') {
      const [key, value] = node.arguments
      if (key?.text) checkValue(key.text, value)
    }
    ts.forEachChild(node, visit)
  }
  visit(source)
  for (const node of variables) {
    if (styleNames.has(node.name.text) || /\bCSSProperties\b/.test(node.type?.getText(source))) checkStyle(node.initializer)
  }
  return { found: found.sort((a, b) => a.line - b.line), markers }
}

// ---------------------------------------------------------------- run
const tokenText = fs.readFileSync(TOKENS, 'utf8')
const globalDefined = new Set([...tokenText.matchAll(/(--[\w-]+)\s*:/g)].map((m) => m[1]))
const allFiles = walk(ROOT)
const cssFiles = allFiles.filter((p) => p.endsWith('.css') && path.resolve(p) !== TOKENS)
const tsFiles = allFiles.filter((p) => /\.(tsx?|jsx?)$/.test(p))
const localTsx = new Set()
for (const p of tsFiles) for (const m of fs.readFileSync(p, 'utf8').matchAll(/['"](--[\w-]+)['"]\s*:/g)) localTsx.add(m[1])

let findings = []
let allowed = 0
function applyMarkers(rel, found, markers) {
  const out = [], pending = new Set()
  for (const mk of markers) {
    if (!Object.hasOwn(RULES, mk.rule) || mk.reason.length < 5) {
      out.push({ file: rel, line: mk.line, rule: 'allow-without-reason', message: 'ds-allow ' + mk.rule + ' needs a known rule and a reason', value: '' })
    } else pending.add(mk)
  }
  for (const f of found) {
    const mk = [...pending].find((k) => k.rule === f.rule &&
      (f.line === k.line || (k.standalone && f.line === k.endLine + 1)))
    if (mk) { pending.delete(mk); allowed++ }
    else out.push(f)
  }
  for (const mk of pending) out.push({ file: rel, line: mk.line, rule: 'allow-unused', message: 'no matching finding for ds-allow ' + mk.rule, value: mk.reason })
  return out
}
for (const p of cssFiles) {
  const rel = toPosix(path.relative(ROOT, p))
  const text = fs.readFileSync(p, 'utf8')
  const defs = new Set([...text.matchAll(/(^|[;{\s])(--[\w-]+)\s*:/g)].map((m) => m[2]))
  const r = checkCss(rel, text, defs, globalDefined, localTsx)
  findings.push(...applyMarkers(rel, r.found, r.markers))
}
for (const p of tsFiles) {
  const rel = toPosix(path.relative(ROOT, p))
  const r = checkScript(rel, fs.readFileSync(p, 'utf8'))
  findings.push(...applyMarkers(rel, r.found, r.markers))
}

// ---------------------------------------------------------------- report
const totals = {}
for (const f of findings) { totals[f.rule] = totals[f.rule] || { errors: 0, warns: 0 }; totals[f.rule][RULES[f.rule][0] === 'error' ? 'errors' : 'warns']++ }
const perFile = {}
for (const f of findings) { perFile[f.file] = perFile[f.file] || {}; perFile[f.file][f.rule] = (perFile[f.file][f.rule] || 0) + 1 }
const errors = findings.filter((f) => RULES[f.rule][0] === 'error')
const warns = findings.filter((f) => RULES[f.rule][0] === 'warn')

console.log(`check-design-tokens: root=${toPosix(ROOT)} tokens=${toPosix(TOKENS)} css=${cssFiles.length} ts/tsx=${tsFiles.length} allowed-by-marker=${allowed}`)
console.log('rule'.padEnd(22) + 'severity'.padEnd(10) + 'count')
for (const rule of Object.keys(RULES)) {
  const t = totals[rule]
  console.log(rule.padEnd(22) + RULES[rule][0].padEnd(10) + (t ? t.errors + t.warns : 0))
}
console.log(`TOTAL errors=${errors.length} warnings=${warns.length} files-with-errors=${new Set(errors.map((f) => f.file)).size}`)
if (VERBOSE) for (const f of findings) console.log(`${f.file}:${f.line}  ${RULES[f.rule][0]}  ${f.rule}  ${f.message}   ${f.value}`)

if (JSON_OUT) fs.writeFileSync(JSON_OUT, JSON.stringify({ root: ROOT, totals, findings }, null, 1) + '\n')

// baseline: {file: {rule: count}} of ERROR rules only
const errCounts = {}
for (const f of errors) { errCounts[f.file] = errCounts[f.file] || {}; errCounts[f.file][f.rule] = (errCounts[f.file][f.rule] || 0) + 1 }
if (WRITE_BASELINE) {
  const sorted = Object.fromEntries(Object.keys(errCounts).sort().map((k) => [k, Object.fromEntries(Object.entries(errCounts[k]).sort())]))
  fs.writeFileSync(WRITE_BASELINE, JSON.stringify(sorted, null, 1) + '\n')
  console.log('baseline written: ' + WRITE_BASELINE + ' (' + Object.keys(sorted).length + ' files, ' + errors.length + ' errors)')
  process.exit(0)
}
if (BASELINE) {
  if (!fs.existsSync(BASELINE)) { console.error('baseline file not found: ' + BASELINE); process.exit(2) }
  const base = JSON.parse(fs.readFileSync(BASELINE, 'utf8'))
  const worse = []
  let shrunk = 0
  for (const [file, rules] of Object.entries(errCounts)) {
    for (const [rule, count] of Object.entries(rules)) {
      const allowedCount = (base[file] && base[file][rule]) || 0
      if (count > allowedCount) worse.push(`${file}: ${rule} ${allowedCount} -> ${count}${base[file] ? '' : '  (file not in the baseline)'}`)
    }
  }
  for (const [file, rules] of Object.entries(base)) for (const [rule, count] of Object.entries(rules)) { const now = (errCounts[file] && errCounts[file][rule]) || 0; if (now < count) shrunk += count - now }
  if (shrunk) console.log(`ratchet: ${shrunk} fewer errors than the baseline: run --write-baseline to lock the improvement in`)
  if (worse.length) { console.error('RATCHET FAILED: these files got worse than the baseline:\n  ' + worse.join('\n  ')); process.exit(1) }
  console.log('ratchet OK: no file is worse than the baseline (' + errors.length + ' known errors remain)')
  process.exit(flag('--strict-warn') && warns.length ? 1 : 0)
}
if (errors.length) { console.error('FAILED: ' + errors.length + ' error(s) and no baseline given'); process.exit(1) }
process.exit(flag('--strict-warn') && warns.length ? 1 : 0)
