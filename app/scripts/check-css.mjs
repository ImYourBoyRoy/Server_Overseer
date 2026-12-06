#!/usr/bin/env node
// Keeps all styling in app/src/styles. Plain node, no dependencies beyond the svelte compiler the app already has.
//
//   FAIL (exit 1)
//     - a <style> block, or a style attribute / style: directive that is not a CSS custom property, in a .svelte file
//     - <style>, CSS rule text, or a static style attribute in a .ts or .rs file (or index.html)
//   WARN (exit 0; `--strict` makes them fail)
//     - a class used in markup that no stylesheet defines
//     - a class selector that no markup or string literal uses
//
// The dynamic-value pattern that is allowed everywhere: set a custom property from markup or code
// (`style:--pct={n}`, `el.style.setProperty('--pct', v)`) and let a stylesheet rule read it with var().
//
// Limits of the warnings (best effort, not a CSS parser): classes built from variables (`tone-{x}`) are matched by their
// prefix only; a class named in a comment or an unrelated string counts as used; selectors are read by regex, so a class
// that appears only inside :not()/:is() arguments still counts; classes added by third-party code are not known.

import { readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parse } from 'svelte/compiler'

const APP = join(dirname(fileURLToPath(import.meta.url)), '..')
const strict = process.argv.includes('--strict')
const fails = []
const warns = []

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    if (name === 'node_modules' || name === 'target' || name === 'dist' || name.startsWith('.')) continue
    const p = join(dir, name)
    if (statSync(p).isDirectory()) walk(p, out)
    else out.push(p)
  }
  return out
}
const rel = (p) => relative(APP, p)
const lineOf = (text, i) => text.slice(0, i).split('\n').length
const fail = (p, text, i, msg) => fails.push(`${rel(p)}:${lineOf(text, i)}  ${msg}`)

const srcFiles = walk(join(APP, 'src'))
const tauriFiles = walk(join(APP, 'src-tauri', 'src'))
const svelteFiles = srcFiles.filter((f) => f.endsWith('.svelte'))
const tsFiles = srcFiles.filter((f) => /\.ts$/.test(f) && !f.endsWith('.d.ts'))
const rsFiles = tauriFiles.filter((f) => f.endsWith('.rs'))
const cssFiles = srcFiles.filter((f) => f.endsWith('.css'))

