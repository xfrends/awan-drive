#!/usr/bin/env node
/**
 * Download the pinned rclone release for a Rust target triple into
 * src-tauri/binaries/rclone/rclone[.exe]. That folder is bundled as an app resource
 * (tauri.conf.json -> bundle.resources), so rclone is installed inside the app's own folder and
 * never on the PATH, where it would collide with an rclone the user installed.
 *
 *   node scripts/fetch-rclone.mjs                  # the machine's own target
 *   node scripts/fetch-rclone.mjs <target-triple>  # e.g. x86_64-pc-windows-msvc
 *
 * The archive must match the SHA-256 pinned below. To update rclone: change VERSION and copy the
 * new hashes from https://downloads.rclone.org/v<version>/SHA256SUMS.
 */
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const VERSION = '1.76.0';
const TARGETS = {
  'x86_64-unknown-linux-gnu': { name: 'linux-amd64', sha256: 'b00f00b3266c3764413afe599d3ec316f6f43b3e0ea8a0bc1d186d2133e46df7' },
  'aarch64-unknown-linux-gnu': { name: 'linux-arm64', sha256: 'ee169016675e23a69d77240565133ff7dbc9b33d16fa8f7053d4af39f1eaeb78' },
  'x86_64-pc-windows-msvc': { name: 'windows-amd64', sha256: '8b4fd2737ade4e70c057ef4a49deb7cffe94b0fb9d7587c189d149823f21a1dc' },
  'aarch64-pc-windows-msvc': { name: 'windows-arm64', sha256: 'c406c8a69a5a408e50624aa990fbb0a6266b3a4e83782a94de3cb96f50f86f10' },
};

function hostTarget() {
  const arch = { x64: 'x86_64', arm64: 'aarch64' }[process.arch];
  const os = { linux: 'unknown-linux-gnu', win32: 'pc-windows-msvc' }[process.platform];
  return arch && os ? `${arch}-${os}` : null;
}

const target = process.argv[2] ?? hostTarget();
const spec = target && TARGETS[target];
if (!spec) {
  console.error(`Unsupported target "${target}". Supported: ${Object.keys(TARGETS).join(', ')}`);
  process.exit(1);
}

const exe = target.includes('windows') ? '.exe' : '';
const outDir = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src-tauri', 'binaries');
const binDir = path.join(outDir, 'rclone');
const outFile = path.join(binDir, `rclone${exe}`);
// Kept outside the bundled folder; records which version and target the binary is.
const stamp = path.join(outDir, 'rclone.stamp');
const wanted = `${VERSION} ${target}`;
if (existsSync(outFile) && existsSync(stamp) && readFileSync(stamp, 'utf8').trim() === wanted) {
  console.log(`rclone v${VERSION} for ${target} is already in place.`);
  process.exit(0);
}

const archive = `rclone-v${VERSION}-${spec.name}`;
const url = `https://downloads.rclone.org/v${VERSION}/${archive}.zip`;
console.log(`Downloading ${url}`);
const res = await fetch(url);
if (!res.ok) {
  console.error(`Download failed: HTTP ${res.status}`);
  process.exit(1);
}
const zip = Buffer.from(await res.arrayBuffer());
const sha256 = createHash('sha256').update(zip).digest('hex');
if (sha256 !== spec.sha256) {
  console.error(`Checksum mismatch for ${archive}.zip\n  expected ${spec.sha256}\n  got      ${sha256}`);
  process.exit(1);
}

const work = mkdtempSync(path.join(tmpdir(), 'awan-rclone-'));
try {
  const zipFile = path.join(work, 'rclone.zip');
  writeFileSync(zipFile, zip);
  // Windows ships bsdtar, which reads zip archives; Linux has unzip.
  if (process.platform === 'win32') execFileSync('tar', ['-xf', zipFile, '-C', work]);
  else execFileSync('unzip', ['-q', zipFile, '-d', work]);
  // One target at a time: the folder is bundled whole.
  rmSync(binDir, { recursive: true, force: true });
  mkdirSync(binDir, { recursive: true });
  copyFileSync(path.join(work, archive, `rclone${exe}`), outFile);
  if (!exe) chmodSync(outFile, 0o755);
  writeFileSync(stamp, wanted + '\n');
  console.log(`Saved ${path.relative(process.cwd(), outFile)} (checksum verified).`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
