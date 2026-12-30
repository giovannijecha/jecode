import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import {fileURLToPath} from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const scratch = path.join(root, '.tmp');
const windows = process.platform === 'win32';
const supported = (windows || process.platform === 'linux') && process.arch === 'x64';
const triple = windows ? 'x86_64-pc-windows-gnullvm' : 'x86_64-unknown-linux-gnu';
const binary = windows ? 'jecode.exe' : 'jecode';
const publicDocs = {
  'PUBLIC.md': '# Public guide\n\n[Details](usage/DETAILS.md)\n',
  'usage/DETAILS.md': '# Details\n\n[Public guide](../PUBLIC.md)\n',
};

function fixture(t) {
  fs.mkdirSync(scratch, {recursive: true});
  assert.equal(path.dirname(fs.realpathSync(scratch)), fs.realpathSync(root));
  const directory = fs.mkdtempSync(path.join(scratch, 'package-test-'));
  t.after(() => {
    assert.equal(path.dirname(fs.realpathSync(directory)), fs.realpathSync(scratch));
    fs.rmSync(directory, {recursive: true, force: true});
  });
  const bin = path.join(directory, 'bin');
  fs.mkdirSync(bin);
  if (windows) {
    fs.writeFileSync(path.join(bin, 'cargo.cmd'), '@echo %*\r\n');
    fs.writeFileSync(path.join(bin, 'rustc.cmd'), `@echo host: ${triple}\r\n`);
  } else {
    fs.writeFileSync(path.join(bin, 'cargo'), '#!/bin/sh\necho "$*"\n', {mode: 0o755});
    fs.writeFileSync(path.join(bin, 'rustc'), `#!/bin/sh\necho host: ${triple}\n`, {mode: 0o755});
  }
  const script = windows ? 'PACKAGE.ps1' : 'PACKAGE.sh';
  fs.copyFileSync(path.join(root, script), path.join(directory, script));
  for (const name of [windows ? 'INSTALL.ps1' : 'INSTALL.sh', 'LICENSE', 'README.md',
    'CHANGELOG.md', 'SECURITY.md', 'CONTRIBUTING.md', 'CODE_OF_CONDUCT.md']) {
    fs.writeFileSync(path.join(directory, name), `fixture ${name}\n`);
  }
  const docs = path.join(directory, 'docs');
  fs.mkdirSync(path.join(docs, 'usage'), {recursive: true});
  for (const [name, content] of Object.entries(publicDocs)) {
    fs.writeFileSync(path.join(docs, name), content);
  }
  for (const name of ['BENCHMARK_LOCAL_NOTE.md', 'CODEX_HARNESS_STUDY.md', 'HARNESS_NOTES.md', 'Harness_Draft.md',
    'AGENTS.md', 'CLAUDE.md']) {
    fs.writeFileSync(path.join(docs, name), `fixture ${name}\n`);
  }
  const manifest = path.join(directory, 'tools/package-docs.txt');
  fs.mkdirSync(path.dirname(manifest));
  fs.writeFileSync(manifest, `${Object.keys(publicDocs).join('\n')}\n`);
  const outside = path.join(directory, 'outside');
  fs.mkdirSync(outside);
  fs.writeFileSync(path.join(outside, 'LINKED.md'), 'fixture linked\n');
  fs.symlinkSync(outside, path.join(directory, 'docs/linked'), windows ? 'junction' : 'dir');
  const release = path.join(directory, 'target', triple, 'release');
  fs.mkdirSync(release, {recursive: true});
  fs.writeFileSync(path.join(release, binary), 'native release');
  const target = windows ? 'windows-x86_64' : 'linux-x86_64';
  return {directory, outside, bin, script, manifest, packageRoot: path.join(directory, `target/package/jecode-${target}`)};
}

function run({directory, outside, bin, script}, extra = [], targetDir = '') {
  const command = windows ? 'powershell.exe' : 'sh';
  const args = windows ? ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', path.join(directory, script)] :
    [path.join(directory, script)];
  // Windows names are case-insensitive, but Node de-duplicates object keys.
  const env = Object.fromEntries(Object.entries(process.env).map(
    ([name, value]) => [windows ? name.toUpperCase() : name, value]));
  env.CARGO_TARGET_DIR = targetDir;
  delete env.CARGO_BUILD_TARGET;
  env.PATH = `${bin}${path.delimiter}${env.PATH ?? ''}`;
  if (windows) {
    env.PSEXECUTIONPOLICYPREFERENCE = 'Restricted';
    // This child uses Windows PowerShell even when its parent uses pwsh.
    env.PSMODULEPATH = path.join(env.SYSTEMROOT, 'System32/WindowsPowerShell/v1.0/Modules');
  }
  return spawnSync(command, [...args, ...extra], {
    cwd: outside, encoding: 'utf8', timeout: 30_000,
    env,
  });
}

test('standalone packaging uses the requested native output, not a stale default build', {skip: !supported}, t => {
  const item = fixture(t);
  const targetDir = 'build with spaces';
  const root = path.join(item.directory, targetDir);
  fs.renameSync(path.join(item.directory, 'target'), root);
  fs.mkdirSync(path.join(root, 'release'));
  fs.writeFileSync(path.join(root, 'release', binary), 'stale build');
  const result = run(item, [], targetDir);
  assert.equal(result.status, 0, result.stderr || result.error?.message);
  assert.ok(result.stdout.includes(`--target ${triple}`), result.stdout);
  assert.ok(result.stdout.includes('--target-dir '), result.stdout);
  const packaged = path.join(root, 'package', path.basename(item.packageRoot), binary);
  assert.equal(fs.readFileSync(packaged, 'utf8'), 'native release');
});