// ---- 1. no styling outside the stylesheets ----
const PROPS = 'display|color|background(?:-[a-z]+)?|margin(?:-[a-z]+)?|padding(?:-[a-z]+)?|border(?:-[a-z-]+)?|font(?:-[a-z]+)?|width|height|min-width|max-width|min-height|max-height|position|top|left|right|bottom|flex(?:-[a-z]+)?|gap|grid(?:-[a-z-]+)?|overflow(?:-[xy])?|opacity|cursor|z-index|transform|transition|animation|box-shadow|text-[a-z]+|line-height|white-space|align-[a-z]+|justify-[a-z]+|visibility|outline|vertical-align|letter-spacing|list-style|pointer-events|user-select'
const RULE_TEXT = new RegExp(`\\{\\{?\\s*(?:${PROPS})\\s*:\\s*[^;{}'"\`]+;`, 'g')
const AT_RULE = /@(?:media|keyframes|container|font-face|import)\b[^;{]*\{/g
const STYLE_TAG = /<style[\s>]/g
const STATIC_STYLE_ATTR = /\bstyle\s*=\s*\\?["'](?!\s*(?:--[\w-]+\s*:[^;"']*;?\s*)+\\?["'])/g
const STYLE_API = /\.style\.(?:cssText|[a-z]+[A-Za-z]*)\s*=(?!=)|setAttribute\(\s*['"]style['"]|\.style\.setProperty\(\s*['"](?!--)/g

function scanCodeFile(p, text) {
  for (const [re, msg] of [
    [STYLE_TAG, 'a <style> tag in code: put the rule in app/src/styles'],
    [RULE_TEXT, 'CSS rule text in code: put the rule in app/src/styles'],
    [AT_RULE, 'a CSS at-rule in code: put it in app/src/styles'],
    [STATIC_STYLE_ATTR, 'a static style attribute: use a class, or a custom property read by a stylesheet rule'],
    [STYLE_API, 'inline style from code: set a custom property (el.style.setProperty(\'--x\', v)) and read it in a stylesheet'],
  ]) {
    re.lastIndex = 0
    for (const m of text.matchAll(re)) fail(p, text, m.index, msg)
  }
}
for (const p of [...tsFiles, ...rsFiles, join(APP, 'index.html')]) {
  try {
    scanCodeFile(p, readFileSync(p, 'utf8'))
  } catch (e) {
    if (e.code !== 'ENOENT') throw e
  }
}

// ---- 2. Svelte files: no <style>; inline style only as custom properties; collect the classes used ----
const usedStatic = new Map() // class -> first "file:line"
const usedPrefix = new Set() // "tone-" from class="tone-{x}"
const literalTokens = new Set() // every token inside any string literal in scripts and .ts files
const TOKEN = /[A-Za-z_][\w-]*/g
const addLiterals = (code) => {
  for (const m of code.matchAll(/(['"`])((?:\\.|(?!\1)[^\\])*)\1/g)) {
    for (const t of m[2].matchAll(TOKEN)) literalTokens.add(t[0])
    for (const t of m[2].matchAll(/([A-Za-z][\w-]*-)\$\{/g)) usedPrefix.add(t[1])
  }
}
function note(cls, p, text, at) {
  if (/^svelte-/.test(cls)) return
  if (!usedStatic.has(cls)) usedStatic.set(cls, `${rel(p)}:${lineOf(text, at)}`)
}

for (const p of svelteFiles) {
  const text = readFileSync(p, 'utf8')
  let ast
  try {
    ast = parse(text, { modern: true })
  } catch (e) {
    fails.push(`${rel(p)}  could not parse: ${e.message}`)
    continue
  }
  if (ast.css) fail(p, text, ast.css.start, 'a <style> block: move the rules to app/src/styles')
  if (ast.instance) addLiterals(text.slice(ast.instance.start, ast.instance.end))
  if (ast.module) addLiterals(text.slice(ast.module.start, ast.module.end))
  const visit = (n) => {
    if (!n || typeof n !== 'object') return
    if (Array.isArray(n)) return n.forEach(visit)
    if (n.type === 'RegularElement' || n.type === 'SvelteElement') {
      for (const a of n.attributes) {
        if (a.type === 'StyleDirective' && !a.name.startsWith('--')) fail(p, text, a.start, `style:${a.name} is inline styling: use a class, or style:--name read by a stylesheet rule`)
        if (a.type === 'ClassDirective') note(a.name, p, text, a.start)
        if (a.type !== 'Attribute') continue
        const parts = a.value === true ? [] : Array.isArray(a.value) ? a.value : [a.value]
        if (a.name === 'style') {
          const raw = text.slice(a.start, a.end)
          if (!/^style\s*=\s*"?(?:\s*--[\w-]+\s*:\s*(?:\{[^}]*\}|[^;"{}]*)\s*;?)+\s*"?$/.test(raw)) fail(p, text, a.start, 'a style attribute that is not only custom properties')
        }
        if (a.name !== 'class') continue
        parts.forEach((part, i) => {
          if (part.type === 'Text') {
            const next = parts[i + 1]
            const tail = part.data.match(/([A-Za-z][\w-]*-)$/)
            const prefix = next && next.type === 'ExpressionTag' && tail ? tail[1] : null
            if (prefix) usedPrefix.add(prefix)
            for (const t of part.data.matchAll(TOKEN)) if (t[0] !== prefix) note(t[0], p, text, part.start)
          } else if (part.type === 'ExpressionTag') {
            // a literal that is only compared (x === 'valid') is data, not a class
            const src = text.slice(part.expression.start, part.expression.end).replace(/(?:===|!==|==|!=)\s*(['"`])(?:\\.|(?!\1)[^\\])*\1/g, '')
            addLiterals(src)
            for (const m of src.matchAll(/(['"`])((?:\\.|(?!\1)[^\\])*)\1/g)) for (const t of m[2].matchAll(TOKEN)) note(t[0], p, text, part.start)
          }
        })
      }
    }
    for (const [k, v] of Object.entries(n)) if (!['expression', 'metadata', 'parent', 'declaration', 'context', 'id'].includes(k)) visit(v)
  }
  visit(ast.fragment)
}
for (const p of tsFiles.filter((f) => !/\.test\.ts$/.test(f))) addLiterals(readFileSync(p, 'utf8'))

// ---- 3. classes the stylesheets define ----
const defined = new Map() // class -> first "file:line"
for (const p of cssFiles) {
  const css = readFileSync(p, 'utf8').replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, ' '))
  let depth = 0
  let start = 0
  const keyframeDepths = []
  for (let i = 0; i < css.length; i++) {
    const ch = css[i]
    if (ch === '{') {
      const prelude = css.slice(start, i)
      if (/@(?:-\w+-)?keyframes/.test(prelude)) keyframeDepths.push(depth)
      const inFrames = keyframeDepths.length > 0 && depth > keyframeDepths[keyframeDepths.length - 1]
      if (!inFrames && !/^\s*@/.test(prelude)) {
        for (const m of prelude.matchAll(/\.(-?[A-Za-z_][\w-]*)/g)) if (!defined.has(m[1])) defined.set(m[1], `${rel(p)}:${lineOf(css, start + m.index)}`)
      }
      depth++
      start = i + 1
    } else if (ch === '}') {
      depth--
      if (keyframeDepths.length && depth === keyframeDepths[keyframeDepths.length - 1]) keyframeDepths.pop()
      start = i + 1
    } else if (ch === ';' && depth >= 0) {
      start = i + 1
    }
  }
}

const prefixed = (cls) => [...usedPrefix].some((pre) => cls.startsWith(pre))
for (const [cls, where] of usedStatic) if (!defined.has(cls)) warns.push(`${where}  class "${cls}" is used in markup but no stylesheet defines it`)
for (const [cls, where] of defined) {
  if (usedStatic.has(cls) || literalTokens.has(cls) || prefixed(cls)) continue
  warns.push(`${where}  selector ".${cls}" matches no class in markup or string literals`)
}

// ---- report ----
for (const f of fails) console.error(`FAIL ${f}`)
for (const w of warns) console.warn(`WARN ${w}`)
const summary = `check-css: ${svelteFiles.length} .svelte, ${tsFiles.length} .ts, ${rsFiles.length} .rs, ${cssFiles.length} .css files; ${defined.size} classes defined; ${fails.length} failure(s), ${warns.length} warning(s)`
console.log(summary)
process.exit(fails.length || (strict && warns.length) ? 1 : 0)
