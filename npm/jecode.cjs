#!/usr/bin/env node
'use strict';

const { spawn } = require('node:child_process');
const { existsSync } = require('node:fs');
const { constants } = require('node:os');
const path = require('node:path');
const { requireHost } = require('./targets.cjs');

function signalExitCode(signal) {
  const number = constants.signals[signal];
  return Number.isInteger(number) ? 128 + number : 1;
}

function launch({
  runtime = process,
  osRelease,
  packageRoot = path.resolve(__dirname, '..'),
  spawnChild = spawn,
  binaryExists = existsSync,
} = {}) {
  let target;
  try {
    target = requireHost(runtime, osRelease);
  } catch (error) {
    runtime.stderr.write(`jecode: ${error.message}\n`);
    runtime.exitCode = 1;
    return null;
  }

  const executable = path.join(packageRoot, 'native', target.key, target.binary);
  if (!binaryExists(executable)) {
    runtime.stderr.write(
      `jecode: missing native executable for ${target.key}. ` +
      'Reinstall the npm package and check its contents.\n',
    );
    runtime.exitCode = 1;
    return null;
  }

  let child;
  try {
    // The executable's own update and uninstall run npm beside this Node.js,
    // so a version manager's global npm cannot redirect them.
    child = spawnChild(executable, runtime.argv.slice(2), {
      stdio: 'inherit',
      shell: false,
      env: { ...(runtime.env ?? process.env), JECODE_LAUNCHER_NODE: runtime.execPath ?? process.execPath },
    });
  } catch (error) {
    runtime.stderr.write(`jecode: could not start ${target.key}: ${error.message}\n`);
    runtime.exitCode = 1;
    return null;
  }

  let spawnError = false;
  const onInterrupt = () => {
    // The terminal sends Ctrl+C to the foreground group. The child already
    // receives it; forwarding here could interrupt it twice or kill it on Windows.
  };
  const onTerminate = () => child.kill('SIGTERM');
  const onHangup = () => child.kill('SIGHUP');
  runtime.on('SIGINT', onInterrupt);
  runtime.on('SIGTERM', onTerminate);
  if (runtime.platform !== 'win32') runtime.on('SIGHUP', onHangup);

  child.on('error', (error) => {
    spawnError = true;
    runtime.stderr.write(`jecode: could not start ${target.key}: ${error.message}\n`);
    runtime.exitCode = 1;
  });
  child.on('close', (code, signal) => {
    runtime.removeListener('SIGINT', onInterrupt);
    runtime.removeListener('SIGTERM', onTerminate);
    if (runtime.platform !== 'win32') runtime.removeListener('SIGHUP', onHangup);
    if (!spawnError) runtime.exitCode = signal ? signalExitCode(signal) : (code ?? 1);
  });
  return child;
}

if (require.main === module) launch();

module.exports = { launch, signalExitCode };