test('standalone packaging copies the listed guides and refuses an existing destination', {skip: !supported}, t => {
  const item = fixture(t);
  const first = run(item);
  assert.equal(first.status, 0, first.stderr || first.error?.message);
  assert.ok(fs.existsSync(path.join(item.packageRoot, 'CODE_OF_CONDUCT.md')));
  const docs = path.join(item.packageRoot, 'docs');
  assert.deepEqual(fs.readdirSync(docs).sort(), ['PUBLIC.md', 'usage']);
  assert.deepEqual(fs.readdirSync(path.join(docs, 'usage')), ['DETAILS.md']);
  for (const [name, expected] of Object.entries(publicDocs)) {
    const file = path.join(docs, name);
    const content = fs.readFileSync(file, 'utf8');
    assert.equal(content, expected);
    for (const [, href] of content.matchAll(/\]\(([^)]+)\)/g)) {
      assert.ok(fs.statSync(path.resolve(path.dirname(file), href)).isFile(), `${name}: ${href}`);
    }
  }

  const stale = path.join(docs, 'STALE.md');
  fs.writeFileSync(stale, 'preserve existing package contents');
  const second = run(item);
  assert.notEqual(second.status, 0, 'packaging reused an existing destination');
  assert.match(`${second.stdout}\n${second.stderr}`, /package destination already exists/i);
  assert.equal(fs.readFileSync(stale, 'utf8'), 'preserve existing package contents');
});

test('standalone packaging rejects unavailable or linked documentation before creating a package', {skip: !supported}, t => {
  const item = fixture(t);
  const allowed = fs.readFileSync(item.manifest, 'utf8');
  for (const [entry, error] of [
    ['../outside/LINKED.md', /invalid package documentation path/i],
    ['MISSING.md', /missing package documentation file/i],
    ['linked/LINKED.md', /linked package documentation path/i],
  ]) {
    fs.writeFileSync(item.manifest, `${allowed}${entry}\n`);
    const result = run(item);
    assert.notEqual(result.status, 0, entry);
    assert.match(result.stderr, error);
    assert.ok(!fs.existsSync(item.packageRoot));
  }
});

test('standalone packaging refuses a non-x64 Rust toolchain before Cargo', {skip: !supported}, t => {
  const item = fixture(t);
  if (windows) {
    fs.writeFileSync(path.join(item.bin, 'rustc.cmd'), '@echo host: aarch64-pc-windows-msvc\r\n');
    fs.writeFileSync(path.join(item.bin, 'cargo.cmd'), '@echo invoked > cargo-ran\r\n');
  } else {
    fs.writeFileSync(path.join(item.bin, 'rustc'), '#!/bin/sh\necho host: aarch64-unknown-linux-gnu\n');
    fs.writeFileSync(path.join(item.bin, 'cargo'), '#!/bin/sh\n: > cargo-ran\n');
  }
  const result = run(item);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /Packaging requires native/);
  assert.ok(!fs.existsSync(path.join(item.directory, 'cargo-ran')));
  assert.ok(!fs.existsSync(path.join(item.directory, 'target/package')));
});

test('shell scripts reject unsupported hosts before building or installing', {skip: windows}, t => {
  const item = fixture(t);
  const installRoot = path.join(item.directory, 'installation');
  fs.copyFileSync(path.join(root, 'INSTALL.sh'), path.join(item.directory, 'INSTALL.sh'));
  fs.writeFileSync(path.join(item.directory, 'jecode'), '#!/bin/sh\n: > invoked\n', {mode: 0o755});
  for (const name of ['cargo', 'rustc']) {
    fs.writeFileSync(path.join(item.bin, name), '#!/bin/sh\n: > invoked\n');
  }
  for (const [system, arch] of [['Darwin', 'arm64'], ['Darwin', 'x86_64'], ['Linux', 'aarch64']]) {
    fs.writeFileSync(path.join(item.bin, 'uname'),
      `#!/bin/sh\ncase $1 in -s) echo ${system};; -m) echo ${arch};; esac\n`, {mode: 0o755});
    for (const result of [run(item), run({...item, script: 'INSTALL.sh'}, [installRoot])]) {
      assert.notEqual(result.status, 0);
      assert.match(result.stderr, /only Linux x86_64/);
    }
    for (const file of ['invoked', 'outside/invoked', 'target/package', 'installation']) {
      assert.ok(!fs.existsSync(path.join(item.directory, file)), file);
    }
  }
});

test('repository package-docs manifest lists only existing documentation files', () => {
  const manifest = path.join(root, 'tools/package-docs.txt');
  const entries = fs
    .readFileSync(manifest, 'utf8')
    .split(/\r?\n/)
    .map(line => line.trim())
    .filter(Boolean);
  assert.ok(entries.length > 0);
  const seen = new Set();
  for (const relative of entries) {
    assert.ok(!seen.has(relative), `duplicate manifest entry: ${relative}`);
    seen.add(relative);
    const full = path.join(root, 'docs', relative);
    assert.ok(fs.existsSync(full) && fs.statSync(full).isFile(), `missing package doc: ${relative}`);
  }
});
