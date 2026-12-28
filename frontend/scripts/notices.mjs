// Regenerate from the installed frontend and the locked Windows release graph.
// Text above the marker is reviewed by hand (SDK, fonts, embedded code, old assets).
import {execFileSync} from 'node:child_process'
import {readFileSync, readdirSync, writeFileSync} from 'node:fs'
import {dirname, resolve} from 'node:path'
import {build} from 'vite'

const frontend = resolve(import.meta.dirname, '..')
const root = dirname(frontend)
const file = resolve(root, 'THIRD_PARTY_NOTICES.md')
const marker = '<!-- 自动生成区：npm --prefix frontend run notices -->'
const read = path => readFileSync(path, 'utf8').replaceAll('\r\n', '\n')
const previous = read(file)
const [manual, generated, duplicate] = previous.split(marker)
if (generated === undefined || duplicate !== undefined) throw Error('声明文件应当只有一个自动生成区标记')

const groups = new Map()
function include(component, text) {
  const body = text.trim().replace(/[ \t]+$/gm, '')
  if (!body || body.includes('\uFFFD') || body.includes('~~~')) throw Error('请手动检查许可文本：' + component)
  if (!groups.has(body)) groups.set(body, [])
  groups.get(body).push(component)
}

// Some crates omit their monorepo's license files. Only accept an exact version
// covered by a separate, manually verified entry in the same document.
function collect(dir, name, version, license) {
  const label = name + ' ' + version
  if (!license) throw Error('缺少许可元数据：' + label)
  let files = readdirSync(dir).filter(f => /^(?:licen[cs]e|unlicense|copying|copyright|notice)(?:$|[._-])/i.test(f)).sort()
  if (!files.length) {
    if (!manual.includes(label)) throw Error('没有随包提供许可文本，请先核对上游并补入人工区：' + label)
    return
  }
  // Select MIT for alternatives, never discard a conjunctive requirement.
  if (!license.includes('AND') && files.some(f => /licen[cs]e[-_.]mit\b/i.test(f))) {
    files = files.filter(f => !/apache|zlib|^unlicense$/i.test(f))
  }
  const texts = files.map(f => read(resolve(dir, f)).trim())
  if (texts.every(text => text.length < 100)) throw Error('许可正文不完整：' + label)
  include(label + '  [' + license + ']', texts.join('\n\n'))
}

const lock = JSON.parse(read(resolve(frontend, 'package-lock.json'))).packages
const {output} = await build({
  configFile: resolve(frontend, 'vite.config.ts'), configLoader: 'runner',
  root: resolve(frontend, 'desktop'), logLevel: 'silent', build: {write: false},
})
const dependencies = new Set()
for (const chunk of output) {
  if (chunk.type !== 'chunk') continue
  for (const [id, mod] of Object.entries(chunk.modules)) {
    if (!mod.renderedLength) continue
    const path = id.replaceAll('\\', '/')
    const start = path.indexOf('node_modules/')
    if (start < 0) continue
    const key = path.slice(start).match(/^node_modules\/(?:.+?\/node_modules\/)*(?:@[^/]+\/)?[^/]+/)[0]
    if (!lock[key]) throw Error('未锁定的前端依赖：' + key)
    dependencies.add(key)
  }
}
if (!dependencies.size) throw Error('未找到前端构建依赖')
for (const key of [...dependencies].sort()) {
  const dir = resolve(frontend, key)
  const pkg = JSON.parse(read(resolve(dir, 'package.json')))
  if (pkg.version !== lock[key].version) throw Error('依赖与锁文件不符，请运行 npm ci：' + key)
  collect(dir, pkg.name, pkg.version, pkg.license)
}

const target = 'x86_64-pc-windows-msvc'
function cargo(...args) {
  return execFileSync('cargo', [...args, '--locked', '--features', 'custom-protocol'], {
    cwd: resolve(root, 'desktop'), encoding: 'utf8', maxBuffer: 32 * 1024 * 1024,
  })
}
const meta = JSON.parse(cargo('metadata', '--format-version', '1', '--filter-platform', target))
// Exclude build dependencies and proc macros. Do not treat every package in
// Cargo.lock (including unrelated OS targets) as code shipped with the app.
const rows = cargo('tree', '--target', target, '--edges', 'normal,no-proc-macro',
  '--prefix', 'none', '--format', '{p}', '--no-dedupe').trim().split(/\r?\n/)
const labels = new Set(rows.slice(1).map(line => line.split(' (')[0]))
const crates = meta.packages.filter(p => labels.has(p.name + ' v' + p.version))
if (!labels.size || crates.length !== labels.size) throw Error('Cargo 依赖图与元数据不一致')
for (const pkg of crates) {
  const dir = dirname(pkg.manifest_path)
  collect(dir, pkg.name, pkg.version, pkg.license)
  if (pkg.name === 'regex-syntax') include('regex-syntax · Unicode', read(resolve(dir, 'src/unicode_tables/LICENSE-UNICODE')))
  if (pkg.name === 'tracing-core') include('tracing-core · spin', read(resolve(dir, 'src/spin/LICENSE')))
}

const sections = []
for (const [body, members] of groups) {
  const title = members[0].split('  [')[0] + (members.length > 1 ? ' 等 ' + members.length + ' 个组件' : '')
  sections.push('## ' + title + '\n\n~~~text\n' + members.join('\n') + '\n\n' + body + '\n~~~')
}
const next = manual + marker + '\n\n' + sections.join('\n\n') + '\n'
if (process.argv.includes('--write')) {
  writeFileSync(file, next)
} else if (previous !== next) {
  throw Error('第三方声明与当前构建不符。请核对许可变更，运行 npm --prefix frontend run notices 并复查差异。')
}
console.log('第三方声明：前端 ' + dependencies.size + ' 项，Windows Rust 普通依赖 ' + crates.length + ' 项。')
