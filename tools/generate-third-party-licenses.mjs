#!/usr/bin/env node
// YestPlay 第三方授權表生成器（自家工具，移除 GPL 準備）。
//
// 用途：由現行依賴重新生成 THIRD_PARTY_LICENSES.md，取代與 Cargo.lock
// 脫節的舊表。Rust 一側讀 `cargo metadata`（只跟 Windows normal 依賴，
// 排除 build/dev 與 workspace 成員）；npm 一側讀 ui/package-lock.json
// 的非 dev 包。授權全文取自各包自帶的 LICENSE/COPYING/NOTICE 檔；
// 無授權檔但 SPDX 已知者，套用 tools/license-texts/ 內的標準文字。
//
// Fail-closed：出現 GPL/AGPL/LGPL、缺授權欄位、或無全文可對應時，
// 列名並以非零碼退出，絕不靜默漏報。
//
// 用法（repo 根目錄）：
//   node tools/generate-third-party-licenses.mjs --check   只報告差異，不寫檔
//   node tools/generate-third-party-licenses.mjs --write   寫入 THIRD_PARTY_LICENSES.md
// 測試用選項：--metadata <file> --npm-lock <file> --node-modules <dir> --out <file>

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(name);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
};
const write = args.includes('--write');
const outPath = resolve(opt('--out', join(root, 'THIRD_PARTY_LICENSES.md')));
const npmLockPath = resolve(opt('--npm-lock', join(root, 'ui', 'package-lock.json')));
const nodeModules = resolve(opt('--node-modules', join(root, 'ui', 'node_modules')));
const metadataPath = opt('--metadata', null);

const errors = [];
const COPYLEFT = /\b(?:A?GPL|LGPL)(?:-\d|\b)/i;

