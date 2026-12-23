import {execFileSync, spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import {createRequire} from 'node:module';
import {fileURLToPath} from 'node:url';

export const root = fileURLToPath(new URL('../../', import.meta.url));
export const packageName = '@giovannijecha/jecode';
export const {targets, requireHost} = createRequire(import.meta.url)('../../npm/targets.cjs');
export const host = `${process.platform}-${process.arch}`;

export function version() {
  const cargo = fs.readFileSync(path.join(root, 'Cargo.toml'), 'utf8');
  const section = cargo.match(/^\[package\]\s*\n([\s\S]*?)(?=^\[|$(?![\s\S]))/m)?.[1];
  const value = section?.match(/^version\s*=\s*"([^"]+)"\s*$/m)?.[1];
  if (!value || !/^\d+\.\d+\.\d+(?:-[\w.-]+)?$/.test(value)) {
    throw new Error('Cargo.toml must contain one supported package version.');
  }
  return value;
}

export function revision() {
  return execFileSync('git', ['rev-parse', 'HEAD'], {cwd: root, encoding: 'utf8'}).trim();
}

export function sourceClean() {
  return execFileSync('git', ['status', '--porcelain', '--untracked-files=normal'], {
    cwd: root, encoding: 'utf8',
  }).trim() === '';
}

export function digest(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

export function regularFile(file) {
  if (!fs.lstatSync(file).isFile()) throw new Error(`Expected a regular file: ${file}`);
  return fs.readFileSync(file);
}

export function exceeds(version, ceiling) {
  const left = version.split('.').map(Number), right = ceiling.split('.').map(Number);
  for (let i = 0; i < Math.max(left.length, right.length); i++) {
    if ((left[i] ?? 0) !== (right[i] ?? 0)) return (left[i] ?? 0) > (right[i] ?? 0);
  }
  return false;
}

// Use one successful Cargo invocation, not the layout of its build cache.
export function cargoOutDir(binary, messagesFile) {
  // Windows PowerShell 5.1 redirects native output as UTF-16LE with a BOM.
  const raw = fs.readFileSync(messagesFile);
  const text = raw[0] === 0xff && raw[1] === 0xfe ? raw.toString('utf16le') : raw.toString('utf8');
  const messages = text.replace(/^\uFEFF/, '').split(/\r?\n/)
    .filter(line => line.trimStart().startsWith('{')).map(line => JSON.parse(line));
  const finished = messages.filter(message => message.reason === 'build-finished');
  if (finished.length !== 1 || finished[0].success !== true) {
    throw new Error('Expected JSON messages from one successful Cargo build.');
  }
  const artifacts = messages.filter(message => message.reason === 'compiler-artifact' &&
    message.target?.name === 'jecode' && message.target.kind?.includes('bin') &&
    typeof message.executable === 'string' && path.isAbsolute(message.executable) &&
    path.relative(binary, message.executable) === '');
  if (artifacts.length !== 1 || !artifacts[0].package_id) {
    throw new Error(`Expected one Cargo artifact for ${binary}.`);
  }
  const outputs = messages.filter(message => message.reason === 'build-script-executed' &&
    message.package_id === artifacts[0].package_id);
  if (outputs.length !== 1 || typeof outputs[0].out_dir !== 'string' || !path.isAbsolute(outputs[0].out_dir)) {
    throw new Error(`Expected one Cargo build-script OUT_DIR for ${binary}.`);
  }
  return outputs[0].out_dir;
}

// Even in the selected OUT_DIR, audit only helpers whose exact bytes are embedded.
export function embeddedFiles(outDir, mainBytes, isNative) {
  const files = new Map();
  for (const helper of fs.readdirSync(outDir, {withFileTypes: true})) {
    if (!helper.isFile() || !helper.name.startsWith('jecode-')) continue;
    const file = path.join(outDir, helper.name), bytes = fs.readFileSync(file);
    if (isNative(bytes) && mainBytes.indexOf(bytes) >= 0) files.set(helper.name, file);
  }
  return files;
}

export function requireFiles(files, expected, platform) {
  for (const name of expected) {
    if (!files.has(name)) throw new Error(`Cannot audit embedded ${platform} helper ${name}; rebuild the release first.`);
  }
}

export function freshDirectory(directory) {
  const absolute = path.resolve(directory);
  fs.mkdirSync(path.dirname(absolute), {recursive: true});
  fs.mkdirSync(absolute);
  return absolute;
}

export function json(file, value) {
  fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`, {flag: 'wx'});
}

// Call the npm CLI directly on Windows, avoiding cmd.exe quoting and shims.
export function npmCommand(args) {
  const candidate = process.env.npm_execpath ||
    path.join(path.dirname(process.execPath), 'node_modules/npm/bin/npm-cli.js');
  if (fs.existsSync(candidate)) return [process.execPath, candidate, ...args];
  if (process.platform !== 'win32') return ['npm', ...args];
  throw new Error('Cannot find npm beside Node. Run this command through an npm-provided Node installation.');
}

export function command(executable, args, options = {}) {
  return new Promise((resolve, reject) => {
    const input = options.input ?? '';
    const child = spawn(executable, args, {
      cwd: root, windowsHide: true, ...options,
      stdio: [input.length ? 'pipe' : 'ignore', 'pipe', 'pipe'],
    });
    let stdout = '', stderr = '';
    let inputError;
    const timer = setTimeout(() => child.kill(), options.timeout ?? 120_000);
    child.stdout.setEncoding('utf8').on('data', chunk => { stdout += chunk; });
    child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
    child.on('error', error => { clearTimeout(timer); reject(error); });
    child.on('close', (status, signal) => {
      clearTimeout(timer);
      if (inputError) { reject(inputError); return; }
      resolve({status, signal, stdout, stderr});
    });
    // A child can close stdin before consuming a payload. Stop and reap it
    // before rejecting, instead of leaving an unhandled stream error.
    child.stdin?.on('error', error => { inputError = error; child.kill(); });
    child.stdin?.end(input);
  });
}

export async function npm(args, options = {}) {
  const [executable, ...forwarded] = npmCommand(args);
  const result = await command(executable, forwarded, {
    ...options,
    env: {...(options.env ?? process.env), npm_config_update_notifier: 'false'},
  });
  if (result.status !== 0) {
    throw new Error(`npm ${args[0]} failed (${result.status ?? result.signal}):\n${result.stderr}`);
  }
  return result;
}
