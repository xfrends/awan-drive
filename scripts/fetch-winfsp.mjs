#!/usr/bin/env node
/**
 * Download the pinned WinFsp installer to src-tauri/windows/winfsp.msi. The Windows installer
 * of Awan Drive carries it and installs it when WinFsp is missing (see windows/hooks.nsh).
 * Only needed when building for Windows.
 */
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const URL = 'https://github.com/winfsp/winfsp/releases/download/v2.2/winfsp-2.2.26323.msi';
const SHA256 = '36ce01f9eedbbe6842b7fb4bedc79d7d4f71983e8aceb6877b46a07b331c7e19';

const outDir = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src-tauri', 'windows');
const outFile = path.join(outDir, 'winfsp.msi');
const sha256 = (data) => createHash('sha256').update(data).digest('hex');

if (existsSync(outFile) && sha256(readFileSync(outFile)) === SHA256) {
  console.log('WinFsp installer is already in place.');
  process.exit(0);
}
console.log(`Downloading ${URL}`);
const res = await fetch(URL);
if (!res.ok) {
  console.error(`Download failed: HTTP ${res.status}`);
  process.exit(1);
}
const data = Buffer.from(await res.arrayBuffer());
if (sha256(data) !== SHA256) {
  console.error(`Checksum mismatch for the WinFsp installer\n  expected ${SHA256}\n  got      ${sha256(data)}`);
  process.exit(1);
}
mkdirSync(outDir, { recursive: true });
writeFileSync(outFile, data);
console.log('Saved src-tauri/windows/winfsp.msi (checksum verified).');
