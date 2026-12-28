import {execFileSync} from 'node:child_process'
import {homedir} from 'node:os'
import {resolve} from 'node:path'
import {fileURLToPath} from 'node:url'

const root=resolve(import.meta.dirname,'../..')
const home=homedir()
const cargo=process.env.CARGO_HOME||resolve(home,'.cargo')
// Rust 的 panic 位置可能在 strip 后仍包含依赖源码的绝对路径。
// 使用 Cargo 的单元分隔符，避免带空格的用户目录被拆成多个参数。
const flags=process.env.CARGO_ENCODED_RUSTFLAGS?.split('\x1f')
  ?? process.env.RUSTFLAGS?.split(/\s+/).filter(Boolean) ?? []
flags.push('--remap-path-prefix='+home+'=/home',
  '--remap-path-prefix='+cargo+'=/cargo',
  '--remap-path-prefix='+root+'=/mycloud')

execFileSync(process.execPath,[fileURLToPath(import.meta.resolve('@tauri-apps/cli/tauri.js')),
  'build',...process.argv.slice(2)],{
  cwd:resolve(root,'desktop'),stdio:'inherit',
  env:{...process.env,CARGO_ENCODED_RUSTFLAGS:flags.join('\x1f')},
})
