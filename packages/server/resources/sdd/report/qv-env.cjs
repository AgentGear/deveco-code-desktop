/*
 * Copyright (c) 2026 Huawei Device Co., Ltd.
 * SPDX-License-Identifier: MIT
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice
 * and this permission notice shall be included in all copies or substantial
 * portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */

// Goal 报告入口和生成器共用的运行目录、文件名与命令执行函数。

'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { createHash, verify } = require('node:crypto');

/** 同步执行命令，返回 {code, stdout, stderr}。 */
function run(cmd, args, opts = {}) {
  const base = {
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    timeout: opts.timeoutMs,
    cwd: opts.cwd,
    env: opts.env,
    input: opts.input,
    windowsHide: true,
  };
  let r = spawnSync(cmd, args, base);
  // npm's Windows .cmd shim needs a shell. Use the existing launcher to
  // escape arguments, and only retry when the process did not start.
  if (
    r.error &&
    (r.error.code === 'ENOENT' || r.error.code === 'EINVAL') &&
    process.platform === 'win32' &&
    !opts.noShellFallback
  ) {
    r = require('cross-spawn').sync(cmd, args, base);
  }
  return {
    code: r.status,
    stdout: (r.stdout || '').toString(),
    stderr: (r.stderr || '').toString(),
    error: r.error ? r.error.message : undefined,
  };
}

/** 运行目录（.deveco-cli/runs/<runId>/）。无 runId（手动直跑）返回 null。 */
function runDir(projectRoot, runId) {
  if (!runId) { return null; }
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,119}$/.test(runId) || runId.endsWith('.') ||
      /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/i.test(runId)) {
    throw new Error(`无效的 --run-id：${runId}`);
  }
  return path.join(projectRoot, '.deveco-cli', 'runs', runId);
}

function devecoDataDir() {
  if (process.env.DEVECO_RUNTIME_MODE?.trim() === 'deveco-studio') {
    const storage = process.env.DEVECO_STORAGE_ROOT?.trim();
    if (!storage || !path.isAbsolute(storage)) throw new Error('DEVECO_STORAGE_ROOT must be an absolute path in deveco-studio mode.');
    return path.join(storage, 'data');
  }
  const override = process.env.XDG_DATA_HOME?.trim();
  return path.join(override ? path.resolve(override) : path.join(os.homedir(), '.local', 'share'), 'deveco');
}

function uiProgressLocation(projectRoot, runId, state) {
  const localDir = runDir(projectRoot, runId);
  const projectKey = createHash('sha256').update(fs.realpathSync(projectRoot)).digest('hex');
  const hostFile = path.join(devecoDataDir(), 'goal-ui-records', projectKey, `${runId}.json`);
  const signerDirectory = path.join(path.dirname(hostFile), `${runId}.signers`);
  if (state?.uiProgressStorage === 'host-signed' || state?.uiSource === 'mcp' || fs.existsSync(signerDirectory)) {
    return { file: hostFile, signerDirectory };
  }
  return { file: path.join(localDir, 'ui-progress.json') };
}

function uiReceiptPayload(location, storyId, entry) {
  return Buffer.from(JSON.stringify([
    path.basename(path.dirname(location.file)), path.basename(location.file), storyId,
    entry.attempt, entry.call, entry.success, entry.failType, entry.id, entry.reason, entry.at, entry.outcome, entry.artifacts,
  ]));
}

function validUiReceipt(location, storyId, entry) {
  const proof = entry.proof;
  if (typeof proof?.key !== 'string' || !/^[a-f0-9]{64}$/.test(proof.key) || typeof proof.signature !== 'string' || proof.signature.length !== 88) return false;
  try {
    const der = fs.readFileSync(path.join(location.signerDirectory, `${proof.key}.pub`));
    if (createHash('sha256').update(der).digest('hex') !== proof.key) return false;
    return verify(null, uiReceiptPayload(location, storyId, entry), { key: der, format: 'der', type: 'spki' }, Buffer.from(proof.signature, 'base64'));
  } catch {
    return false;
  }
}

function trustedUiHistory(location, storyId, history) {
  const entries = Array.isArray(history) ? history.filter((entry) => entry && typeof entry === 'object') : [];
  return location.signerDirectory ? entries.filter((entry) => validUiReceipt(location, storyId, entry)) : entries;
}

function latestUiEntry(history) {
  return [...history].sort((a, b) => a.attempt - b.attempt || a.call - b.call).at(-1) || null;
}

/** 将场景名转换为 UX 详情页文件名的一部分。 */
function safeDirName(s) {
  return String(s || '').trim().replace(/[^\w.-]+/g, '-').replace(/^-+|-+$/g, '') || 'story';
}

/** Goal story 产物目录：普通 ID 与 qv 一致，异常或冲突 ID 使用短哈希防碰撞。 */
function artifactDirName(s) {
  const original = String(s || '').trim();
  let base = original
    .replace(/[^\w.-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .replace(/\.+$/g, '')
    .slice(0, 48)
    .replace(/\.+$/g, '');
  const reserved = !base || base === '.' || base === '..' || /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\..*)?$/i.test(base);
  if (reserved) base = 'story';
  if (!reserved && original === base) return base;
  const hash = createHash('sha256').update(original).digest('hex').slice(0, 8);
  return `${base}-${hash}`;
}

module.exports = {
  run,
  runDir,
  devecoDataDir,
  uiProgressLocation,
  uiReceiptPayload,
  validUiReceipt,
  trustedUiHistory,
  latestUiEntry,
  safeDirName,
  artifactDirName,
};
