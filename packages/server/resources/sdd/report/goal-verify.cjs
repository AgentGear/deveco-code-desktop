/*
 * Copyright (c) 2026 Huawei Device Co., Ltd.
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 * http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */
/* goal-verify.cjs — Goal Phase 5 的结构化证据与 quick-verify HTML 报告。 */

'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { randomUUID } = require('node:crypto');
const qv = require('./qv-env.cjs');
const qvReport = require('./qv-report.cjs');

const SCOPES = new Set(['build-only', 'build+ui', 'build+ui-simplified']);
const STATUSES = new Set(['PASS', 'FAIL', 'INCOMPLETE']);
const CLI_CHECK_STATUSES = new Set(['PASS', 'FAIL', 'SKIPPED']);

function readJson(file, fallback = null) {
  try { return JSON.parse(fs.readFileSync(file, 'utf8').replace(/^\uFEFF/, '')); } catch { return fallback; }
}

function writeFile(file, content) {
  const temporary = `${file}.${randomUUID()}.tmp`;
  try {
    fs.writeFileSync(temporary, content, 'utf8');
    fs.renameSync(temporary, file);
  } finally {
    fs.rmSync(temporary, { force: true });
  }
}

function writeJson(file, value) {
  writeFile(file, `${JSON.stringify(value, null, 2)}\n`);
}