function licenceFilesIn(dir) {
  if (!dir || !existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((name) => /^(?:LICENSE|LICENCE|COPYING|NOTICE)(?:[-._].*)?$/i.test(name))
    .sort()
    .map((name) => join(dir, name));
}

function readTexts(files) {
  return files.map((file) => readFileSync(file, 'utf8').replace(/\r\n/g, '\n').trimEnd());
}

function vendoredText(spdx) {
  // 只對單一 SPDX 識別字套用標準文字；複合表達式必須有包自帶全文。
  if (!/^[A-Za-z0-9.+-]+$/.test(spdx)) return null;
  const file = join(root, 'tools', 'license-texts', `${spdx}.txt`);
  return existsSync(file) ? readFileSync(file, 'utf8').replace(/\r\n/g, '\n').trimEnd() : null;
}

function collectRust() {
  let metadata;
  if (metadataPath) {
    metadata = JSON.parse(readFileSync(resolve(metadataPath), 'utf8'));
  } else {
    const json = execFileSync(
      'cargo',
      ['metadata', '--format-version', '1', '--locked', '--filter-platform', 'x86_64-pc-windows-msvc'],
      { cwd: root, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024 },
    );
    metadata = JSON.parse(json);
  }
  const workspace = new Set(metadata.workspace_members ?? []);
  const nodes = new Map((metadata.resolve?.nodes ?? []).map((n) => [n.id, n]));
  const byId = new Map((metadata.packages ?? []).map((p) => [p.id, p]));

  // 由 workspace 成員出發，只沿 normal 依賴（kind 為 null）走 resolve 圖。
  const seen = new Set(workspace);
  const queue = [...workspace];
  while (queue.length) {
    const node = nodes.get(queue.shift());
    for (const dep of node?.deps ?? []) {
      const kinds = dep.dep_kinds ?? [];
      const normal = kinds.length === 0 || kinds.some((k) => k.kind === null);
      if (normal && !seen.has(dep.pkg)) {
        seen.add(dep.pkg);
        queue.push(dep.pkg);
      }
    }
  }

  const entries = [];
  for (const id of seen) {
    if (workspace.has(id)) continue;
    const pkg = byId.get(id);
    if (!pkg) {
      errors.push(`cargo metadata 缺少 package ${id}`);
      continue;
    }
    const dir = pkg.manifest_path ? dirname(pkg.manifest_path) : null;
    const files = licenceFilesIn(dir);
    if (pkg.license_file && dir) {
      const declared = join(dir, pkg.license_file);
      if (existsSync(declared) && !files.includes(declared)) files.push(declared);
    }
    entries.push({
      name: pkg.name,
      version: pkg.version,
      licence: pkg.license ?? '',
      kind: 'Rust crate',
      texts: readTexts(files),
    });
  }
  return entries;
}

function collectNpm() {
  if (!existsSync(npmLockPath)) {
    errors.push(`找不到 npm lock：${npmLockPath}`);
    return [];
  }
  const lock = JSON.parse(readFileSync(npmLockPath, 'utf8'));
  const entries = [];
  for (const [path, info] of Object.entries(lock.packages ?? {})) {
    if (!path || info.dev) continue;
    const marker = 'node_modules/';
    const name = path.slice(path.lastIndexOf(marker) + marker.length);
    entries.push({
      name,
      version: info.version ?? '',
      licence: info.license ?? '',
      kind: 'npm package',
      texts: readTexts(licenceFilesIn(join(nodeModules, name))),
    });
  }
  return entries;
}

const entries = [...collectRust(), ...collectNpm()].sort(
  (a, b) =>
    a.name.localeCompare(b.name) ||
    a.version.localeCompare(b.version) ||
    a.kind.localeCompare(b.kind),
);

const noFile = [];
const textOwners = new Map(); // hash -> { text, usedBy: [] }
for (const entry of entries) {
  const label = `${entry.name} ${entry.version}`;
  if (!entry.licence) {
    errors.push(`${label}：缺授權欄位`);
    continue;
  }
  if (COPYLEFT.test(entry.licence)) {
    errors.push(`${label}：授權含 copyleft 字樣（${entry.licence}），須人工核實`);
    continue;
  }
  let texts = entry.texts;
  if (texts.length === 0) {
    const standard = vendoredText(entry.licence);
    if (standard) {
      texts = [standard];
      noFile.push(label);
    } else {
      errors.push(`${label}：無授權檔且無標準文字可對應（${entry.licence}）`);
      continue;
    }
  }
  for (const text of texts) {
    const hash = createHash('sha256').update(text).digest('hex');
    if (!textOwners.has(hash)) textOwners.set(hash, { text, usedBy: [] });
    textOwners.get(hash).usedBy.push(label);
  }
}

if (errors.length) {
  console.error('生成中止（fail-closed），以下條目須先處理：');
  for (const error of errors) console.error(`- ${error}`);
  process.exit(1);
}

const sections = [...textOwners.values()].sort((a, b) =>
  a.usedBy[0].localeCompare(b.usedBy[0]),
);
const lines = [
  '# Third-party licences',
  '',
  'YestPlay ships the libraries below: linked into the app, the game plugin and the map builder (Rust crates), or',
  'bundled into its pages (npm packages). Each is listed with its licence; the licence texts their packages carry follow,',
  'each printed once with the libraries it covers. Generated by tools/generate-third-party-licenses.mjs; do not edit by hand.',
  '',
  '| Library | Version | Licence | Kind |',
  '| --- | --- | --- | --- |',
  ...entries.map((e) => `| ${e.name} | ${e.version} | ${e.licence} | ${e.kind} |`),
  '',
];
if (noFile.length) {
  lines.push(
    `Packages that carry no licence file of their own (standard licence text applied below): ${noFile.sort().join(', ')}.`,
    '',
  );
}
lines.push('## Licence texts', '');
sections.forEach((section, index) => {
  const fence = section.text.includes('```') ? '````' : '```';
  lines.push(`### ${index + 1}. Used by ${section.usedBy.sort().join(', ')}`, '', fence, section.text, fence, '');
});
const output = lines.join('\n');

const rust = entries.filter((e) => e.kind === 'Rust crate').length;
const npm = entries.length - rust;
console.log(`條目：Rust ${rust}、npm ${npm}、合計 ${entries.length}；授權全文 ${sections.length} 節。`);

if (existsSync(outPath)) {
  const old = readFileSync(outPath, 'utf8');
  const oldRows = new Set(
    [...old.matchAll(/^\| ([^|]+) \| ([^|]+) \| [^|]+ \| (Rust crate|npm package) \|$/gm)].map(
      (m) => `${m[1].trim()} ${m[2].trim()} (${m[3]})`,
    ),
  );
  const newRows = new Set(entries.map((e) => `${e.name} ${e.version} (${e.kind})`));
  const removed = [...oldRows].filter((r) => !newRows.has(r)).sort();
  const added = [...newRows].filter((r) => !oldRows.has(r)).sort();
  console.log(`與現行表差異：移除 ${removed.length} 條、新增 ${added.length} 條。`);
  for (const row of removed) console.log(`- 移除 ${row}`);
  for (const row of added) console.log(`+ 新增 ${row}`);
}

if (write) {
  writeFileSync(outPath, output);
  console.log(`已寫入 ${outPath}，請檢視 git diff 後再提交。`);
} else {
  console.log('--check 模式：未寫檔。確認差異後以 --write 生成。');
}
