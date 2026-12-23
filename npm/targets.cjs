'use strict';

const { release } = require('node:os');

const targets = Object.freeze({
  'win32-x64': Object.freeze({
    platform: 'win32',
    arch: 'x64',
    binary: 'jecode.exe',
    identity: 'windows-x86_64',
    windowsBuildMinimum: 17763,
  }),
  'linux-x64': Object.freeze({
    platform: 'linux',
    arch: 'x64',
    binary: 'jecode',
    identity: 'linux-x86_64',
    glibcMinimum: '2.28',
  }),
});

function targetFor(platform, arch) {
  const key = `${platform}-${arch}`;
  return Object.hasOwn(targets, key) ? { key, ...targets[key] } : null;
}

function glibcMeetsMinimum(version, minimum) {
  // Development builds report a third part, such as Fedora Rawhide's 2.40.9000.
  if (!/^\d+\.\d+(?:\.\d+)*$/.test(version)) return false;
  const [major, minor] = version.split('.').map(Number);
  const [requiredMajor, requiredMinor] = minimum.split('.').map(Number);
  return major > requiredMajor || (major === requiredMajor && minor >= requiredMinor);
}

function requireHost(runtime = process, osRelease = release) {
  const target = targetFor(runtime.platform, runtime.arch);
  if (!target) {
    throw new Error(
      `unsupported platform ${runtime.platform}-${runtime.arch}. ` +
      `Supported: ${Object.keys(targets).join(', ')}.`,
    );
  }
  if (target.platform === 'linux') {
    let glibc;
    try {
      glibc = runtime.report?.getReport()?.header?.glibcVersionRuntime;
    } catch {
      // An unreadable diagnostic report cannot establish libc compatibility.
    }
    if (typeof glibc !== 'string' || !glibcMeetsMinimum(glibc, target.glibcMinimum)) {
      const detail = glibc ? `glibc ${glibc} is too old or unrecognized` : 'unsupported Linux libc';
      throw new Error(`${detail}; requires glibc ${target.glibcMinimum} or newer.`);
    }
  } else {
    const build = Number(osRelease().split('.')[2]);
    if (!Number.isInteger(build) || build < target.windowsBuildMinimum) {
      throw new Error(`requires Windows build ${target.windowsBuildMinimum} or newer.`);
    }
  }
  return target;
}

module.exports = { targets, targetFor, requireHost };