function parseOptions(args) {
  const options = { notes: [], storyIds: [], missingUiResults: [] };
  for (let i = 0; i < args.length; i++) {
    const key = args[i];
    if (!key.startsWith('--') || i + 1 >= args.length) throw new Error(`无法识别的参数：${key}`);
    const value = args[++i];
    if (key === '--note') options.notes.push(value);
    else if (key === '--missing-ui-result') options.missingUiResults.push(value);
    else {
      options[key.slice(2).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = value;
      if (key === '--story-id') options.storyIds.push(value);
    }
  }
  return options;
}

function context(args, runIdRequired = true) {
  const projectRoot = path.resolve(args[0] || '.');
  const options = parseOptions(args.slice(1));
  if (runIdRequired && !options.runId) throw new Error('--run-id <id> 必填');
  const runId = options.runId ?? `goal-${Date.now()}-${randomUUID().slice(0, 8)}`;
  if (!runId) throw new Error('--run-id <id> 不能为空');
  return { projectRoot, options, runId, runDir: qv.runDir(projectRoot, runId) };
}

function statePath(runDir) { return path.join(runDir, 'state.json'); }
function goalStatusPath(runDir) { return path.join(runDir, 'goal-status.json'); }
function reportPath(projectRoot, runId) { return path.join(projectRoot, '.deveco-cli', 'reports', runId, qvReport.MAIN_REPORT_FILE); }

function requireRun(runDir, runId, writable = false) {
  const state = readJson(statePath(runDir));
  if (state?.runId !== runId || state.workflowId !== 'goal / quick-verify') {
    throw new Error(`未初始化 Goal 验证运行：${runDir}`);
  }
  if (writable && state.status !== 'running') throw new Error(`验证运行已结束：${runDir}`);
  return state;
}

function expectedUiStories(projectRoot, storyIds, featureDir) {
  const ids = [...new Set(storyIds.map((id) => id.trim()).filter(Boolean))];
  if (ids.length === 0) return [];
  const titles = new Map();
  if (featureDir) {
    const spec = path.resolve(projectRoot, featureDir, 'spec.md');
    if (fs.existsSync(spec)) {
      const markdown = fs.readFileSync(spec, 'utf8').replace(/<!--[\s\S]*?-->/g, '');
      const headings = /^\s*###[ \t]+(?:User Story|用户故事)[ \t]*(\d+)[ \t]*(?:[-–—:：][ \t]*(.*))?$/gim;
      for (const [, number, title] of markdown.matchAll(headings)) {
        const id = `US-${Number(number)}`;
        titles.set(id, title?.replace(/\s*\((?:Priority|优先级)\s*[:：].*\)\s*$/i, '').trim() || id);
      }
    }
  }
  return ids.map((id) => ({ id, story: titles.get(id) || id }));
}

function initRun(args) {
  const { projectRoot, options, runId, runDir } = context(args, false);
  const scope = options.scope || 'build-only';
  if (!SCOPES.has(scope)) throw new Error(`未知 Verification_Scope：${scope}`);
  const expectedStories = scope === 'build-only' ? [] : expectedUiStories(projectRoot, options.storyIds, options.feature);
  const startedAt = new Date().toISOString();
  const state = {
    runId, workflowId: 'goal / quick-verify', status: 'running', startedAt, finishedAt: '',
    ...(scope === 'build-only' ? {} : { uiProgressStorage: 'host-signed' }),
  };
  const progress = qv.uiProgressLocation(projectRoot, runId, state);
  if (progress.signerDirectory && fs.existsSync(progress.file)) throw new Error('宿主 MCP 验证记录已存在');
  fs.mkdirSync(path.dirname(runDir), { recursive: true });
  fs.mkdirSync(runDir);
  for (const dir of ['lint', 'steps', 'results']) fs.mkdirSync(path.join(runDir, dir));
  writeJson(path.join(runDir, 'ui-lane.json'), {
    lane: scope === 'build-only' ? 'skip' : 'visual',
    reasons: scope === 'build-only' ? ['Verification_Scope=build-only'] : [], scope,
    featureDir: options.feature || '', expectedStories, at: startedAt,
  });
  if (progress.signerDirectory) fs.mkdirSync(progress.signerDirectory, { recursive: true, mode: 0o700 });
  writeJson(progress.file, { startedAt, results: [] });
  writeJson(goalStatusPath(runDir), {
    status: 'INCOMPLETE', scope, featureDir: options.feature || '', cliChecks: {}, notes: ['验证尚未完成'],
  });
  writeJson(statePath(runDir), state);
  console.log(`GOAL_RUN_ID=${runId}`);
  console.log(`GOAL_RUN_DIR=${runDir}`);
  console.log(`GOAL_PROJECT_ROOT=${projectRoot}`);
  if (scope !== 'build-only') console.log(`GOAL_UI_STORIES=${JSON.stringify(expectedStories.map(({ id }) => id))}`);
  return 0;
}

function harnessLogRoots() {
  const roots = [];
  if (process.env.LOG_PATH) roots.push(path.resolve(process.env.LOG_PATH));
  roots.push(path.join(qv.devecoDataDir(), 'log', 'deveco-mcp', 'uiVerificationLog'));
  roots.push(path.join(os.tmpdir(), 'ui-verification'));
  return [...new Set(roots)];
}

function validVerifyId(verifyId) {
  return /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(String(verifyId || ''));
}

function findRecordDir(verifyId, logDirectory = '') {
  if (!validVerifyId(verifyId)) return '';
  const roots = logDirectory ? [path.resolve(logDirectory), ...harnessLogRoots()] : harnessLogRoots();
  for (const root of [...new Set(roots)]) {
    if (!fs.existsSync(root)) continue;
    for (const name of fs.readdirSync(root)) {
      if (!name.startsWith('sequence-log-')) continue;
      const dir = path.join(root, name);
      try {
        if (fs.statSync(dir).isDirectory() && fs.existsSync(path.join(dir, `${verifyId}.md`))) return dir;
      } catch { /* 目录可能被引擎并发清理 */ }
    }
  }
  return '';
}

function copyUiArtifacts(runDir, storyId, attempt, verifyId, call, logDirectory) {
  if (!validVerifyId(verifyId)) return '';
  const source = findRecordDir(verifyId, logDirectory);
  if (!source) return '';
  const relative = path.join('ui', qv.artifactDirName(storyId), `attempt-${attempt}-call-${call}`);
  const destination = path.join(runDir, relative);
  fs.rmSync(destination, { recursive: true, force: true });
  fs.mkdirSync(destination, { recursive: true });
  let copied = 0;
  for (const name of fs.readdirSync(source)) {
    const file = path.join(source, name);
    if (!fs.statSync(file).isFile()) continue;
    if (name === 'report.html' || name === 'history.md' || /^img\d+\./.test(name)) {
      fs.copyFileSync(file, path.join(destination, name));
      copied++;
    }
  }
  const sourceLayout = path.join(source, 'layout');
  if (fs.lstatSync(sourceLayout, { throwIfNoEntry: false })?.isDirectory()) {
    const destinationLayout = path.join(destination, 'layout');
    for (const file of fs.readdirSync(sourceLayout, { withFileTypes: true })) {
      if (!file.isFile() || !/^layout\d+\.(?:txt|jpe?g|png|webp)$/i.test(file.name)) continue;
      fs.mkdirSync(destinationLayout, { recursive: true });
      fs.copyFileSync(path.join(sourceLayout, file.name), path.join(destinationLayout, file.name));
      copied++;
    }
  }
  const deviceLog = path.join(source, `${verifyId}.md`);
  if (fs.existsSync(deviceLog)) {
    fs.copyFileSync(deviceLog, path.join(destination, 'verify.log'));
    copied++;
  }
  return copied > 0 ? relative : '';
}

function normalizeUiResult(result) {
  if (result instanceof Error) return { success: false, failType: 'execution_error', reason: 'UI 验证工具执行失败' };
  if (result && typeof result === 'object' && !Array.isArray(result)) return result;
  const raw = (typeof result === 'string' ? result : JSON.stringify(result)) || '';
  try {
    const value = JSON.parse(raw.replace(/^\uFEFF/, ''));
    return value && typeof value === 'object' && !Array.isArray(value)
      ? value
      : { success: false, failType: 'inconclusive', reason: 'verify_ui 未返回结构化结果' };
  } catch {
    return { success: false, failType: 'inconclusive', reason: 'verify_ui 未返回结构化结果' };
  }
}

function recordUiResult(input) {
  const { projectRoot, runId, storyId, attempt, logDirectory } = input;
  if (!storyId) throw new Error('storyId 必填');
  if (!Number.isInteger(attempt) || attempt < 1) throw new Error('attempt 必须是正整数');
  const runDir = qv.runDir(projectRoot, runId);
  const state = requireRun(runDir, runId, true);
  const lane = readJson(path.join(runDir, 'ui-lane.json'));
  if (lane?.lane === 'skip') throw new Error('本轮验证范围不包括 UI');
  const expected = lane?.expectedStories;
  if (expected?.length && !expected.some((story) => story.id === storyId)) {
    throw new Error(`用户故事不在本轮验证计划中：${storyId}`);
  }
  const parsed = normalizeUiResult(input.result);
  const success = parsed.success === true || parsed.failType === '';
  const failType = typeof parsed.failType === 'string' ? parsed.failType : parsed.failType === null && !success ? 'inconclusive' : '';
  const failed = !success && (parsed.failType === undefined ? parsed.success === false : failType === 'verification_failed');
  const location = qv.uiProgressLocation(projectRoot, runId, state);
  const progressPath = location.file;
  if (location.signerDirectory && typeof input.signUiReceipt !== 'function') throw new Error('MCP 验证记录需要工具签名');
  const progress = readJson(progressPath);
  if (!Array.isArray(progress?.results)) throw new Error(`UI 验证记录不可读：${progressPath}`);
  let story = progress.results.find((item) => item && item.id === storyId);
  if (!story) {
    story = { id: storyId, story: input.story || storyId, action: '', expected: '', status: 'pending', attempts: 0, history: [] };
    progress.results.push(story);
  }
  story.history = qv.trustedUiHistory(location, story.id, story.history);
  story.story = input.story || story.story;
  const call = story.history.reduce((max, entry) => Math.max(max, Number(entry.call) || 0), story.history.length) + 1;
  const entry = {
    attempt, success,
    reason: String(parsed.reason || parsed.failPart || ''),
    failType, id: String(parsed.id || ''), at: new Date().toISOString(),
    outcome: success ? 'passed' : failed ? 'failed' : 'incomplete', call, artifacts: '',
  };
  const resultBase = path.join(runDir, 'results', `${qv.artifactDirName(storyId)}-attempt-${attempt}-call-${call}`);
  const resultPath = `${resultBase}.json`;
  const rawPath = `${resultBase}.raw.txt`;
  const raw = input.result instanceof Error ? input.result.message
    : typeof input.result === 'string' ? input.result : JSON.stringify(input.result);
  writeFile(rawPath, raw ?? '');
  writeJson(resultPath, parsed);
  let warning;
  try {
    entry.artifacts = copyUiArtifacts(runDir, story.id, attempt, entry.id, call, logDirectory);
  } catch (error) {
    warning = `UI 产物收集失败：${error instanceof Error ? error.message : String(error)}`;
  }
  if (location.signerDirectory) {
    entry.proof = input.signUiReceipt(qv.uiReceiptPayload(location, story.id, entry), location.signerDirectory);
    if (!qv.validUiReceipt(location, story.id, entry)) throw new Error('MCP 验证记录签名无效');
  }
  story.history.push(entry);
  const finalEntry = qv.latestUiEntry(story.history);
  story.attempts = finalEntry.attempt;
  story.status = finalEntry.outcome === 'incomplete' ? 'pending' : finalEntry.outcome;
  writeJson(progressPath, progress);
  return { story, entry, resultPath, rawPath, warning };
}

function recordUi(args) {
  const { options, projectRoot, runId, runDir } = context(args);
  const state = requireRun(runDir, runId, true);
  if (qv.uiProgressLocation(projectRoot, runId, state).signerDirectory) {
    throw new Error('该运行的 UI 结果由 verify_ui 自动归档。请在 verify_ui 调用中传入 goalReport');
  }
  for (const key of ['storyId', 'attempt', 'resultFile']) {
    if (!options[key]) throw new Error(`--${key.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)} 必填`);
  }
  const raw = fs.readFileSync(path.resolve(projectRoot, options.resultFile), 'utf8');
  const { story, entry, warning } = recordUiResult({
    projectRoot, runId, storyId: options.storyId, story: options.story,
    attempt: Number(options.attempt), result: raw,
  });
  if (warning) console.error(`[GOAL_UI_RECORD_WARN] ${warning}`);
  console.log(`[GOAL_UI_RECORD] story=${story.id} attempt=${entry.attempt} status=${story.status} artifacts=${entry.artifacts || 'none'}`);
  return 0;
}

function finish(args) {
  const { options, projectRoot, runId, runDir } = context(args);
  if (!STATUSES.has(options.status)) throw new Error('--status 必须是 PASS、FAIL 或 INCOMPLETE');
  const report = reportPath(projectRoot, runId);
  const previousState = requireRun(runDir, runId);
  const goal = readJson(goalStatusPath(runDir), { notes: [] });
  if (previousState.finishedAt && STATUSES.has(goal.status) && goal.status !== options.status) {
    throw new Error(`验证运行已使用 ${goal.status} 结论收尾：${runDir}`);
  }
  if (previousState.status === 'completed' && fs.statSync(report, { throwIfNoEntry: false })?.isFile()) {
    console.log(`GOAL_REPORT=${report}`);
    return 0;
  }
  const summarizeCli = goal.cliChecks || options.buildStatus !== undefined || options.deployStatus !== undefined;
  const cliChecks = summarizeCli
    ? {
        build: goal.cliChecks?.build ?? options.buildStatus,
        deploy: goal.cliChecks?.deploy ?? options.deployStatus,
      }
    : null;
  if (cliChecks && !Object.values(cliChecks).every((value) => CLI_CHECK_STATUSES.has(value))) {
    throw new Error('--build-status 和 --deploy-status 必须分别指定 PASS、FAIL 或 SKIPPED');
  }
  const status = options.status;
  const finishedAt = previousState.finishedAt || new Date().toISOString();
  const expectedStories = goal.scope === 'build-only' || options.storyIds.length === 0
    ? goal.expectedStories
    : expectedUiStories(projectRoot, options.storyIds, goal.featureDir);
  writeJson(goalStatusPath(runDir), {
    ...goal, status, finishedAt, ...(cliChecks ? { cliChecks } : {}),
    ...(expectedStories ? { expectedStories } : {}),
    missingUiResults: [...new Set([...(Array.isArray(goal.missingUiResults) ? goal.missingUiResults : []), ...options.missingUiResults])],
    notes: [...new Set([...(Array.isArray(goal.notes) ? goal.notes.filter((note) => note !== '验证尚未完成') : []), ...options.notes].filter(Boolean))],
  });
  writeJson(statePath(runDir), { ...previousState, runId, status: 'finalizing', finishedAt });
  const outDir = path.dirname(report);
  const reportErrors = [];
  for (const phase of ['ui', 'final']) {
    try {
      const code = qvReport.main([projectRoot, '--run-id', runId, '--phase', phase, '--out', outDir]);
      if (code !== 0) reportErrors.push(`${phase}: 报告生成器返回 ${code}`);
    } catch (error) {
      reportErrors.push(`${phase}: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  const reportExists = fs.statSync(report, { throwIfNoEntry: false })?.isFile();
  if (reportExists) console.log(`GOAL_REPORT=${report}`);
  if (reportErrors.length > 0 || !reportExists) {
    const detail = reportErrors.join('；') || `未生成 ${report}`;
    console.error(`GOAL_REPORT_ERROR=${detail}；验证结论保持 ${status}`);
    return 1;
  }
  writeJson(statePath(runDir), { ...previousState, status: 'completed', finishedAt });
  return 0;
}

function main(argv) {
  const [command, ...args] = argv;
  try {
    if (command === 'init') return initRun(args);
    if (command === 'record-ui') return recordUi(args);
    if (command === 'finish') return finish(args);
    console.error('用法：goal-verify.cjs init|record-ui|finish <projectRoot> [options]');
    return 2;
  } catch (error) {
    console.error(`GOAL_VERIFY_ERROR=${error instanceof Error ? error.message : String(error)}`);
    return 2;
  }
}

if (require.main === module) process.exit(main(process.argv.slice(2)));

module.exports = {
  main, initRun, recordUi, recordUiResult,
  finish, findRecordDir, harnessLogRoots, reportPath,
};
