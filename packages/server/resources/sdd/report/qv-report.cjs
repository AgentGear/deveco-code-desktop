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
/*
 * qv-report.cjs — quick-verify 报告生成器（report-kit report-v2 风格，纯脚本零 LLM）
 *
 * 用法: node qv-report.cjs <projectRoot> --run-id <runId> --phase ui|final [--out <dir>]
 * 退出码: 正常 0；证据采集、页面生成或参数错误为非 0（不改变已保存的 Goal 结论）
 *
 * 两阶段（report 状态串行执行）：
 *   --phase ui    使用 MCP 归档的 report.html 生成 UI 用例详情页
 *   --phase final 生成包含已执行阶段的主报告 verification-report.html
 *
 * 数据源全部是 run 目录落盘产物（不解析任何 CLI 的 stdout JSON——R-NEW1 教训）：
 *   runs/<runId>/state.json · ui-lane.json · lint/lint-r<N>.json · api/api-summary.json
 *   · build/build-attempt-<N>.log · steps/<state>#<step>-summary.md
 *   · ui/<story>/attempt-N-call-M/{report.html, history.md, img*, layout/}
 */

'use strict';

const fs = require('node:fs');
const path = require('node:path');
const qv = require('./qv-env.cjs');

// ─────────────────────────── facts 采集 ───────────────────────────

function readJsonSafe(p) {
  try {
    return JSON.parse(fs.readFileSync(p, 'utf8'));
  } catch {
    return null;
  }
}

function resolveUiArtifact(runDir, artifacts) {
  if (!runDir || typeof artifacts !== 'string' || !artifacts.trim()) return '';
  const uiRoot = path.resolve(runDir, 'ui');
  const target = path.resolve(runDir, artifacts);
  const relative = path.relative(uiRoot, target);
  if (relative.startsWith('..') || path.isAbsolute(relative)) return '';
  return target;
}

function emptyDeploy() {
  return {
    final: 'skipped',
    summaryPath: '',
    command: 'devecocli run --skip-build',
    device: '',
    durationS: null,
    attempts: [],
  };
}

function emptyFacts(projectRoot, runId) {
  return {
    meta: {
      runId,
      startedAt: '',
      finishedAt: '',
      workflowName: 'quick-verify',
    },
    lint: { final: 'skipped', rounds: [] },
    api: {
      status: 'not-run',
      source: '',
      target: '',
      count: 0,
      reportFile: '',
    },
    build: { final: 'skipped', attempts: [] },
    deploy: emptyDeploy(),
    ui: {
      lane: 'skip',
      reasons: ['ui-lane.json 缺失'],
      stories: [],
      progressPath: '',
    },
    ux: {
      status: 'not-run',
      reason: 'Goal 流程未执行 UX 规范检测',
      analysis: emptyUxAnalysis(),
    },
    goal: null,
    errors: [],
    projectRoot,
  };
}

function collectLint(runDir) {
  const dir = path.join(runDir, 'lint');
  if (!fs.existsSync(dir)) {
    return { final: 'skipped', rounds: [] };
  }
  const files = fs
    .readdirSync(dir)
    .map((f) => {
      const m = f.match(/^lint-r(\d+)\.json$/);
      return m ? { f, n: Number(m[1]) } : null;
    })
    .filter(Boolean)
    .sort((a, b) => a.n - b.n);
  const rounds = files.map(({ f }) => {
    const report = readJsonSafe(path.join(dir, f));
    if (!report || typeof report !== 'object' || Array.isArray(report)) {
      return { file: f, status: 'degraded', errors: 0, warnings: 0, summaryLine: 'Lint 报告不可读', issues: [] };
    }
    const issues = Array.isArray(report.issues)
      ? report.issues.filter((issue) => issue && typeof issue === 'object')
      : [];
    const errors = issues.filter(
      (i) => String(i.severity || '').toLowerCase() === 'error'
    ).length;
    const warnings = issues.filter(
      (i) => String(i.severity || '').toLowerCase() === 'warning'
    ).length;
    const s = report.summary || {};
    return {
      file: f,
      status: errors > 0 ? 'problems' : 'clean',
      errors,
      warnings,
      summaryLine:
        `共发现 ${s.issues ?? issues.length} 项（错误 ${s.errors ?? errors}` +
        `、警告 ${s.warnings ?? warnings}、建议 ${s.suggestions ?? 0}）· 出错文件 ${s.filesChecked ?? '?'} 个`,
      issues,
    };
  });
  if (rounds.length === 0) {
    return { final: 'skipped', rounds };
  }
  const last = rounds[rounds.length - 1];
  return {
    final: last.status || (last.errors > 0 ? 'problems' : 'clean'),
    rounds,
  };
}

function collectApi(runDir) {
  const summaryPath = path.join(runDir, 'api', 'api-summary.json');
  const summary = readJsonSafe(summaryPath);
  if (!summary || summary.status !== 'ok') {
    return {
      status: summary || fs.existsSync(summaryPath) ? 'degraded' : 'not-run',
      source: summary ? String(summary.source || '') : '',
      target: summary ? String(summary.target || '') : '',
      count: 0,
      reportFile: '',
    };
  }
  return {
    status: 'ok',
    source: String(summary.source || ''),
    target: String(summary.target || ''),
    count: Number(summary.count) || 0,
    reportFile: String(summary.reportFile || ''),
  };
}

function collectBuild(runDir) {
  const dir = path.join(runDir, 'build');
  if (!fs.existsSync(dir)) {
    return { final: 'skipped', attempts: [] };
  }
  const attempts = fs
    .readdirSync(dir)
    .map((f) => {
      const m = f.match(/^build-attempt-(\d+)\.log$/);
      if (!m) {
        return null;
      }
      let exit = 1;
      let durationS = 0;
      let status = '';
      try {
        const head =
          fs.readFileSync(path.join(dir, f), 'utf8').split(/\r?\n/, 1)[0] || '';
        const h = head.match(/attempt=(\d+)\s+exit=(-?\d+)\s+duration=(\d+)s/);
        if (h) {
          exit = Number(h[2]);
          durationS = Number(h[3]);
        }
        status = (head.match(/\bstatus=(ok|fail|blocked)\b/) || [])[1] || '';
      } catch {
        /* 用默认值 */
      }
      return {
        n: Number(m[1]),
        exit,
        status: status || (exit === 0 ? 'ok' : 'fail'),
        durationS,
        logPath: path.join('build', f),
      };
    })
    .filter(Boolean)
    .sort((a, b) => a.n - b.n);
  if (attempts.length === 0) {
    return { final: 'skipped', attempts };
  }
  return {
    final: attempts[attempts.length - 1].status,
    attempts,
  };
}

function collectDeploy(runDir, projectRoot) {
  const stepsDir = path.join(runDir, 'steps');
  const attempts = fs.existsSync(stepsDir)
    ? fs.readdirSync(stepsDir).flatMap((file) => {
        const match = file.match(/^deploy-attempt-(\d+)\.log$/);
        if (!match) return [];
        const text = fs.readFileSync(path.join(stepsDir, file), 'utf8');
        const status = (text.match(/\[DEPLOY\]\s+(ok|fail|blocked)/i) || [])[1] || 'blocked';
        return [{ n: Number(match[1]), status: status.toLowerCase(), logPath: path.join('steps', file) }];
      }).sort((a, b) => a.n - b.n)
    : [];
  const latest = path.join(stepsDir, 'ui-deploy#deploy-summary.md');
  const fallback = attempts.length > 0 ? path.join(runDir, attempts[attempts.length - 1].logPath) : '';
  const source = fs.existsSync(latest) ? latest : fallback;
  if (!source || !fs.existsSync(source)) return { ...emptyDeploy(), attempts };
  const text = fs.readFileSync(source, 'utf8');
  const m = text.match(/\[DEPLOY\]\s+(ok|fail|blocked)/i);
  const commandLine = text.split(/\r?\n/).find((line) => /^\[DEPLOY\]\s+devecocli run/.test(line)) || '';
  const device = (commandLine.match(/(?:^|\s)--device\s+([\w.:%[\]-]+)(?=\s|$)/) || [])[1] || '';
  const command = `devecocli run --skip-build${device ? ` --device ${device}` : ''}`;
  const duration = text.match(/^\[DEPLOY\]\s+(?:ok|fail|blocked)[^\r\n]*[（(](\d+)s[）)]/mi);
  return {
    ...emptyDeploy(),
    final: m ? m[1].toLowerCase() : 'skipped',
    summaryPath: path.relative(projectRoot, source),
    command,
    device,
    durationS: duration ? Number(duration[1]) : null,
    attempts,
  };
}

function collectUi(runDir, isGoal, goal, progressLocation) {
  const missingUiResults = goal?.missingUiResults;
  const missingFinals = new Set(Array.isArray(missingUiResults) ? missingUiResults : []);
  const lane = readJsonSafe(path.join(runDir, 'ui-lane.json'));
  const uiSkipped = lane?.lane === 'skip';
  const progress = uiSkipped ? null : readJsonSafe(progressLocation.file);
  if (!uiSkipped && progressLocation.signerDirectory && !Array.isArray(progress?.results)) {
    throw new Error('宿主 MCP 验证记录缺失或不可读');
  }
  const recorded = Array.isArray(progress?.results) ? progress.results
    .filter((r) => r && typeof r === 'object')
    .map((r) => ({ ...r, history: qv.trustedUiHistory(progressLocation, r.id, r.history) }))
    .filter((r) => !progressLocation.signerDirectory || r.history.length > 0) : [];
  const plan = goal?.expectedStories ?? lane?.expectedStories;
  const expected = Array.isArray(plan) ? plan.filter((r) => r && typeof r.id === 'string') : null;
  const byStory = new Map(recorded.map((r) => [r.id, r]));
  const stories = (expected?.length ? expected : recorded).map((story) => {
    const r = byStory.get(story.id) || story;
    const history = (Array.isArray(r.history) ? r.history : [])
      .map((h) => {
        const artifactDir = resolveUiArtifact(runDir, h.artifacts);
        return {
          ...h,
          attempt: Number.isInteger(Number(h.attempt)) && Number(h.attempt) > 0 ? Number(h.attempt) : 0,
          artifacts: artifactDir ? h.artifacts : '',
        };
      });
    const finalResultMissing = missingFinals.has(r.id);
    const missing = finalResultMissing || (expected?.length && history.length === 0);
    const verifiedFinal = progressLocation.signerDirectory && qv.latestUiEntry(history);
    const status = progressLocation.signerDirectory ? verifiedFinal?.outcome : r.status;
    return {
      id: String(r.id || ''),
      story: String((r.story !== r.id && r.story) || story.story || r.id || ''),
      status: missing || status === 'incomplete' ? 'pending' : String(status || 'pending'),
      attempts: progressLocation.signerDirectory ? verifiedFinal?.attempt || 0 : Number(r.attempts) || history.length,
      finalResultMissing,
      history,
    };
  });
  return {
    lane: lane ? String(lane.lane || 'skip') : 'skip',
    reasons:
      lane && Array.isArray(lane.reasons)
        ? lane.reasons.map(String)
        : ['ui-lane.json 缺失'],
    stories,
    planKnown: isGoal ? Boolean(expected?.length) : undefined,
    progressPath: path.basename(progressLocation.file),
  };
}

/** 采集全部事实。run 目录缺失/损坏一律降级为 skipped 占位，永不抛。 */
function emptyUxAnalysis() {
  return {
    outputPath: '',
    actionCount: 0,
    scenes: [],
    reportJson: '',
    reportZip: '',
    report: null,
    issues: [],
    issueCount: 0,
    unexecutedSceneCount: 0,
  };
}

/** 一个 AppAnalyzer issue 可包含多个组件 detail；报告按 detail 计数并逐条展示。 */
function uxIssueDetailCount(issue) {
  return Array.isArray(issue.details) && issue.details.length > 0
    ? issue.details.length
    : 1;
}

function uxIssueCount(issues) {
  return issues.reduce((total, issue) => total + uxIssueDetailCount(issue), 0);
}

function expandUxIssues(issues) {
  return issues.flatMap((issue) => {
    const details =
      Array.isArray(issue.details) && issue.details.length > 0
        ? issue.details
        : [{}];
    return details.map((detail) => ({ ...issue, details: [detail] }));
  });
}

function collectUxAnalysis(summary, runDir) {
  const analysis = emptyUxAnalysis();
  const outputPath = path.resolve(runDir, summary.output || 'ux/appanalyzer-output.txt');
  analysis.outputPath = outputPath;
  let output = '';
  try {
    output = fs.readFileSync(outputPath, 'utf8');
  } catch {
    // The structured summary can still point to the generated report files.
  }
  const running =
    (output.match(/^Running (.+?) scene detection/m) ||
      output.match(/^Detection started:\s*(.+)$/m) ||
      [])[1] || '';
  analysis.scenes = running
    ? running
        .split(',')
        .map((s) => s.trim())
        .filter((scene) => Object.hasOwn(UX_SCENE_NAMES, scene))
    : [];
  const actions = new Set(
    [...output.matchAll(/Action #(\d+) recording completed/g)].map((m) => m[1])
  ).size;
  analysis.actionCount =
    actions || [...output.matchAll(/Page recording completed/g)].length;
  const generated = output.match(
    /Report generated:\s*zip=([^,]+),\s*json=([^;]+);/
  );
  const zip = summary.reportZip || generated?.[1].trim();
  const json = summary.resultJson || generated?.[2].trim();
  analysis.reportZip = zip ? path.resolve(runDir, zip) : '';
  analysis.reportJson = json ? path.resolve(runDir, json) : '';
  analysis.report = analysis.reportJson
    ? readJsonSafe(analysis.reportJson)
    : null;
  analysis.issues =
    analysis.report && Array.isArray(analysis.report.uxIssues)
      ? analysis.report.uxIssues.filter((issue) => issue && typeof issue === 'object')
      : [];
  analysis.issueCount = uxIssueCount(
    analysis.issues.filter((i) => String(i.result).toLowerCase() === 'failed')
  );
  const unexecuted = analysis.issues.filter(
    (i) => String(i.result).toLowerCase() === 'unexecuted'
  );
  analysis.unexecutedSceneCount = new Set(
    unexecuted.map((i) => String(i.scene || '未知场景'))
  ).size;
  return analysis;
}

/** 收集阶段 5 多设备 UX 检测结果（ux-summary.json；缺失 = 未执行）。 */
function collectUx(runDir) {
  const summary = readJsonSafe(path.join(runDir, 'ux', 'ux-summary.json'));
  if (!summary) {
    return {
      status: 'not-run',
      reason: 'ux-summary 未生成（阶段未执行）',
      bundleName: '',
      device: null,
      command: '',
      elapsedMs: 0,
      output: '',
      analysis: emptyUxAnalysis(),
    };
  }
  return { ...summary, analysis: collectUxAnalysis(summary, runDir) };
}

function cliCheckResult(status) {
  return { PASS: 'ok', FAIL: 'fail' }[status] || 'skipped';
}

function collectFacts(projectRoot, runId) {
  const runDir = qv.runDir(projectRoot, runId);
  const goalDocument = runDir ? readJsonSafe(path.join(runDir, 'goal-status.json')) : null;
  const savedGoal = goalDocument && typeof goalDocument === 'object' && !Array.isArray(goalDocument) ? goalDocument : null;
  const savedState = runDir ? readJsonSafe(path.join(runDir, 'state.json')) || {} : {};
  const isGoal = String(savedState.workflowId || '').startsWith('goal');
  const goal = isGoal
    ? savedGoal && ['PASS', 'FAIL', 'INCOMPLETE'].includes(savedGoal.status)
      ? savedGoal
      : { status: 'INCOMPLETE', notes: ['goal-status.json 缺失、损坏或状态无效'] }
    : savedGoal;
  const facts = emptyFacts(projectRoot, runId);
  facts.goal = goal;
  facts.meta.workflowName = String(savedState.workflowId || 'quick-verify');
  if (!runDir || !fs.existsSync(runDir)) {
    facts.errors.push('运行目录不存在');
    return facts;
  }
  const lastTransition = Array.isArray(savedState.stateHistory) && savedState.stateHistory.length > 0
    ? savedState.stateHistory[savedState.stateHistory.length - 1]
    : null;
  facts.meta = {
    runId: String(savedState.runId || runId),
    startedAt: String(savedState.startedAt || ''),
    finishedAt: String(savedState.finishedAt || (lastTransition && lastTransition.timestamp) || ''),
    workflowName: String(savedState.workflowId || 'quick-verify'),
  };
  const collect = (name, fallback, read) => {
    try { return read(); }
    catch (error) {
      facts.errors.push(`${name}: ${error instanceof Error ? error.message : String(error)}`);
      return fallback;
    }
  };
  facts.lint = collect('Lint 证据不可读', { final: 'degraded', rounds: [] }, () => collectLint(runDir));
  facts.api = collect('API 证据不可读', facts.api, () => collectApi(runDir));
  if (goal?.cliChecks) {
    facts.build.final = cliCheckResult(goal.cliChecks.build);
    facts.deploy.final = cliCheckResult(goal.cliChecks.deploy);
  } else {
    facts.build = collect('构建证据不可读', { final: 'degraded', attempts: [] }, () => collectBuild(runDir));
    facts.deploy = collect('部署证据不可读', { ...emptyDeploy(), final: 'degraded' }, () => collectDeploy(runDir, projectRoot));
  }
  facts.ui = collect('UI 证据不可读', facts.ui, () => collectUi(runDir, isGoal, goal, qv.uiProgressLocation(projectRoot, runId, savedState)));
  facts.ux = collect('UX 证据不可读', facts.ux, () => collectUx(runDir));
  if (facts.lint.final === 'degraded') facts.errors.push('Lint 报告存在但无法解析');
  return facts;
}

// ─────────────────────────── verdict 规则 ───────────────────────────

/** 判定（最终权威轮次口径）：任一红 → fail；否则有警示/标注 → warn；否则 pass。 */
function computeVerdict(facts) {
  if (facts.goal && ['PASS', 'FAIL', 'INCOMPLETE'].includes(facts.goal.status)) {
    const status = facts.goal.status;
    return {
      overall: status === 'PASS' ? 'pass' : status === 'FAIL' ? 'fail' : 'warn',
      display: status,
      notes: Array.isArray(facts.goal.notes) ? facts.goal.notes.map(String) : [],
    };
  }
  const notes = [];
  const warns = [];
  let red = false;

  if (facts.lint.final === 'problems') {
    red = true;
  } else if (facts.lint.final !== 'clean') {
    warns.push(`Lint 阶段未完成（${facts.lint.final}）`);
  }

  if (facts.build.final === 'fail') {
    red = true;
  } else if (facts.build.final !== 'ok') {
    warns.push(`构建阶段未完成（${facts.build.final}）`);
  }

  if (facts.deploy.final === 'fail') {
    red = true;
  } else if (facts.deploy.final === 'blocked') {
    warns.push('部署被环境阻塞');
  }

  if (facts.ui.lane === 'skip') {
    notes.push(`UI 未验证（${facts.ui.reasons.join('、') || '未知原因'}）`);
  } else if (facts.ui.lane === 'blocked') {
    warns.push('UI lane 裁决异常');
  } else if (facts.ui.stories.length === 0) {
    notes.push('UI 未生成任何可验证用例（ui-gen: none）');
  } else {
    const failed = facts.ui.stories.filter((s) => s.status === 'failed');
    const pending = facts.ui.stories.filter((s) => s.status === 'pending');
    if (failed.length > 0) {
      red = true;
    } else if (pending.length > 0) {
      warns.push(`UI 有 ${pending.length} 个故事未裁决`);
    }
  }

  const overall = red
    ? 'fail'
    : warns.length + notes.length > 0
      ? 'warn'
      : 'pass';
  return { overall, notes: [...notes, ...warns] };
}

// ─────────────────────────── 渲染骨架 ───────────────────────────

const UI_CASE_NAV_CSS = `
.qv-case-nav{display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:10px 12px;margin:0 0 16px;background:#fff;border:1px solid #e5e7eb;border-radius:8px;font:14px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI","Microsoft YaHei",sans-serif}
.qv-case-nav>div{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.qv-case-nav .qv-case-nav-back{margin-right:auto}
.qv-case-nav .qv-case-nav-status{justify-content:center}
.qv-case-nav .qv-case-nav-switches{margin-left:auto}
.qv-case-nav .qv-case-result{display:inline-block;padding:3px 10px;border-radius:10px;font-size:12px;font-weight:700}
.qv-case-nav .qv-pass{color:#2e7d32;background:#e8f5e9}
.qv-case-nav .qv-fail{color:#c62828;background:#fce8e6}
.qv-case-nav .qv-warn{color:#b08000;background:#fff8e1}
.qv-case-nav a,.qv-case-nav .disabled{display:inline-block;padding:6px 10px;border-radius:6px;text-decoration:none}
.qv-case-nav a{color:#0b6bcb;background:#e8f5f5}
.qv-case-nav a:hover{background:#d5eeee}
.qv-case-nav .disabled{color:#9ca3af;background:#f3f4f6}
.qv-case-nav .qv-case-nav-position{color:#6b7280;font-size:12px}
.qv-case-summary{border:1px solid #e5e7eb;border-left:4px solid #0e7c7b;border-radius:8px;background:#fff;padding:14px 16px;margin:0 0 16px;font:14px/1.65 -apple-system,BlinkMacSystemFont,"Segoe UI","Microsoft YaHei",sans-serif}
.qv-case-summary.qv-summary-fail{border-left-color:#c62828}
.qv-case-summary.qv-summary-warn{border-left-color:#b08000}
.qv-case-summary.qv-summary-pass{border-left-color:#2e7d32}
.qv-case-summary h2{font-size:16px;margin:0 0 4px}
.qv-case-summary .qv-summary-success{color:#2e7d32}
.qv-case-summary .qv-summary-failure{color:#c62828}
`;

const CSS = `
:root{--bg:#f4f6f8;--card:#fff;--ink:#1f2937;--muted:#6b7280;--line:#e5e7eb;
--teal:#0e7c7b;--teal-bg:#e8f5f5;--green:#2e7d32;--green-bg:#e8f5e9;
--red:#c62828;--red-bg:#fce8e6;--amber:#b08000;--amber-bg:#fff8e1;--nav:#111827}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--ink);font:14px/1.65 -apple-system,BlinkMacSystemFont,"Segoe UI","Microsoft YaHei",sans-serif}
a{color:#0b6bcb;text-decoration:none}
a:hover{text-decoration:underline}
.shell{display:flex;min-height:100vh}
.side{width:224px;flex:0 0 224px;background:var(--nav);color:#cbd5e1;padding:22px 14px;position:sticky;top:0;height:100vh;overflow:auto}
.brand{color:#fff;font-weight:700;font-size:15px;line-height:1.4;margin:0 8px 4px}
.brand small{display:block;color:#94a3b8;font-weight:400;font-size:11px;margin-top:4px}
.side nav{margin-top:20px}
.side nav a{display:block;color:#cbd5e1;padding:8px 10px;border-radius:7px;font-size:13px;margin:2px 0}
.side nav a:hover{background:#1f2937;text-decoration:none;color:#fff}
.side nav a.active{background:var(--teal);color:#fff;font-weight:600}
/* 内容区：限宽 + 居中；窄屏收缩边距，保证任意分辨率不溢出 */
.shell>.main{flex:1;min-width:0;max-width:1280px;margin:0 auto;padding:26px 34px 46px}
@media(min-width:1281px){.shell>.main{padding:26px 48px 46px}}
.top{display:flex;justify-content:space-between;align-items:flex-end;gap:12px;margin:0 0 14px}
.title-line{display:flex;align-items:baseline;flex-wrap:wrap;column-gap:12px}
.top h1{font-size:24px;margin:0;letter-spacing:.2px}
.top .badge{font-size:24px;padding:4px 16px;border-radius:14px;line-height:1.4}
.top .sub{color:var(--muted);font-size:13px}
.badge{display:inline-block;padding:2px 9px;border-radius:10px;font-size:12px;font-weight:700;line-height:1.7}
.pass{color:var(--green);background:var(--green-bg)}
.fail{color:var(--red);background:var(--red-bg)}
.warn{color:var(--amber);background:var(--amber-bg)}
.neutral{color:#475569;background:#eef2f7}
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px 18px;margin:0 0 16px}
.card h2{font-size:16px;margin:0 0 8px}
.card h3{font-size:14px;margin:14px 0 6px}
.meta{color:var(--muted);font-size:12px}
.summary-row{display:grid;grid-template-columns:repeat(auto-fit,minmax(280px,1fr));gap:12px;margin-bottom:16px}
.summary-row .card{margin:0;display:flex;align-items:center}
.summary-row .card.s-card{display:block}
.summary-row .num{font-size:23px;font-weight:750;line-height:1.2}
.summary-row .caption{font-size:12px;color:var(--muted);margin-top:3px}
.s-conclusions{font-size:13px;color:#374151}
.fix-note{color:var(--teal);font-size:12px;margin:2px 0 10px}
.deploy-flow{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:10px;margin:14px 0}
.deploy-step{border:1px solid var(--line);border-radius:8px;background:#f8fafc;padding:10px 12px}
.deploy-step .step-no{color:var(--teal);font-weight:700;margin-right:6px}
.build-artifact{margin:8px 0;word-break:break-all}
.build-log>summary{display:block;padding:10px 12px;border:1px solid var(--line);border-radius:8px;background:#f8fafc}
.build-log pre{margin:0;max-height:520px;max-width:min(60vw,720px)}
.story-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(300px,1fr));gap:12px;margin-bottom:16px}
.story-grid>.card{margin:0;display:flex;flex-direction:column;height:100%}
.story-grid>.card>.bar:last-child{flex:0 0 12px;margin-top:auto;margin-bottom:0}
.story-grid>.card>.bar:not(:last-child){margin-bottom:10px}
.story-grid>.card>.section-links:not(:last-child){margin-bottom:10px}
.story-grid>.card>.section-links:last-child{margin-top:auto;margin-bottom:0;padding-top:10px}
${UI_CASE_NAV_CSS}
table{width:100%;border-collapse:collapse;margin:8px 0;font-size:12.5px}
th,td{border:1px solid var(--line);padding:7px 9px;text-align:left;vertical-align:top}
th{background:#f8fafc;color:#475569;font-weight:600;white-space:nowrap}
.table-scroll{overflow-x:auto}
.report-section{scroll-margin-top:16px}
.main:not(.section-navigation) .report-section+.report-section{margin-top:38px;padding-top:24px;border-top:1px solid var(--line)}
.report-section[hidden]{display:none}
.report-section details>summary{list-style:none}
.report-section details>summary::-webkit-details-marker{display:none}
.report-section details>summary::before{content:"";display:inline-block;flex:none;align-self:center;width:8px;height:8px;margin-inline:2px 6px;border:solid currentColor;border-width:0 2px 2px 0;transform:rotate(-45deg);vertical-align:2px}
.report-section details[open]>summary::before{transform:rotate(45deg)}
.report-section .scan-process>summary::before{margin-inline-end:0}
#ui-table td:first-child,#ui-table td:last-child .pill{white-space:nowrap}
.table-status-filter{font:inherit;color:inherit;background:var(--card);border:1px solid var(--line);border-radius:5px;padding:3px 6px;margin-left:4px}
.table-controls button{cursor:pointer}
.table-controls button[hidden],.table-scroll tr[hidden]{display:none}
.lint-issues th:last-child,.lint-issues td:last-child{min-width:76px;white-space:nowrap}
td code,code{font-family:Consolas,"SFMono-Regular",monospace;font-size:12px;background:#f1f5f9;padding:1px 4px;border-radius:4px}
pre{background:#0f172a;color:#e2e8f0;padding:12px 14px;border-radius:8px;overflow:auto;font-size:12px;line-height:1.55;max-height:420px}
details{margin:8px 0}
details.scan-process{margin:0 0 16px;border:1px solid var(--line);border-radius:12px;background:var(--card)}
details.scan-process>summary{display:flex;align-items:baseline;gap:10px;flex-wrap:wrap;list-style:none;cursor:pointer;padding:16px 18px;border-radius:12px}
details.scan-process>summary::-webkit-details-marker{display:none}
details.scan-process>summary:hover{background:#f8fafc}
details.scan-process>summary h2{margin:0}
details.scan-process[open]>summary{border-bottom:1px solid var(--line);border-radius:12px 12px 0 0}
details.scan-process>div{padding:16px 18px}
summary{cursor:pointer;color:#0b6bcb;font-size:12.5px}
ul.clean{margin:6px 0 0 18px;padding:0}
ul.clean li{margin:4px 0}
.kv{display:grid;grid-template-columns:130px 1fr;gap:4px 12px;font-size:12.5px}
.kv .k{color:var(--muted)}
.pill{display:inline-block;border:1px solid var(--line);background:#fff;padding:3px 9px;border-radius:999px;font-size:12px;color:#334155}
.pill:hover{border-color:var(--teal);text-decoration:none}
.section-links{display:flex;gap:8px;flex-wrap:wrap;margin-top:10px}
.ux-command{white-space:pre-wrap;word-break:break-word}
.report-links{flex-wrap:nowrap;gap:6px;overflow-x:auto}
.report-links .pill{flex:0 0 auto;white-space:nowrap;padding:3px 7px;font-size:11px}
.ui-summary-head{display:flex;align-items:flex-start;justify-content:space-between;gap:16px}
.ui-pass-rate{text-align:right;flex:0 0 auto}
.ui-pass-rate .num{display:block;font-size:28px;font-weight:750;line-height:1.1;color:var(--teal)}
.ui-pass-rate .caption{font-size:12px;color:var(--muted)}
.ui-pass-rate .num.fail{color:var(--red);background:transparent}
.ui-metrics{display:grid;grid-template-columns:repeat(auto-fit,minmax(110px,1fr));gap:10px;margin:14px 0}
.ui-metric{border:1px solid var(--line);border-radius:8px;background:#f8fafc;padding:10px 12px}
.ui-metric .num{display:block;font-size:22px;font-weight:750;line-height:1.2}
.ui-metric .caption{display:block;color:var(--muted);font-size:11px;margin-top:3px}
.ui-metric.pass .num{color:var(--green)}
.ui-metric.fail .num{color:var(--red)}
.ui-metric.warn .num{color:var(--amber)}
.ux-error{white-space:pre-wrap;word-break:break-word}
.ux-scene-layout{display:grid;grid-template-columns:380px minmax(0,1fr);gap:16px;align-items:start}
.ux-issue-sidebar{position:sticky;top:16px;max-height:calc(100vh - 32px);display:flex;flex-direction:column;background:#fff;border:1px solid var(--line);border-radius:12px;padding:6px 0 14px}
.ux-issue-sidebar h2{font-size:15px;margin:8px 16px 6px;flex:0 0 auto}
.ux-issue-sidebar nav{overflow-y:auto;min-height:0}
.ux-nav-item{display:flex;align-items:flex-start;flex-wrap:wrap;gap:6px 8px;padding:10px 16px;color:#4a5560;text-decoration:none;font-size:13px;border-left:3px solid transparent;transition:background .15s}
.ux-nav-item:hover{background:#f0f2f3;text-decoration:none;color:#4a5560}
.ux-nav-item.active{background:var(--teal-bg);border-left-color:var(--teal)}
.ux-nav-dot{width:8px;height:8px;border-radius:50%;flex-shrink:0;margin-top:5px;background:var(--muted)}
.ux-nav-num{color:var(--muted);min-width:20px;margin-top:1px;font-variant-numeric:tabular-nums}
.ux-nav-title{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:500;margin-top:1px}
.ux-scene-content{min-width:0}
.ux-scene-content .ux-issue-card:target{border-color:var(--teal);box-shadow:0 0 0 2px var(--teal-bg)}
.ux-issue-card{background:var(--card);border:1px solid var(--line);border-radius:6px;overflow:hidden;margin:0 0 16px}
.ux-issue-header{display:flex;align-items:center;gap:12px;padding:10px 16px;cursor:pointer;user-select:none;transition:background .15s}
.ux-issue-header:hover{background:#f7f8f9}
.ux-issue-num{color:var(--muted);font-size:12px;font-variant-numeric:tabular-nums;min-width:28px}
.ux-issue-title{flex:1;color:var(--ink);font-size:13px;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.ux-issue-status{color:var(--muted);font-size:12px;white-space:nowrap}
.ux-issue-arrow{color:var(--muted);transition:transform .2s}
.ux-issue-card.collapsed .ux-issue-arrow{transform:rotate(-90deg)}
.ux-issue-body{padding:12px 16px;border-top:1px solid var(--line)}
.ux-issue-card.collapsed .ux-issue-body{display:none}
.change-toolbar{display:flex;align-items:center;gap:10px;flex-wrap:wrap;margin:12px 0}
.change-toolbar input{flex:1;min-width:220px;border:1px solid var(--line);border-radius:8px;padding:8px 11px;font:13px/1.5 inherit;background:#fff;color:var(--ink)}
details.change-group{border:1px solid var(--line);border-radius:10px;background:#fff;margin:10px 0;overflow:hidden}
details.change-group>summary{display:flex;align-items:baseline;gap:10px;flex-wrap:wrap;cursor:pointer;padding:10px 14px;background:#fff}
details.change-group>summary:hover{background:#f8fafc}
details.change-group>summary h2{font-size:15px;margin:0}
details.change-group[open]>summary{border-bottom:1px solid var(--line)}
.change-group-body{padding:8px 10px;background:#fbfcfd}
.change-file{border:1px solid var(--line);border-radius:8px;background:#fff;margin:8px 0;overflow:hidden}
.change-file>summary,.change-untracked{display:flex;align-items:center;gap:10px;flex-wrap:wrap;padding:10px 12px}
.change-untracked{color:var(--muted);background:#fbfcfd}
.change-untracked code{color:var(--muted)}
.change-file code{flex:1;min-width:min(220px,100%);overflow-wrap:anywhere}
.change-stats{display:inline-flex;gap:6px;white-space:nowrap;font:12px/1.5 Consolas,"SFMono-Regular",monospace}
.diff-add{color:var(--green)}
.diff-del{color:var(--red)}
.diff-preview{overflow:auto;border-top:1px solid var(--line);background:#f8fafc;padding:8px 0;max-height:520px}
.diff-line{min-width:max-content;padding:0 12px;font:12px/1.55 Consolas,"SFMono-Regular",monospace;white-space:pre}
.diff-line.add{background:var(--green-bg);color:#166534}
.diff-line.del{background:var(--red-bg);color:#991b1b}
.diff-line.hunk{background:#e0f2fe;color:#075985}
.diff-line.meta{color:var(--muted)}
.diff-note{padding:10px 12px;border-top:1px solid var(--line);color:var(--muted);font-size:12px}
.change-file[hidden],.change-group[hidden]{display:none}
.bar{height:12px;background:#eef2f7;border-radius:8px;overflow:hidden;display:flex;margin:6px 0}
.bar span{display:block;height:100%}
.bar .b-fail{background:var(--red)}
.bar .b-pass{background:var(--green)}
.bar .b-warn{background:var(--amber)}
.bar .b-neutral{background:#94a3b8}
.donut{display:flex;align-items:center;gap:14px}
.donut svg{flex:0 0 92px}
.donut .num{font-size:23px;font-weight:750;line-height:1.2}
.donut .caption{font-size:12px;color:var(--muted)}
.shots{display:grid;grid-template-columns:repeat(auto-fill,minmax(180px,1fr));gap:10px;margin:10px 0}
.shots figure{margin:0}
.shots img{width:100%;border:1px solid var(--line);border-radius:8px}
.shots figcaption{color:var(--muted);font-size:11px;margin-top:3px}
/* 响应式：1100px 收窄边距，820px 侧栏转横向导航，UX 场景页单列 */
@media(max-width:1100px){
.shell>.main{padding:22px 20px 40px}
.ux-scene-layout{grid-template-columns:300px minmax(0,1fr)}}
@media(max-width:820px){
.shell{display:block}.side{width:auto;height:auto;position:static;padding:14px}
.side nav{display:flex;flex-wrap:wrap;gap:4px;margin-top:10px}.side nav a{margin:0}
.shell>.main{padding:18px 16px 34px}
.summary-row{grid-template-columns:1fr}
.top{flex-wrap:wrap;align-items:flex-start}
.top h1{font-size:20px}
.top .badge{font-size:20px;padding:3px 12px}
.story-grid{grid-template-columns:1fr}
.ui-metrics{grid-template-columns:repeat(auto-fit,minmax(96px,1fr))}
.kv{grid-template-columns:110px 1fr}
.ux-scene-layout{grid-template-columns:1fr}
.ux-issue-sidebar{position:static;max-height:none}
.ux-issue-sidebar nav{overflow:visible}
.shots{grid-template-columns:repeat(auto-fill,minmax(140px,1fr))}}
@media(max-width:520px){
.shell>.main{padding:14px 10px 28px}
.top .badge{font-size:16px;padding:2px 9px}
.ui-metrics{grid-template-columns:repeat(2,1fr)}
.kv{grid-template-columns:96px 1fr;font-size:12px}
}
`;

const NAV = [
  ['overview', '总览'],
  ['lint', '1. 静态检查'],
  ['build', '2. 编译校验'],
  ['ui', '3. UI 功能验证'],
  ['ux', '4. UX 规范检测'],
  ['changes', '代码变更记录'],
];

function isUnexecuted(status) {
  return ['skipped', 'not-run', 'not-selected'].includes(status);
}

function stageStatus(status) {
  if (!status || isUnexecuted(status)) return '未执行';
  return ['ok', 'clean', 'passed'].includes(status) ? 'PASS' : 'FAIL';
}

function stageBadge(status) {
  const text = stageStatus(status);
  const kind = { PASS: 'pass', FAIL: 'fail', 未执行: 'neutral' }[text];
  return badgeHtml(kind, text);
}

function staticStageStatus(lint, api) {
  const results = [stageStatus(lint), stageStatus(api)];
  if (results.includes('FAIL')) return 'fail';
  if (results.includes('PASS')) return 'ok';
  return lint === 'not-run' || api === 'not-run' ? 'not-run' : 'skipped';
}

function reportNavigation(stages, deployStatus) {
  return NAV.filter(([id]) => !isUnexecuted(stages[id]) || (id === 'ui' && stageStatus(deployStatus) !== '未执行'));
}

const MAIN_REPORT_FILE = 'verification-report.html';

const SECTION_NAV_SCRIPT = `<script>
(() => {
  const main = document.querySelector('.main');
  const sections = main.querySelectorAll('.report-section');
  const links = document.querySelectorAll('.side nav a');
  main.classList.add('section-navigation');
  function syncSection() {
    const target = document.getElementById(location.hash.slice(1));
    const section = target?.closest('.report-section');
    const id = section?.id || 'overview';
    for (const panel of sections) panel.hidden = panel.id !== id;
    for (const link of links) {
      const active = link.hash === '#' + id;
      link.classList.toggle('active', active);
      if (active) link.setAttribute('aria-current', 'location');
      else link.removeAttribute('aria-current');
    }
    if (section && target !== section) target.scrollIntoView();
    else window.scrollTo(0, 0);
  }
  window.addEventListener('hashchange', syncSection);
  syncSection();
})();
</script>`;

function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

function shortResultText(value, limit) {
  const line = typeof value === 'string' ? value.split(/[\r\n]/, 1)[0].trim() : '';
  return line.length > limit ? `${line.slice(0, limit)}…` : line;
}

/** 共享页面骨架：侧边导航 + 主区。prefix 用于嵌套页面（如 ../../）。 */
function renderPage(title, activeNav, body, opts = {}) {
  const prefix = opts.prefix || '';
  const base = opts.mainReport ? '' : `${prefix}${MAIN_REPORT_FILE}`;
  const navHtml = (opts.navigation || NAV).map(([id, label]) =>
    `<a href="${base}#${id}"${id === activeNav ? ' class="active" aria-current="location"' : ''}>${label}</a>`
  ).join('');
  const runLabel = esc(opts.runLabel || '');
  return `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>${esc(title)}</title>
<style>${CSS}</style>
</head>
<body>
<div class="shell">
<aside class="side">
  <div class="brand">验证报告<small>${runLabel}</small></div>
  <nav>${navHtml}</nav>
</aside>
<main class="main">
${body}
</main>
</div>
${opts.mainReport ? SECTION_NAV_SCRIPT : ''}
</body>
</html>
`;
}

function reportSection(id, title, body) {
  return `<section id="${id}" class="report-section" aria-label="${esc(title)}">\n${body}\n</section>`;
}

function removeLegacyReportPages(outDir) {
  const names = ['report.html', 'index.html', 'lint.html', 'lint-fix.html', 'build.html', 'ui.html', 'ux.html', 'changes.html', 'logs.html'];
  for (const name of names) {
    const file = path.join(outDir, name);
    if (fs.lstatSync(file, { throwIfNoEntry: false })?.isFile()) fs.unlinkSync(file);
  }
}

function pageOptions(facts, stages = defaultOverviewStages(facts)) {
  return { runLabel: facts.meta.workflowName, navigation: reportNavigation(stages, facts.deploy.final) };
}

function badgeHtml(kind, text) {
  const cls =
    kind === 'pass'
      ? 'pass'
      : kind === 'fail'
        ? 'fail'
        : kind === 'warn'
          ? 'warn'
          : 'neutral';
  return `<span class="badge ${cls}">${esc(text)}</span>`;
}

// ─────────────────────────── phase: ui 详情页 ───────────────────────────

function verificationBadge(entry) {
  if (entry.success === true || entry.outcome === 'passed') return badgeHtml('pass', 'PASS');
  if (entry.outcome === 'incomplete' || (entry.failType && entry.failType !== 'verification_failed')) {
    return badgeHtml('warn', 'INCOMPLETE');
  }
  return badgeHtml('fail', 'FAIL');
}

const UI_FAILURE_TYPES = new Map([
  ['verification_failed', '验证未通过'],
  ['execution_error', '执行错误'],
  ['inconclusive', '结果不确定'],
  ['unsupported', '不支持'],
  ['invalid_plan', '用例无效'],
]);

function uiFailureType(entry) {
  if (!entry || entry.success === true || entry.outcome === 'passed') return '—';
  return UI_FAILURE_TYPES.get(entry.failType) || (entry.outcome === 'failed' ? '验证未通过' : '—');
}

function copyEngineScreenshots(srcDir, dstDir) {
  fs.mkdirSync(dstDir, { recursive: true });
  for (const file of fs.readdirSync(srcDir, { withFileTypes: true })) {
    if (!file.isFile() || !/^img\d+\.(?:jpe?g|png|webp)$/i.test(file.name)) continue;
    fs.copyFileSync(path.join(srcDir, file.name), path.join(dstDir, file.name));
  }
  const sourceLayout = path.join(srcDir, 'layout');
  if (!fs.lstatSync(sourceLayout, { throwIfNoEntry: false })?.isDirectory()) return;
  const outputLayout = path.join(dstDir, 'layout');
  for (const file of fs.readdirSync(sourceLayout, { withFileTypes: true })) {
    if (!file.isFile() || !/^layout\d+\.(?:jpe?g|png|webp)$/i.test(file.name)) continue;
    fs.mkdirSync(outputLayout, { recursive: true });
    fs.copyFileSync(path.join(sourceLayout, file.name), path.join(outputLayout, file.name));
  }
}

function finalUiEntry(story) {
  if (story.finalResultMissing) return null;
  return qv.latestUiEntry(story.history);
}

/** 生成 MCP 支持的用例详情，导航只包含实际生成的报告。 */
function generateUiPhase(projectRoot, runId, outDir, facts) {
  const runDir = qv.runDir(projectRoot, runId);
  const reports = [];
  for (const story of facts.ui.lane === 'visual' ? facts.ui.stories : []) {
    const entry = finalUiEntry(story);
    if (!entry) continue;
    const safeId = qv.artifactDirName(story.id);
    const srcDir = resolveUiArtifact(runDir, entry.artifacts);
    const attemptDir = path.join(outDir, 'ui', safeId, `attempt-${entry.attempt}`);
    const engineReport = path.join(attemptDir, 'report.html');
    try {
      fs.rmSync(engineReport, { force: true });
      const sourceReport = srcDir && path.join(srcDir, 'report.html');
      const reportFile = sourceReport && fs.lstatSync(sourceReport, { throwIfNoEntry: false });
      if (!reportFile || !reportFile.isFile() || reportFile.size === 0) continue;
      const html = fs.readFileSync(sourceReport, 'utf8');
      if (!html.trim()) continue;
      copyEngineScreenshots(srcDir, attemptDir);
      reports.push({ story, entry, engineReport, html });
    } catch (error) {
      console.error(`REPORT(ui): ${story.id} 过程记录不可读：${error.message}`);
    }
  }
  const options = pageOptions(facts);
  let pages = 0;
  for (const [index, { story, entry, engineReport, html }] of reports.entries()) {
    try {
      const content = renderUiCaseReport(html, uiCaseNavigation(reports, index), uiCaseSummary(story, entry), story, entry, options);
      fs.writeFileSync(engineReport, content, 'utf8');
      pages++;
    } catch (error) {
      console.error(`REPORT(ui): ${story.id} 详情页生成失败：${error.message}`);
    }
  }
  pruneUiReportPages(outDir, facts);
  return pages;
}

// ─────────────────────────── phase: final 汇总页 ───────────────────────────

/** ISO 时间 → 本地可读格式（2026-11-10 22:46:14）；无法解析时原样返回。 */
function timeHuman(iso) {
  const t = Date.parse(iso || '');
  if (!Number.isFinite(t)) {
    return '—';
  }
  const p = (n) => String(n).padStart(2, '0');
  const d = new Date(t);
  return (
    `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ` +
    `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
  );
}

/** UX 失败原因可读化：exit N → 命令退出码 N，并附带 initErrorTail 首行错误详情。 */
function durationHuman(startedAt, finishedAt) {
  const t0 = Date.parse(startedAt || '');
  const t1 = Date.parse(finishedAt || '');
  if (!Number.isFinite(t0) || !Number.isFinite(t1) || t1 < t0) {
    return '—';
  }
  const s = Math.round((t1 - t0) / 1000);
  if (s < 60) {
    return `${s}s`;
  }
  const m = Math.floor(s / 60);
  if (m < 60) {
    return `${m}m${s % 60}s`;
  }
  return `${Math.floor(m / 60)}h${m % 60}m`;
}

function finalBadge(kind) {
  if (
    kind === 'pass' ||
    kind === 'PASS' ||
    kind === 'passed' ||
    kind === 'ok' ||
    kind === 'clean'
  ) {
    return badgeHtml('pass', 'PASS');
  }
  if (kind === 'fail' || kind === 'FAIL' || kind === 'failed' || kind === 'problems') {
    return badgeHtml('fail', 'FAIL');
  }
  if (kind === 'skipped' || kind === 'SKIPPED') {
    return badgeHtml('neutral', '未执行');
  }
  if (kind === 'INCOMPLETE' || kind === 'incomplete') {
    return badgeHtml('warn', 'INCOMPLETE');
  }
  if (kind === 'warn' || kind === 'pending') {
    return badgeHtml('warn', 'WARN');
  }
  return badgeHtml('neutral', String(kind).toUpperCase());
}

/** 扫描规则小节：容错解析项目根 code-linter.json5（支持注释剥离），失败返回空串。 */
function lintRulesSection(projectRoot) {
  const p = path.join(projectRoot, 'code-linter.json5');
  let cfg = null;
  try {
    cfg = JSON.parse(fs.readFileSync(p, 'utf8'));
  } catch {
    try {
      cfg = JSON.parse(
        fs
          .readFileSync(p, 'utf8')
          .replace(/\/\*[\s\S]*?\*\//g, '')
          .replace(/(^|\s)\/\/[^\n]*/g, '$1')
      );
    } catch {
      cfg = null;
    }
  }
  const customRules = Object.entries(cfg?.rules || {}).map(([name, value]) => {
    const level = String(Array.isArray(value) ? value[0] : value);
    return `<code>${esc(name)}(${esc(level)})</code>`;
  });
  const ruleSet = Array.isArray(cfg?.ruleSet) ? cfg.ruleSet.map((rule) => `<code>${esc(rule)}</code>`) : [];
  return (
    `<details class="lint-rule-set"><summary>查看规则集与自定义规则</summary><div class="kv">` +
    `<div class="k">规则集</div><div>${ruleSet.join(' ') || '—'}</div>` +
    `<div class="k">自定义规则</div><div>${customRules.join(' ') || '—'}</div>` +
    `</div></details>`
  );
}

function lintSummaryCard(facts, status, showLint, showApi) {
  const metric = (cls, num, title) =>
    `<div class="ui-metric ${cls}"><span class="num">${num}</span><strong>${title}</strong></div>`;
  const metrics = [];
  if (showLint) {
    const rounds = facts.lint.rounds;
    const last = rounds.at(-1);
    const hasCounts = last && last.status !== 'degraded';
    const errorClass = hasCounts ? (last.errors > 0 ? 'fail' : 'pass') : '';
    metrics.push(
      metric('', rounds.length ? `${rounds.length} 轮` : '—', '扫描轮次'),
      metric(errorClass, hasCounts ? last.errors : '—', '最终 error'),
      metric('', hasCounts ? last.warnings : '—', '最终 warning'),
    );
  }
  if (showApi) metrics.push(metric('', facts.api.status === 'ok' ? facts.api.count : '—', 'API 变更'));
  return (
    `<div class="card lint-summary"><div class="ui-summary-head"><div><h2>汇总</h2></div>` +
    `${summaryStatus(stageStatus(status), '最终检查结果')}</div>` +
    `<div class="ui-metrics">${metrics.join('')}</div></div>`
  );
}

const INITIAL_TABLE_ROWS = 5;
const TABLE_EXPANSION_SIZE = 50;

function emptyTableRow(columns, hidden = false) {
  return `<tr data-empty${hidden ? ' hidden' : ''}><td colspan="${columns}" class="meta">—</td></tr>`;
}

function tableStatusFilter(tableId, label, options) {
  return `<select id="${tableId}-status-filter" class="table-status-filter" aria-label="${esc(label)}" aria-controls="${tableId}">` +
    `<option value="">全部</option>${options.map(([value, title]) => `<option value="${esc(value)}">${esc(title)}</option>`).join('')}</select>`;
}

function tableExpansionControls(tableId, total, itemUnit = '') {
  const expandable = total > INITIAL_TABLE_ROWS;
  if (!expandable && !itemUnit) return '';
  const filterResults = itemUnit
    ? `<p class="meta" id="${tableId}-status-results" role="status"></p>`
    : '';
  return `${filterResults}
    <div class="section-links table-controls">
      <button class="pill" type="button" aria-controls="${tableId}"${expandable ? '' : ' hidden'}>展开更多</button>
      <button class="pill" type="button" aria-controls="${tableId}" hidden>收起</button>
    </div>
    <script>
      (() => {
        const rows = document.querySelectorAll('#${tableId} tbody tr:not([data-empty])');
        const [expand, collapse] = document.currentScript.previousElementSibling.children;
        const filter = document.getElementById('${tableId}-status-filter');
        const placeholder = document.querySelector('#${tableId} tbody [data-empty]');
        const results = document.getElementById('${tableId}-status-results');
        let shown = 0;
        function show(count) {
          const status = filter?.value;
          let matched = 0;
          for (const row of rows) {
            const matches = !status || row.dataset.status === status;
            if (matches) matched++;
            row.hidden = !matches || matched > count;
          }
          shown = Math.min(count, matched);
          expand.hidden = shown >= matched;
          collapse.hidden = shown <= ${INITIAL_TABLE_ROWS};
          if (placeholder) placeholder.hidden = matched > 0;
          if (results) {
            results.textContent = matched ? '显示 ' + shown + ' / ' + matched + ' ${itemUnit}' : '';
          }
        }
        expand.addEventListener('click', () => show(shown + ${TABLE_EXPANSION_SIZE}));
        collapse.addEventListener('click', () => show(${INITIAL_TABLE_ROWS}));
        filter?.addEventListener('change', () => show(${INITIAL_TABLE_ROWS}));
        show(${INITIAL_TABLE_ROWS});
      })();
    </script>`;
}

/**
 * 合并各轮 CodeLinter 扫描结果：同一问题（文件+位置+规则）跨轮追踪，
 * 末轮仍存在 → 未修复，否则 → 已修复；按首次发现顺序排列。
 */
function lintMergedIssuesTable(rounds, projectRoot) {
  const rel = (file) => {
    const r = path.relative(projectRoot, String(file || ''));
    return r && !r.startsWith('..') ? r : String(file || '');
  };
  const keyOf = (it) =>
    `${it.file}|${it.line}|${it.column}|${it.rule || ''}`;
  const last = rounds[rounds.length - 1];
  const lastKeys = new Set(last?.issues.map(keyOf));
  const issues = [];
  const seen = new Set();
  for (const round of last?.status === 'degraded' ? [] : rounds) {
    for (const it of round.issues) {
      const k = keyOf(it);
      if (!seen.has(k)) {
        seen.add(k);
        issues.push(it);
      }
    }
  }
  const rows = issues
    .map((it, index) => {
      const fixed = !lastKeys.has(keyOf(it));
      const status = fixed
        ? badgeHtml('pass', '已修复')
        : badgeHtml('fail', '未修复');
      return (
        `<tr${index >= INITIAL_TABLE_ROWS ? ' hidden' : ''} data-status="${fixed ? 'fixed' : 'unfixed'}"><td><code>${esc(rel(it.file))}</code></td>` +
        `<td>${esc(it.line ?? '?')}:${esc(it.column ?? '?')}</td>` +
        `<td>${esc(it.rule || '?')}</td><td>${esc(it.severity || '')}</td>` +
        `<td>${esc(shortResultText(it.message, 200) || '—')}</td><td>${status}</td></tr>`
      );
    })
    .join('');
  const statusFilter = tableStatusFilter('lint-issues', '筛选修复状态', [['fixed', '已修复'], ['unfixed', '未修复']]);
  return (
    `<div class="table-scroll"><table id="lint-issues" class="lint-issues"><thead><tr><th>文件</th><th>位置</th><th>规则</th><th>级别</th><th>消息</th><th>修复状态 ${statusFilter}</th></tr></thead><tbody>${rows}${emptyTableRow(6, Boolean(rows))}</tbody></table></div>` +
    tableExpansionControls('lint-issues', issues.length, '个问题')
  );
}

function prepareApiReport(runDir, outDir, reportFile) {
  const fileName = path.basename(reportFile || '');
  const source = fileName ? path.join(runDir, 'api', fileName) : '';
  let download = '';
  if (source && outDir && fs.statSync(source, { throwIfNoEntry: false })?.isFile()) {
    const destDir = path.join(outDir, 'api');
    fs.mkdirSync(destDir, { recursive: true });
    fs.copyFileSync(source, path.join(destDir, fileName));
    download = `api/${encodeURIComponent(fileName)}`;
  }
  return { source, fileName, download };
}

/** file:// 场景的可靠下载脚本：download 属性在 file:// 下被浏览器忽略，需经 Blob 触发另存为。 */
const BLOB_DOWNLOAD_JS =
  '<scr' +
  'ipt>function qvBlobDownload(a){try{' +
  'var s=document.getElementById(a.getAttribute("data-b64-id")).textContent,t=atob(s),u=new Uint8Array(t.length);' +
  'for(var i=0;i<t.length;i++){u[i]=t.charCodeAt(i)}' +
  'var b=new Blob([u],{type:a.getAttribute("data-type")});var l=URL.createObjectURL(b);' +
  'a.href=l;a.download=a.getAttribute("data-name");' +
  'setTimeout(function(){URL.revokeObjectURL(l)},5000)}catch(e){}return true}</scr' +
  'ipt>';

/**
 * 生成下载胶囊与内嵌 base64 块：小文件内嵌保证 file:// 下点击即下载；
 * 源文件不可读或超过 2MB 时回退普通 download 链接（HTTP 场景属性本就生效）。
 * 返回 { pill, embed }——embed 需与 BLOB_DOWNLOAD_JS 一并输出。
 */
function blobDownloadPill(label, href, fileName, mimeType, sourcePath, embedId) {
  let b64 = '';
  try {
    const raw = fs.readFileSync(sourcePath);
    if (raw.length > 0 && raw.length <= 2 * 1024 * 1024) {
      b64 = raw.toString('base64');
    }
  } catch {
    /* 回退普通链接 */
  }
  const attrs = b64
    ? ` onclick="return qvBlobDownload(this)" data-b64-id="${esc(embedId)}"` +
      ` data-name="${esc(fileName)}" data-type="${esc(mimeType)}"`
    : '';
  return {
    pill: `<a class="pill" href="${esc(href)}" download${attrs}>${label}</a>`,
    embed: b64 ? `<script type="text/plain" id="${esc(embedId)}">${b64}</script>` : '',
  };
}

function lintPageBody(facts, runDir, projectRoot, outDir, status) {
  const api = facts.api;
  const showLint = !isUnexecuted(facts.lint.final);
  const showApi = !isUnexecuted(api.status);
  const parts = [
    `<div class="top"><div class="title-line"><h1>静态检查</h1></div>` +
      `<div>${stageBadge(status)}</div></div>`,
    lintSummaryCard(facts, status, showLint, showApi),
  ];
  if (showLint) {
    parts.push(
      `<details class="scan-process"><summary><h2>CodeLinter扫描与修复结果</h2>` +
        `</summary><div>${lintRulesSection(projectRoot)}${lintMergedIssuesTable(facts.lint.rounds, projectRoot)}</div></details>`
    );
  }
  if (!showApi) return parts.join('\n');

  const artifact = prepareApiReport(runDir, outDir, api.reportFile);
  const download = artifact.download
    ? blobDownloadPill('下载 JSON', artifact.download, artifact.fileName, 'application/json', artifact.source, 'api-records-b64')
    : { pill: '—', embed: '' };
  const report = artifact.source ? readJsonSafe(artifact.source) : null;
  const records = Array.isArray(report?.records) ? report.records.filter((record) => record && typeof record === 'object') : [];
  const rows = records.map((record, i) =>
    `<tr${i >= INITIAL_TABLE_ROWS ? ' hidden' : ''}><td>${esc(record.changeType || '—')}</td>` +
    `<td>${esc(shortResultText(record.title, 160) || '—')}</td><td><code>${esc(record.codeLocation || '—')}</code></td>` +
    `<td>${esc(record.changedInSdk || '—')}</td></tr>`
  ).join('');
  const versions = api.status === 'ok' && (api.source || api.target)
    ? `<code>${esc(api.source || '—')}</code> → <code>${esc(api.target || '—')}</code>` : '—';
  parts.push(
    `<details class="scan-process" id="api"><summary><h2>API 变更扫描结果</h2></summary><div>` +
    `<div class="kv"><div class="k">结论</div><div>${stageBadge(api.status)}</div>` +
    `<div class="k">版本范围</div><div>${versions}</div><div class="k">清单下载</div><div>${download.pill}</div></div>` +
    `<div class="table-scroll"><table id="api-table"><thead><tr><th>类型</th><th>标题</th><th>位置</th><th>变更版本</th></tr></thead><tbody>${rows || emptyTableRow(4)}</tbody></table></div>` +
    tableExpansionControls('api-table', records.length) +
    (download.embed ? download.embed + BLOB_DOWNLOAD_JS : '') + '</div></details>'
  );
  return parts.join('\n');
}

/** 从构建日志提取步骤状态、构建产物、签名状态和诊断计数。 */
function buildStepsFromLog(runDir, logPath) {
  let text = '';
  try {
    text = fs.readFileSync(path.join(runDir, logPath), 'utf8');
  } catch {
    return null;
  }
  if (!text) {
    return null;
  }
  const clean = text.replace(/\u001b\[\d+m/g, '');
  const stepLabel = { Running: '执行', Skipped: '跳过' };
  const ohpm = clean.match(/^\[ohpm install\] (Running|Skipped)\b/m)?.[1];
  const sync = clean.match(/^\[hvigor sync\] (Running|Skipped)\b/m)?.[1];
  const build = clean.match(/\bBUILD (SUCCESSFUL|FAILED)\b/)?.[1];
  const buildStatus = { SUCCESSFUL: '成功', FAILED: '失败' }[build] ||
    (/^\[hvigor build\] Running\b/m.test(clean) ? '执行' : '');
  const steps = ohpm || sync || buildStatus
    ? `ohpm install：${stepLabel[ohpm] || '—'} → hvigor sync：${stepLabel[sync] || '—'} → hvigor build：${buildStatus || '—'}`
    : '—';
  const hap =
    (clean.match(/Build artifacts:\s*\n\s+(\S+\.hap)/) || [])[1] || '';
  const compileResult = clean.match(
    /COMPILE RESULT:FAIL\s*\{ERROR:(\d+)\s+WARN:(\d+)\}/
  );
  return {
    steps,
    hap,
    unsignedWarn: /Will skip sign/.test(clean),
    errorCount: compileResult ? Number(compileResult[1]) : null,
    warningCount: compileResult ? Number(compileResult[2]) : null,
  };
}

function buildCheckSection(id, title, body) {
  return (
    `<details class="scan-process" id="${id}"><summary><h2>${title}</h2></summary>` +
    `<div>${body}</div></details>`
  );
}

function deploySection(facts, runDir, projectRoot) {
  const dep = facts.deploy;
  const lastAttempt = facts.build.attempts[facts.build.attempts.length - 1];
  const buildInfo = lastAttempt
    ? buildStepsFromLog(runDir, lastAttempt.logPath)
    : null;
  const relHap =
    buildInfo && buildInfo.hap ? path.relative(projectRoot, buildInfo.hap) : '';
  const artifact = relHap && !relHap.startsWith('..') ? relHap : '—';
  const device =
    dep.device || (dep.summaryPath && dep.final !== 'skipped' ? '未指定（使用默认设备）' : '—');
  const duration = Number.isFinite(dep.durationS) ? `${dep.durationS}s` : '—';
  const steps = [
    '安装 HAP',
    '启动应用',
    '冒烟测试',
  ]
    .map(
      (title, i) =>
        `<div class="deploy-step"><div><span class="step-no">${i + 1}</span>` +
        `<strong>${title}</strong></div></div>`
    )
    .join('');
  return buildCheckSection('deploy-result', '部署结果',
    `<div class="kv">` +
    `<div class="k">执行命令</div><div><code>${dep.final === 'skipped' ? '—' : esc(dep.command)}</code></div>` +
    `<div class="k">目标设备</div><div><code>${esc(device)}</code></div>` +
    `<div class="k">执行耗时</div><div>${esc(duration)}</div>` +
    `<div class="k">部署产物</div><div><code>${esc(artifact)}</code></div>` +
    `<div class="k">整体验证结论</div><div>${stageBadge(dep.final)}</div></div>` +
    `<h3>验证流程</h3><div class="deploy-flow">${steps}</div>`
  );
}

function summaryStatus(status, caption) {
  const colorClass = status === 'FAIL' ? ' fail' : '';
  return `<div class="ui-pass-rate"><span class="num${colorClass}">${esc(status)}</span>` +
    `<span class="caption">${esc(caption)}</span></div>`;
}

function buildSummaryCard(facts) {
  const attempts = facts.build.attempts;
  const totalDuration = attempts.length
    ? `${attempts.reduce((sum, a) => sum + a.durationS, 0)}s`
    : '—';
  const finalText = stageStatus(facts.build.final);
  const metric = (cls, num, title, caption = '') =>
    `<div class="ui-metric ${cls}"><span class="num">${num}</span><strong>${title}</strong>` +
    (caption ? `<span class="caption">${caption}</span>` : '') + '</div>';
  return (
    `<div class="card"><div class="ui-summary-head"><div><h2>汇总</h2></div>` +
    `${summaryStatus(finalText, '最终构建结果')}</div>` +
    `<div class="ui-metrics">${metric('', attempts.length || '—', '构建次数')}${metric('', totalDuration, '总耗时')}</div></div>`
  );
}

/** 构建结果：只看最终一次构建的状态与产物，不逐次展示；默认折叠。 */
function buildResultSection(runDir, projectRoot, facts) {
  const attempts = facts.build.attempts;
  const status = `<div class="k">最终状态</div><div>${stageBadge(facts.build.final)}</div>`;
  const last = attempts[attempts.length - 1];
  const info = last ? buildStepsFromLog(runDir, last.logPath) : null;
  const stepsText = info?.steps || '—';
  const relHap = info && info.hap ? path.relative(projectRoot, info.hap) : '';
  const artifact = relHap && !relHap.startsWith('..') ? relHap : '—';
  const attempt = last ? `第 ${last.n} / ${attempts.length} 次 · 耗时 ${last.durationS}s` : '—';
  const diagnostics = info?.errorCount != null ? `ERROR ${info.errorCount} / WARN ${info.warningCount}` : '—';
  const rows =
    `<div class="kv">${status}` +
    `<div class="k">构建轮次</div><div>${attempt}</div>` +
    `<div class="k">执行链路</div><div>${esc(stepsText)}</div>` +
    `<div class="k">构建产物</div><div><code>${esc(artifact)}</code></div>` +
    `<div class="k">签名提示</div><div>${info?.unsignedWarn ? '跳过签名' : '—'}</div>` +
    `<div class="k">编译诊断</div><div>${diagnostics}</div></div>`;
  return buildCheckSection('build-result', '构建结果', rows);
}

function buildPageBody(facts, runDir, projectRoot, status) {
  const parts = [
    `<div class="top"><div class="title-line"><h1>编译校验</h1></div>` +
      `<div>${stageBadge(status)}</div></div>`,
  ];
  parts.push(buildSummaryCard(facts));
  parts.push(buildResultSection(runDir, projectRoot, facts));
  return parts.join('\n');
}

/** story 名可读化：User Story N → 测试用例 N。 */
function storyTitle(story) {
  return String(story.story || story.id || '').replace(
    /^User Story\s*(\d+)/i,
    '测试用例 $1'
  );
}

function uiCaseSummary(story, entry) {
  const resultClass = entry.success || entry.outcome === 'passed'
    ? 'qv-summary-pass'
    : entry.outcome === 'incomplete' || (entry.failType && entry.failType !== 'verification_failed')
      ? 'qv-summary-warn'
      : 'qv-summary-fail';
  return (
    `<section class="qv-case-summary ${resultClass}"><h2>验证总结</h2>` +
    `<div class="kv"><div class="k">用例</div><div>${esc(storyTitle(story))}</div>` +
    `<div class="k">验证轮次</div><div>${entry.attempt || '—'}</div>` +
    `<div class="k">验证时间</div><div>${esc(timeHuman(entry.at))}</div>` +
    `<div class="k">结果</div><div>${verificationBadge(entry)}</div>` +
    `<div class="k">失败类型</div><div>${uiFailureType(entry)}</div>` +
    `<div class="k">验证记录 ID</div><div><code>${esc(entry.id || '—')}</code></div></div></section>`
  );
}

/** 用例报告页导航：仅每用例最终报告存在，切换按钮在用例间导航。 */
function uiCaseNavigation(reports, index) {
  const { story, entry } = reports[index];
  const targetButton = (report, direction) => {
    const previous = direction === 'previous';
    const label = previous ? '← 上一个用例' : '下一个用例 →';
    if (!report) {
      return `<span class="disabled">${label}</span>`;
    }
    const title = storyTitle(report.story);
    const text = previous
      ? `← 上一个用例（${title}）`
      : `下一个用例（${title}） →`;
    return `<a href="../../${qv.artifactDirName(report.story.id)}/attempt-${report.entry.attempt}/report.html">${esc(text)}</a>`;
  };
  const returnHref = `../../../${MAIN_REPORT_FILE}#ui`;
  const passed = entry.success === true || entry.outcome === 'passed';
  const incomplete = entry.outcome === 'incomplete' || (entry.failType && entry.failType !== 'verification_failed');
  const result = `<span class="qv-case-result ${passed ? 'qv-pass' : incomplete ? 'qv-warn' : 'qv-fail'}">${passed ? 'PASS' : incomplete ? 'INCOMPLETE' : 'FAIL'}</span>`;
  return (
    `<nav class="qv-case-nav" aria-label="测试用例报告导航">` +
    `<div class="qv-case-nav-back"><a href="${returnHref}">← 返回 UI 功能验证</a></div>` +
    `<div class="qv-case-nav-status">${result}<span class="qv-case-nav-position">` +
    `${esc(storyTitle(story))} · 用例 ${index + 1} / ${reports.length}</span></div>` +
    `<div class="qv-case-nav-switches">${targetButton(reports[index - 1], 'previous')}` +
    `${targetButton(reports[index + 1], 'next')}</div></nav>`
  );
}

function renderUiCaseReport(html, navigation, summary, story, entry, options) {
  const body = html.match(/<body[^>]*>([\s\S]*?)<\/body>/i);
  // These blocks contain free-form MCP diagnostics; Goal renders its structured verdict separately.
  const details = (body?.[1] ?? html)
    .replace(/<section class="report-note(?: verification-summary)?">[\s\S]*?<\/section>/g, '')
    .replace(/<details class="device-calls">[\s\S]*?<\/details>/g, '')
    .replace(/<div class="(?:nav-reason|recovery-note)">[\s\S]*?<\/div>/g, '')
    .replace(/<dt>状态说明<\/dt><dd>[\s\S]*?<\/dd>/g, '');
  if (!body) return `<style>${UI_CASE_NAV_CSS}</style>${navigation}${summary}${details}`;

  const styles = (html.slice(0, body.index).match(/<style[^>]*>[\s\S]*?<\/style>/gi) ?? []).join('\n');
  const content = `${styles}${navigation}${summary}${details}`;
  const title = `${storyTitle(story)} · 第 ${entry.attempt} 次验证`;
  return renderPage(title, 'ui', content, { prefix: '../../../', ...options });
}

function uiStageStatus(facts) {
  if (facts.ui.lane === 'blocked') return 'blocked';
  const selected = facts.goal && ['build+ui', 'build+ui-simplified'].includes(facts.goal.scope);
  if (facts.ui.lane !== 'visual') return selected ? 'not-run' : 'skipped';
  const attempted = facts.ui.stories.some((story) =>
    story.attempts > 0 || story.finalResultMissing || ['passed', 'failed'].includes(story.status));
  if (!attempted) return 'not-run';
  if (facts.ui.stories.some((s) => s.status === 'failed')) return 'failed';
  if (facts.ui.planKnown === false) return 'incomplete';
  if (facts.ui.stories.some((s) => s.status !== 'passed')) return 'incomplete';
  return 'passed';
}

function uiSummarySection(facts, uiExecuted) {
  const metric = (cls, num, title) =>
    `<div class="ui-metric ${cls}"><span class="num">${num}</span><strong>${title}</strong></div>`;
  const deployText = stageStatus(facts.deploy.final);
  const deployment = metric(deployText === '未执行' ? '' : deployText.toLowerCase(), deployText, '部署');
  const heading = '<div class="card"><div class="ui-summary-head"><div><h2>汇总</h2></div>';
  if (!uiExecuted) return `${heading}</div><div class="ui-metrics">${deployment}</div></div>`;
  const stories = facts.ui.stories;
  const hasCases = facts.ui.lane === 'visual' && stories.length > 0;
  const passed = stories.filter((s) => s.status === 'passed').length;
  const failed = stories.filter((s) => s.status === 'failed').length;
  const pending = stories.filter((s) => s.status === 'pending').length;
  const rateText = hasCases && facts.ui.planKnown !== false
    ? `${Math.round((passed / stories.length) * 100)}%` : '—';
  const count = (value) => hasCases ? value : '—';
  return (
    heading +
    `<div class="ui-pass-rate"><span class="num">${rateText}</span><span class="caption">用例通过率</span></div></div>` +
    `<div class="ui-metrics">${deployment}${metric('', count(stories.length), '总用例')}` +
    `${metric(hasCases ? 'pass' : '', count(passed), '通过用例')}` +
    `${metric(hasCases ? 'fail' : '', count(failed + pending), '未通过用例')}</div></div>`
  );
}

function uiDetailHref(outDir, story, entry) {
  const name = `ui/${qv.artifactDirName(story.id)}/attempt-${entry.attempt}/report.html`;
  return fs.lstatSync(path.join(outDir, name), { throwIfNoEntry: false })?.isFile() ? name : '';
}

function pruneUiReportPages(outDir, facts) {
  const uiRoot = path.join(outDir, 'ui');
  if (!fs.lstatSync(uiRoot, { throwIfNoEntry: false })?.isDirectory()) return;
  const keep = new Set();
  if (facts.ui.lane === 'visual') {
    for (const story of facts.ui.stories) {
      const entry = finalUiEntry(story);
      const href = entry && uiDetailHref(outDir, story, entry);
      if (href) keep.add(path.join(outDir, href));
    }
  }
  for (const story of fs.readdirSync(uiRoot, { withFileTypes: true })) {
    if (!story.isDirectory()) continue;
    const storyDir = path.join(uiRoot, story.name);
    for (const attempt of fs.readdirSync(storyDir, { withFileTypes: true })) {
      let file;
      if (attempt.isFile() && /^attempt-\d+\.html$/.test(attempt.name)) {
        file = path.join(storyDir, attempt.name);
      } else if (attempt.isDirectory() && /^attempt-\d+$/.test(attempt.name)) {
        file = path.join(storyDir, attempt.name, 'report.html');
      }
      if (file && !keep.has(file) && fs.lstatSync(file, { throwIfNoEntry: false })?.isFile()) fs.unlinkSync(file);
    }
  }
}

function uiPageBody(facts, outDir, status, runDir, projectRoot) {
  const visual = facts.ui.lane === 'visual';
  const uiExecuted = !isUnexecuted(status);
  const parts = [
    `<div class="top"><div class="title-line"><h1>UI 功能验证</h1></div>` +
      `<div>${stageBadge(status)}</div></div>`,
    uiSummarySection(facts, uiExecuted),
    deploySection(facts, runDir, projectRoot),
  ];
  if (!uiExecuted) return parts.join('\n');

  // 用例表格：默认 5 行，每次展开 +50；每行只链接最终一次验证报告
  const stories = visual ? facts.ui.stories : [];
  const totalStories = stories.length;
  const rows = stories
    .map((story, i) => {
      const lastEntry = finalUiEntry(story);
      const href = lastEntry && uiDetailHref(outDir, story, lastEntry);
      const reportLink = href
        ? `<a class="pill" href="${href}" title="${esc(storyTitle(story))} 第 ${lastEntry.attempt} 次验证报告">查看报告</a>`
        : `<span class="meta">${lastEntry ? '未生成' : '—'}</span>`;
      const failureType = story.finalResultMissing ? '本次最终 UI 验证结果未记录' : uiFailureType(lastEntry);
      const status = story.status === 'pending' ? 'incomplete' : story.status;
      const hidden = i >= INITIAL_TABLE_ROWS ? ' hidden' : '';
      return (
        `<tr${hidden} data-status="${esc(status)}"><td><b>${esc(storyTitle(story))}</b></td>` +
        `<td>${finalBadge(status)}</td>` +
        `<td>${story.attempts}</td>` +
        `<td>${failureType}</td>` +
        `<td>${reportLink}</td></tr>`
      );
    })
    .join('');
  const statusFilter = tableStatusFilter('ui-table', '筛选用例状态', [
    ['passed', 'PASS'], ['failed', 'FAIL'], ['incomplete', 'INCOMPLETE'],
  ]);
  parts.push(
    `<details class="scan-process"><summary><h2>测试用例</h2>` +
      `</summary><div><div class="table-scroll"><table id="ui-table"><thead><tr><th>用例</th><th>状态 ${statusFilter}</th><th>验证次数</th><th>失败类型</th><th>最终报告</th></tr></thead><tbody>${rows}${emptyTableRow(5, Boolean(rows))}</tbody></table></div>` +
      `${tableExpansionControls('ui-table', totalStories, '个用例')}</div></details>`
  );
  return parts.join('\n');
}

function gitChanges(projectRoot) {
  const scope = ['--', '.', ':(exclude).deveco-cli/runs', ':(exclude).deveco-cli/reports'];
  const git = (args, options = {}) => qv.run('git', ['-C', projectRoot, ...args], { timeoutMs: 30 * 1000, ...options });
  const status = git(['status', '--short', '--untracked-files=all', ...scope]);
  if (status.code !== 0) return null;
  const head = git(['rev-parse', '--verify', '--quiet', 'HEAD']);
  const base = (head.code === 0 ? head : git(['hash-object', '-t', 'tree', '--stdin'], { input: '' })).stdout.trim();
  const diffArgs = ['diff', '--relative', '--no-ext-diff', '--no-textconv'];
  const numstat = git([...diffArgs, '--numstat', base, ...scope]);
  const diff = git([...diffArgs, base, ...scope], {
    timeoutMs: 60 * 1000,
  });
  const full = diff.code === 0 ? diff.stdout || '' : '';
  const previewLimit = 200 * 1024;
  return {
    status: (status.stdout || '').trim(),
    numstat: (numstat.stdout || '').trim(),
    full: full.slice(0, previewLimit),
    preview: diff.code !== 0 ? '不可读' : full.length > previewLimit ? '已截断' : '完整',
  };
}

function uxElapsed(ms) {
  if (!Number.isFinite(ms) || ms <= 0) {
    return '—';
  }
  const seconds = Math.round(ms / 1000);
  if (seconds < 60) {
    return `${seconds}s`;
  }
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) {
    return `${minutes}m${seconds % 60}s`;
  }
  return `${Math.floor(minutes / 60)}h${minutes % 60}m`;
}

function prepareUxArtifacts(ux, outDir) {
  const analysis = ux.analysis || emptyUxAnalysis();
  const prepared = { zip: '', json: '', zipSource: '', jsonSource: '', issues: [] };
  const destDir = path.join(outDir, 'ux-report');
  const ensureDir = () => fs.mkdirSync(destDir, { recursive: true });
  if (analysis.reportZip && fs.existsSync(analysis.reportZip)) {
    ensureDir();
    fs.copyFileSync(analysis.reportZip, path.join(destDir, 'report.zip'));
    prepared.zip = 'ux-report/report.zip';
    prepared.zipSource = analysis.reportZip;
  }
  if (analysis.reportJson && fs.existsSync(analysis.reportJson)) {
    ensureDir();
    fs.copyFileSync(analysis.reportJson, path.join(destDir, 'result.json'));
    prepared.json = 'ux-report/result.json';
    prepared.jsonSource = analysis.reportJson;
  }
  prepared.issues = analysis.issues.map((issue) => ({
    ...issue,
    details: (Array.isArray(issue.details) ? issue.details : []).map(
      (detail) => {
        const next = { ...detail };
        const source = detail.screenshot
          ? path.isAbsolute(detail.screenshot)
            ? detail.screenshot
            : path.resolve(path.dirname(analysis.reportJson), detail.screenshot)
          : '';
        if (source && fs.existsSync(source)) {
          const shotsDir = path.join(destDir, 'screenshots');
          fs.mkdirSync(shotsDir, { recursive: true });
          const name = path.basename(source);
          fs.copyFileSync(source, path.join(shotsDir, name));
          next.reportScreenshot = `ux-report/screenshots/${encodeURIComponent(name)}`;
        }
        return next;
      }
    ),
  }));
  return prepared;
}

function uxSceneStats(ux) {
  const analysis = ux.analysis || emptyUxAnalysis();
  const names = [
    ...new Set([
      ...analysis.scenes,
      ...analysis.issues.map((i) => String(i.scene || '未知场景')),
    ]),
  ];
  return names.map((scene) => {
    const issues = analysis.issues.filter(
      (i) => String(i.scene || '未知场景') === scene
    );
    const failed = uxIssueCount(issues.filter((i) => i.result === 'failed'));
    const unexecuted = issues.filter((i) => i.result === 'unexecuted');
    const reason =
      failed > 0
        ? `发现 ${failed} 个问题`
        : unexecuted.length > 0
          ? String(
              (unexecuted[0].details &&
                unexecuted[0].details[0] &&
                unexecuted[0].details[0].errorMsg) ||
                '当前设备未执行该场景'
            )
          : '本场景未报告异常';
    const notApplicable =
      failed === 0 &&
      unexecuted.length > 0 &&
      /not supported|不支持|only supports|条件不符|不适用/i.test(reason);
    const status =
      failed > 0
        ? 'issues'
        : notApplicable
          ? 'not-applicable'
          : unexecuted.length > 0
            ? 'unexecuted'
            : 'passed';
    return {
      scene,
      failed,
      status,
    };
  });
}

function uxOverviewCard(ux) {
  const analysis = ux.analysis || emptyUxAnalysis();
  const stats = uxSceneStats(ux);
  const applicable = stats.filter((s) => s.status !== 'not-applicable');
  const executed = applicable.filter((s) => s.status !== 'unexecuted').length;
  const recorded = ux.status === 'ok' || stats.length > 0;
  const metric = (cls, num, title, caption = '') =>
    `<div class="ui-metric ${cls}"><span class="num">${num}</span><strong>${title}</strong>` +
    (caption ? `<span class="caption">${caption}</span>` : '') + '</div>';
  return (
    `<div class="card"><div class="ui-summary-head"><div><h2>汇总</h2></div>` +
    `<div class="ui-pass-rate"><span class="num">${uxElapsed(ux.elapsedMs)}</span><span class="caption">检测耗时</span></div></div>` +
    `<div class="ui-metrics">` +
    metric(recorded ? 'pass' : '', recorded ? executed : '—', '已执行场景', '') +
    metric(
      analysis.report ? (analysis.issueCount > 0 ? 'warn' : 'pass') : '',
      analysis.report ? analysis.issueCount : '—',
      '发现问题',
      ''
    ) +
    metric('', recorded ? analysis.actionCount : '—', '操作记录', '') +
    `</div></div>`
  );
}

function uxExecutionSummary(ux) {
  const analysis = ux.analysis || emptyUxAnalysis();
  const deviceArg = ux.device ? ` --device ${ux.device}` : '';
  const reportStatus = analysis.report
    ? 'ok'
    : ux.status === 'ok'
      ? 'degraded'
      : 'not-run';
  const rows = [
    ['环境初始化', 'devecocli verify appanalyzer init', ux.initStatus],
    ['应用调起与冒烟', `devecocli run --skip-build${deviceArg}`, ux.runStatus],
    ['UX 场景检测', `devecocli verify appanalyzer${deviceArg}`, ux.status],
    [
      '报告生成',
      '生成 result.json 和 report.zip',
      reportStatus,
    ],
  ]
    .map(
      ([title, command, status]) =>
        `<tr><td>${title}</td><td><code class="ux-command">${esc(command)}</code></td><td>${stageBadge(isUnexecuted(ux.status) ? ux.status : status)}</td></tr>`
    )
    .join('');
  return `<h3>执行摘要</h3><table><tr><th>阶段</th><th>执行命令 / 动作</th><th>结果</th></tr>${rows}</table>`;
}

/** 检测信息 kv（bundleName / 设备 / 报告时间），随流程卡展示。 */
function uxInfoKv(ux) {
  const analysis = ux.analysis || emptyUxAnalysis();
  const report = analysis.report || {};
  const deviceInfo = report.deviceInfo || {};
  return (
    `<div class="kv"><div class="k">bundleName</div><div><code>${esc(report.bundleName || ux.bundleName || '—')}</code></div>` +
    `<div class="k">目标设备</div><div><code>${esc(ux.device || deviceInfo.deviceId || '—')}</code></div>` +
    `<div class="k">设备型号</div><div>${esc(deviceInfo.deviceModel || '—')}</div>` +
    `<div class="k">API 版本</div><div>${esc(deviceInfo.apiVersion ?? '—')}</div>` +
    `<div class="k">报告时间</div><div>${esc(timeHuman(report.generateTime || ux.at || '') || '—')}</div></div>`
  );
}

function uxArtifactLinks(artifacts) {
  const embeds = [];
  const download = (href, name, type, source, id) => {
    if (!href) return '—';
    const dl = blobDownloadPill('下载', href, name, type, source, id);
    if (dl.embed) {
      embeds.push(dl.embed);
    }
    return dl.pill;
  };
  const zip = download(artifacts.zip, 'report.zip', 'application/zip', artifacts.zipSource, 'ux-report-zip-b64');
  const json = download(artifacts.json, 'result.json', 'application/json', artifacts.jsonSource, 'ux-result-json-b64');
  return (
    `<div class="kv"><div class="k">报告包</div><div>${zip}</div>` +
    `<div class="k">检测结果 JSON</div><div>${json}</div></div>` +
    (embeds.length > 0 ? `${embeds.join('\n')}\n${BLOB_DOWNLOAD_JS}` : '')
  );
}

function uxExecutionCard(ux, artifacts) {
  return (
    `<details class="scan-process"><summary><h2>检测流程</h2>` +
    `</summary>` +
    `<div>${uxExecutionSummary(ux)}${uxInfoKv(ux)}${uxArtifactLinks(artifacts)}</div></details>`
  );
}

/** AppAnalyzer 场景名 → 中文（未收录时原样展示）。 */
const UX_SCENE_NAMES = {
  Truncation: '文本截断检测',
  'Large Image': '大图片检测',
  'White Space': '留白检测',
  'Avoid Area': '避让区域检测',
  Foundation: '基础规范检测',
  'Touch Target': '触控目标检测',
  Contrast: '对比度检测',
  'Text Scaling': '文字缩放检测',
  'Keyboard Overlap': '键盘遮挡检测',
  'Scroll Boundary': '滚动边界检测',
  'Empty State': '空状态检测',
  'Focus Order': '焦点顺序检测',
  'Motion Reduction': '减少动态效果检测',
  Localization: '本地化检测',
  'Split Screen': '分屏检测',
  Landscape: '横屏检测',
  'Dark Mode': '深色模式检测',
  'Offline State': '离线状态检测',
  'Loading Behavior': '加载行为检测',
};

function uxSceneName(scene) {
  return UX_SCENE_NAMES[scene] || scene;
}

/** 场景结果表：不适用场景不展示。 */
function uxSceneCard(ux, scenePages) {
  const stats = uxSceneStats(ux).filter((s) => s.status !== 'not-applicable');
  const rows = stats
    .map((stat) => {
      const result =
        stat.status === 'issues'
          ? badgeHtml('warn', '发现问题')
          : stat.status === 'unexecuted'
            ? finalBadge('skipped')
            : badgeHtml('pass', '已执行');
      const reportLink = scenePages.get(stat.scene)
        ? `<a class="pill" href="${scenePages.get(stat.scene)}" title="${esc(uxSceneName(stat.scene))} · 检测报告">查看检测报告</a>`
        : '<span class="meta">—</span>';
      return (
        `<tr><td><b>${esc(uxSceneName(stat.scene))}</b></td>` +
        `<td>${result}</td>` +
        `<td>${stat.status === 'unexecuted' ? '—' : stat.failed}</td>` +
        `<td>${reportLink}</td></tr>`
      );
    })
    .join('') || emptyTableRow(4);
  return (
    `<details class="scan-process" id="ux-scene-results"><summary><h2>场景检测结果</h2>` +
    `</summary>` +
    `<div><div class="table-scroll"><table><tr><th>场景</th><th>状态</th><th>问题数</th><th>报告</th></tr>${rows}</table></div></div></details>`
  );
}

function uxSceneFile(scene) {
  return `scene-${qv.safeDirName(scene)}.html`;
}

function uxSceneNavigation(groups, index) {
  const group = groups[index];
  const previous =
    index > 0
      ? `<a href="${uxSceneFile(groups[index - 1].scene)}">← 上一个场景</a>`
      : '<span class="disabled">← 上一个场景</span>';
  const next =
    index + 1 < groups.length
      ? `<a href="${uxSceneFile(groups[index + 1].scene)}">下一个场景 →</a>`
      : '<span class="disabled">下一个场景 →</span>';
  return (
    `<nav class="qv-case-nav" aria-label="UX 场景报告导航"><div class="qv-case-nav-back"><a href="../${MAIN_REPORT_FILE}#ux">← 返回 UX 规范检测</a></div>` +
    `<div class="qv-case-nav-status"><span class="qv-case-result qv-warn">发现问题</span>` +
    `<span class="qv-case-nav-position">${esc(uxSceneName(group.scene))} · ${uxIssueCount(group.issues)} 个问题</span></div>` +
    `<div class="qv-case-nav-switches">${previous}${next}</div></nav>`
  );
}

/** 单个问题卡：对齐 UI 引擎报告的 tl-node/tl-card 版式（编号头部可折叠）。 */
function uxSceneIssueCard(issue, index) {
  const detail =
    Array.isArray(issue.details) && issue.details[0] ? issue.details[0] : {};
  const location = Array.isArray(detail.location)
    ? detail.location.join(', ')
    : '';
  const screenshot = detail.reportScreenshot
    ? String(detail.reportScreenshot).replace(/^ux-report\//, '')
    : '';
  const shot = screenshot
    ? `<div class="shots"><a href="${screenshot}"><img src="${screenshot}" alt="UX 问题截图" loading="lazy"></a></div>`
    : '—';
  return (
    `<div class="ux-issue-card" id="ux-issue-${index + 1}">` +
    `<div class="ux-issue-header" onclick="uxToggle(${index + 1})">` +
    `<span class="ux-issue-num">#${index + 1}</span>` +
    `<span class="ux-issue-title">${esc(issue.ruleName || '未命名规则')}</span>` +
    `<span class="ux-issue-status">发现问题 · 操作 #${esc(issue.testSeq ?? '—')}</span>` +
    `<span class="ux-issue-arrow">▾</span></div>` +
    `<div class="ux-issue-body"><div class="kv">` +
    `<div class="k">页面 / 状态</div><div><code>${esc(issue.page || '—')}</code> · ${esc(detail.pageState || '—')}</div>` +
    `<div class="k">组件</div><div>${esc(detail.componentType || '—')}${detail.componentId !== undefined ? `（ID ${esc(detail.componentId)}）` : ''}</div>` +
    `<div class="k">问题属性</div><div><code>${esc(detail.issueAttribute || '—')}</code></div>` +
    `<div class="k">位置</div><div><code>${location ? `[${esc(location)}]` : '—'}</code></div>` +
    `<div class="k">问题描述</div><div class="ux-error">${esc(shortResultText(detail.errorMsg, 240) || '—')}</div>` +
    `<div class="k">截图</div><div>${shot}</div></div></div></div>`
  );
}

function uxSceneReportBody(ux, groups, index) {
  const analysis = ux.analysis || emptyUxAnalysis();
  const group = groups[index];
  const at =
    analysis.report && analysis.report.generateTime
      ? analysis.report.generateTime
      : ux.at;
  const displayIssues = expandUxIssues(group.issues);
  // 点击导航项高亮并单显对应问题卡。
  const navItems = displayIssues
    .map((issue, issueIndex) => {
      return (
        `<a class="ux-nav-item" href="#ux-issue-${issueIndex + 1}" onclick="uxNav(${issueIndex})">` +
        `<span class="ux-nav-dot"></span><span class="ux-nav-num">${issueIndex + 1}</span>` +
        `<span class="ux-nav-title">${esc(issue.ruleName || '未命名规则')}</span></a>`
      );
    })
    .join('');
  const issues = displayIssues
    .map((issue, issueIndex) => uxSceneIssueCard(issue, issueIndex))
    .join('');
  const script =
    '<script>\n' +
    'function uxToggle(i){document.getElementById("ux-issue-"+i).classList.toggle("collapsed")}\n' +
    'function uxNav(i){document.querySelectorAll(".ux-nav-item").forEach(function(el,idx){el.classList.toggle("active",idx===i)});document.querySelectorAll(".ux-issue-card").forEach(function(el,idx){el.style.display=idx===i?"":"none"})}\n' +
    '</scr' +
    'ipt>';
  return (
    uxSceneNavigation(groups, index) +
    `<section class="qv-case-summary qv-summary-warn"><h2>检测总结</h2>` +
    `<div class="kv"><div class="k">场景</div><div>${esc(uxSceneName(group.scene))}</div>` +
    `<div class="k">问题数</div><div>${displayIssues.length}</div>` +
    `<div class="k">报告时间</div><div>${esc(timeHuman(at))}</div></div></section>` +
    `<div class="ux-scene-layout"><aside class="ux-issue-sidebar"><h2>问题导航</h2>` +
    `<nav>${navItems}</nav></aside><div class="ux-scene-content">${issues}</div></div>` +
    script
  );
}

function generateUxScenePages(ux, artifacts, outDir, options) {
  const groups = [];
  for (const issue of artifacts.issues.filter(
    (item) => item.result === 'failed'
  )) {
    const scene = String(issue.scene || '未知场景');
    let group = groups.find((item) => item.scene === scene);
    if (!group) {
      group = { scene, issues: [] };
      groups.push(group);
    }
    group.issues.push(issue);
  }
  // 场景页导航顺序与场景结果表一致：按 AppAnalyzer 检测场景顺序排列（Truncation → … → Foundation），
  // 否则「上一个/下一个」按钮会与用户在表格中看到的顺序相反。
  const sceneOrder = new Map(
    uxSceneStats(ux).map((stat, i) => [stat.scene, i])
  );
  groups.sort(
    (a, b) =>
      (sceneOrder.get(a.scene) ?? sceneOrder.size) -
      (sceneOrder.get(b.scene) ?? sceneOrder.size)
  );
  const destDir = path.join(outDir, 'ux-report');
  fs.mkdirSync(destDir, { recursive: true });
  for (const file of fs
    .readdirSync(destDir)
    .filter((f) => /^(issue-\d+|scene-.+)\.html$/.test(f))) {
    fs.unlinkSync(path.join(destDir, file));
  }
  const pages = new Map();
  groups.forEach((group, index) => {
    const body = uxSceneReportBody(ux, groups, index);
    const html = renderPage(
      `${uxSceneName(group.scene)} · 检测报告`,
      'ux',
      body,
      {
        prefix: '../',
        ...options,
      }
    );
    const file = uxSceneFile(group.scene);
    fs.writeFileSync(path.join(destDir, file), html, 'utf8');
    pages.set(group.scene, `ux-report/${file}`);
  });
  return pages;
}

/** UX 页：展示 AppAnalyzer 执行过程、场景覆盖与发现的问题。 */
function uxPageBody(facts, outDir, status) {
  const ux = facts.ux || {};
  const artifacts = prepareUxArtifacts(ux, outDir);
  const scenePages = generateUxScenePages(
    ux,
    artifacts,
    outDir,
    pageOptions(facts)
  );
  const parts = [
    `<div class="top"><div class="title-line"><h1>UX 规范检测</h1></div>` +
      `<div>${stageBadge(status)}</div></div>`,
  ];
  parts.push(uxOverviewCard(ux), uxExecutionCard(ux, artifacts), uxSceneCard(ux, scenePages));
  return parts.join('\n');
}

function parseNumstat(text) {
  const files = new Map();
  for (const line of String(text || '').split(/\r?\n/)) {
    const m = line.match(/^(\d+|-)\t(\d+|-)\t(.+)$/);
    if (!m) {
      continue;
    }
    files.set(m[3], {
      path: m[3],
      add: m[1] === '-' ? 0 : Number(m[1]),
      del: m[2] === '-' ? 0 : Number(m[2]),
      lines: [],
      hunks: 0,
    });
  }
  return files;
}

function parseUnifiedDiff(text) {
  const files = new Map();
  const sections = String(text || '')
    .split(/(?=^diff --git )/m)
    .filter((s) => s.startsWith('diff --git '));
  for (const section of sections) {
    const lines = section.split(/\r?\n/);
    const oldLine = lines.find((l) => l.startsWith('--- ')) || '';
    const newLine = lines.find((l) => l.startsWith('+++ ')) || '';
    const clean = (line) =>
      line.replace(/^[+-]{3}\s+/, '').replace(/^[ab]\//, '');
    const path =
      newLine && !newLine.includes('/dev/null')
        ? clean(newLine)
        : clean(oldLine);
    if (!path) {
      continue;
    }
    const start = lines.findIndex((l) => l.startsWith('@@'));
    const content = start >= 0 ? lines.slice(start) : [];
    const add = content.filter(
      (l) => l.startsWith('+') && !l.startsWith('+++')
    ).length;
    const del = content.filter(
      (l) => l.startsWith('-') && !l.startsWith('---')
    ).length;
    files.set(path, {
      path,
      add,
      del,
      lines: content,
      hunks: content.filter((l) => l.startsWith('@@')).length,
    });
  }
  return files;
}

function changeGroup(path) {
  if (/\.ets$/i.test(path)) {
    return 'ArkTS（.ets）';
  }
  if (/\.json5?$/i.test(path)) {
    return '配置文件（JSON / JSON5）';
  }
  if (/\.ts$/i.test(path)) {
    return 'TypeScript（.ts）';
  }
  return '其他文件';
}

function diffPreview(entry) {
  if (!entry.lines || entry.lines.length === 0) {
    return '<div class="diff-note">此文件没有可预览的差异。</div>';
  }
  const lines = entry.lines
    .slice(0, 250)
    .map((line) => {
      const cls = line.startsWith('@@')
        ? 'hunk'
        : line.startsWith('+') && !line.startsWith('+++')
          ? 'add'
          : line.startsWith('-') && !line.startsWith('---')
            ? 'del'
            : 'meta';
      return `<div class="diff-line ${cls}">${esc(line)}</div>`;
    })
    .join('');
  const truncated = entry.lines.length > 250
    ? `<div class="diff-note">仅预览前 250 行，本文件共有 ${entry.lines.length} 行差异内容。</div>` : '';
  return `<div class="diff-preview">${lines}</div>${truncated}`;
}

const CHANGE_FILTER_SCRIPT = `<script>
(() => {
  const input = document.getElementById('change-filter');
  if (!input) return;
  const groups = input.closest('.card').querySelectorAll('.change-group');
  input.addEventListener('input', () => {
    const query = input.value.trim().toLowerCase();
    for (const group of groups) {
      let hasMatch = false;
      for (const file of group.querySelectorAll('.change-file')) {
        const matches = file.dataset.path.includes(query);
        file.hidden = !matches;
        hasMatch ||= matches;
      }
      group.hidden = !hasMatch;
      if (query && hasMatch) group.open = true;
    }
  });
})();
</script>`;

function renderChanges(g) {
  const available = Boolean(g);
  g = g || { status: '', numstat: '', full: '' };
  const entries = parseNumstat(g.numstat);
  for (const [path, diff] of parseUnifiedDiff(g.full)) {
    const current = entries.get(path) || { path, add: diff.add, del: diff.del };
    entries.set(path, {
      ...current,
      ...diff,
      add: current.add,
      del: current.del,
    });
  }
  const files = [...entries.values()].sort((a, b) =>
    a.path.localeCompare(b.path)
  );
  const added = files.reduce((sum, f) => sum + f.add, 0);
  const deleted = files.reduce((sum, f) => sum + f.del, 0);
  const untracked = String(g.status || '')
    .split(/\r?\n/)
    .filter((l) => l.startsWith('??'))
    .map((l) => l.slice(3));
  const metric = (cls, num, title, caption = '') =>
    `<div class="ui-metric ${cls}"><span class="num">${num}</span><strong>${title}</strong>` +
    (caption ? `<span class="caption">${caption}</span>` : '') + '</div>';
  const groups = [
    'ArkTS（.ets）',
    '配置文件（JSON / JSON5）',
    'TypeScript（.ts）',
    '其他文件',
  ];
  const groupCard = (name, files) =>
    `<details class="change-group"><summary><h2>${name}（${files.length}）</h2></summary>` +
    `<div class="change-group-body">${files.join('')}</div></details>`;
  let firstFile = true;
  const trackedGroups = groups.map((group) => {
    const cards = files.filter((entry) => changeGroup(entry.path) === group).map((entry) => {
      const open = firstFile ? ' open' : '';
      firstFile = false;
      const added = entry.add === null ? '—' : `+${entry.add}`;
      const deleted = entry.del === null ? '—' : `-${entry.del}`;
      const hunks = entry.hunks === undefined ? '—' : `${entry.hunks} 个片段`;
      return `<details class="change-file" data-path="${esc(entry.path.toLowerCase())}"${open}><summary><code>${esc(entry.path)}</code>` +
        `<span class="change-stats"><span class="diff-add">${added}</span><span class="diff-del">${deleted}</span></span>` +
        `<span class="meta">${hunks}</span></summary>${diffPreview(entry)}</details>`;
    });
    return cards.length ? groupCard(group, cards) : '';
  }).join('');
  const untrackedGroup = untracked.length ? groupCard('未跟踪', untracked.map((file) =>
    `<div class="change-file change-untracked" data-path="${esc(file.toLowerCase())}"><code>${esc(file)}</code>` +
    '<span class="meta">未纳入 git diff</span></div>'
  )) : '';
  const previewNote = { 已截断: '差异预览已截断。', 不可读: 'Git 差异内容不可读。' }[g.preview];
  const empty = available ? 'git 工作区无改动。' : '未获取 Git 变更记录。';
  return (
    `<div class="card"><h2>变更概览</h2><div class="ui-metrics">` +
    `${metric('', available ? files.length : '—', '变更文件', '')}${metric('pass', available ? `+${added}` : '—', '新增行', '')}` +
    `${metric('fail', available ? `-${deleted}` : '—', '删除行', '')}${metric('', available ? untracked.length : '—', '未跟踪', '')}</div></div>` +
    `<div class="card"><div class="change-toolbar"><input id="change-filter" type="search" placeholder="按文件路径过滤，例如 pages / .ets / json5" aria-label="按文件路径过滤">` +
    '<span class="meta">点击文件展开差异</span></div>' +
    (previewNote ? `<p class="meta">${previewNote}</p>` : '') +
    (trackedGroups || untrackedGroup ? trackedGroups + untrackedGroup : `<p class="meta">${empty}</p>`) +
    `</div>${CHANGE_FILTER_SCRIPT}`
  );
}

function changesPageBody(g) {
  return `<div class="top"><div class="title-line"><h1>代码变更记录</h1></div></div>` +
    renderChanges(g);
}

/** 验证轨迹：按时间排序的 devecocli 命令执行记录（时间取自各阶段落盘产物 mtime/at，大致对齐）。 */
function collectTimeline(runDir, facts) {
  if (!runDir) {
    return [];
  }
  const mtime = (rel) => {
    try {
      return fs.statSync(path.join(runDir, rel)).mtimeMs;
    } catch {
      return 0;
    }
  };
  const items = [];
  const lintLast = facts.lint.rounds[facts.lint.rounds.length - 1];
  if (lintLast) {
    items.push({
      section: 'lint',
      stage: 1,
      ts: mtime(path.join('lint', facts.lint.rounds[0].file)),
      cmd: 'devecocli check lint',
      result: lintLast.status === 'degraded' ? '报告不可读' : `${lintLast.errors} error / ${lintLast.warnings} warning（${facts.lint.rounds.length} 轮）`,
    });
  }
  items.push({
    section: 'lint',
    stage: 2,
    ts: mtime(path.join('api', 'api-summary.json')),
    cmd: 'devecocli check compat',
    result: apiScanSummary(facts.api),
  });
  const firstBuild = facts.build.attempts[0];
  if (firstBuild) {
    items.push({
      section: 'build',
      stage: 3,
      ts: mtime(firstBuild.logPath),
      cmd: 'devecocli build',
      result: `${stageStatus(facts.build.final)}（${facts.build.attempts.length} 次尝试）`,
    });
  }
  const depTs = !facts.goal?.cliChecks && mtime(path.join('steps', 'ui-deploy#deploy-summary.md'));
  if (depTs) {
    items.push({
      section: 'ui',
      stage: 4,
      status: facts.deploy.final,
      ts: depTs,
      cmd: 'devecocli run --skip-build',
      result: stageStatus(facts.deploy.final),
    });
  }
  const uiStory = facts.ui.stories[0];
  const uiFirstAt =
    uiStory && uiStory.history[0]
      ? Date.parse(uiStory.history[0].at || '')
      : NaN;
  if (Number.isFinite(uiFirstAt)) {
    const total = facts.ui.stories.length;
    const passed = facts.ui.stories.filter((s) => s.status === 'passed').length;
    items.push({
      section: 'ui',
      stage: 5,
      ts: uiFirstAt,
      cmd: 'devecocli verify',
      result: `${passed}/${total} 用例通过`,
    });
  }
  const uxAt = Date.parse(String((facts.ux && facts.ux.at) || ''));
  if (Number.isFinite(uxAt)) {
    items.push({
      section: 'ux',
      stage: 6,
      ts: uxAt,
      cmd: 'devecocli verify appanalyzer',
      result: stageStatus(facts.ux.status),
    });
  }
  return items
    .filter((e) => e.ts > 0)
    .sort((a, b) =>
      Math.abs(a.ts - b.ts) < 60 * 1000 ? a.stage - b.stage : a.ts - b.ts
    );
}

/** epoch ms → 本地 HH:mm。 */
function hhmmTime(ts) {
  const d = new Date(ts);
  const p = (n) => String(n).padStart(2, '0');
  return `${p(d.getHours())}:${p(d.getMinutes())}`;
}

function defaultOverviewStages(facts) {
  const api = facts.api.status === 'not-run' ? 'skipped' : facts.api.status;
  const uxStatus = { 'not-run': 'skipped', ok: 'ok' }[facts.ux.status] || 'fail';
  const ux = uxStatus === 'ok' && facts.ux.analysis.issueCount > 0 ? 'fail' : uxStatus;
  return {
    lint: staticStageStatus(facts.lint.final, api),
    build: facts.build.final,
    ui: uiStageStatus(facts),
    ux,
  };
}

function apiScanSummary(api) {
  if (api.status === 'ok') return `${api.count} 条变更`;
  return stageStatus(api.status);
}

function stageConclusions(facts, uiStatus) {
  const lintLast = facts.lint.rounds.at(-1);
  const lintText = facts.lint.final === 'degraded' ? '报告不可读' : lintLast
    ? `最终 ${lintLast.errors} error / ${lintLast.warnings} warning（共 ${facts.lint.rounds.length} 轮扫描）`
    : '未执行';
  const stories = facts.ui.stories;
  const uiPassed = stories.filter((s) => s.status === 'passed').length;
  const uiText = isUnexecuted(uiStatus) ? '未执行'
    : facts.ui.lane === 'visual' && facts.ui.planKnown !== false && stories.length
      ? `${uiPassed}/${stories.length} 用例通过` : '—';
  const uxAnalysis = facts.ux.analysis;
  const uxIssues = uxAnalysis?.report ? uxAnalysis.issueCount : '—';
  const staticChecks = [];
  if (!isUnexecuted(facts.lint.final)) staticChecks.push(`CodeLinter：${lintText}`);
  if (!isUnexecuted(facts.api.status)) staticChecks.push(`API 变更扫描：${apiScanSummary(facts.api)}`);
  return {
    lint: staticChecks,
    build: [`构建 ${stageStatus(facts.build.final)}`],
    ui: [`部署 ${stageStatus(facts.deploy.final)}`, `用例结果：${uiText}`],
    ux: [`问题数：${uxIssues}`],
  };
}

function indexPageBody(facts, verdict, runDir, changes, stages) {
  const parts = [];
  parts.push(
    `<div class="top"><div class="title-line"><h1>总览</h1>` +
      `<div class="sub">${facts.goal ? 'goal / quick-verify' : 'quick-verify'} · ` +
      `${esc(timeHuman(facts.meta.startedAt))} → ${esc(timeHuman(facts.meta.finishedAt))}</div></div>` +
      `<div>${finalBadge(verdict.overall === 'pass' ? 'pass' : 'fail')}</div></div>`
  );
  const visibleStages = reportNavigation(stages, facts.deploy.final).filter(([id]) => Object.hasOwn(stages, id));
  const stagesWithDetails = new Set(visibleStages.map(([id]) => id));
  const ratedStages = visibleStages.filter(([id]) => stageStatus(stages[id]) !== '未执行');
  const stageName = (label) => label.replace(/^\d+\. /, '');
  const passed = ratedStages.filter(([id]) => stageStatus(stages[id]) === 'PASS').length;
  const total = ratedStages.length;
  const pct = total ? passed / total : 0;
  const stageMarks = ratedStages.map(([id, label]) =>
    `${stageName(label)}:${stageStatus(stages[id]) === 'PASS' ? '✓' : '✗'}`
  ).join(' · ');
  const notRun = NAV.filter(([id]) => stages[id] === 'not-run' && !stagesWithDetails.has(id))
    .map(([, label]) => stageName(label));
  const C = 2 * Math.PI * 50;
  const donutColor =
    pct === 1 ? 'var(--green)' : pct >= 0.5 ? 'var(--amber)' : 'var(--red)';
  const donut =
    `<svg viewBox="0 0 120 120" width="92" height="92" aria-label="阶段通过率">` +
    `<circle cx="60" cy="60" r="50" fill="none" stroke="#e5e7eb" stroke-width="14"></circle>` +
    (passed ? `<circle cx="60" cy="60" r="50" fill="none" stroke="${donutColor}" stroke-width="14"` +
    ` stroke-dasharray="${(C * pct).toFixed(1)} ${(C * (1 - pct)).toFixed(1)}"` +
    ` transform="rotate(-90 60 60)" stroke-linecap="round"></circle>` : '') +
    `<text x="60" y="61" text-anchor="middle" font-size="23" font-weight="700" fill="#1f2937">${total ? `${passed}/${total}` : '—'}</text>` +
    `<text x="60" y="79" text-anchor="middle" font-size="10" fill="#6b7280">校验通过率</text></svg>`;
  const conclusions = stageConclusions(facts, stages.ui);
  parts.push(
    `<div class="summary-row">` +
      `<div class="card"><div class="donut">${donut}` +
      `<div><div class="num">${total ? `${Math.round(pct * 100)}%` : '—'}</div>` +
      `<div class="caption">${total ? `校验通过率（${stageMarks}）` : '校验通过率'}</div></div></div></div>` +
      `<div class="card"><div><div class="num">${durationHuman(facts.meta.startedAt, facts.meta.finishedAt)}</div>` +
      `<div class="caption">总耗时</div></div></div>` +
      `<div class="card s-card"><h2>关键结论</h2><div class="s-conclusions">` +
      visibleStages.map(([id, label]) =>
        `<div><b>${label}：</b>${conclusions[id].map(esc).join(' · ')}</div>`
      ).join('') +
      (notRun.length ? `<div class="meta">未执行：${notRun.join('、')}</div>` : '') +
      (!visibleStages.length && !notRun.length ? '<div class="meta">—</div>' : '') +
      `</div></div>` +
      `</div>`
  );
  const timeline = collectTimeline(runDir, facts)
    .filter((event) => !isUnexecuted(event.status ?? stages[event.section]));
  const traceRows = timeline.map((e) =>
    `<tr><td>${hhmmTime(e.ts)}</td><td><code>${esc(e.cmd)}</code></td><td>${esc(e.result)}</td></tr>`
  ).join('');
  parts.push(`<div class="card"><h2>验证轨迹</h2><details><summary>命令记录</summary>` +
    `<table><thead><tr><th>时间</th><th>命令</th><th>结果</th></tr></thead><tbody>${traceRows || emptyTableRow(3)}</tbody></table></details></div>`);
  const changesCount = changes ? changes.status.split('\n').filter(Boolean).length : '—';
  // 表格列出全部验证阶段，有详情的阶段提供链接。
  const stageRow = (href, title, badgeHtml2, desc = '') =>
    `<tr><td>${href ? `<a href="${href}"><b>${title}</b></a>` : `<b>${title}</b>`}</td>` +
    `<td>${badgeHtml2 || '<span class="meta">—</span>'}</td>` +
    `<td>${desc}</td>` +
    `<td>${href ? `<a class="pill" href="${href}">查看明细 →</a>` : ''}</td></tr>`;
  parts.push(
    `<div class="card"><h2>验证阶段</h2>` +
      `<table><tr><th>阶段</th><th>状态</th><th>结果</th><th>明细</th></tr>` +
      NAV.filter(([id]) => Object.hasOwn(stages, id)).map(([id, label]) => {
        const hasDetails = stagesWithDetails.has(id);
        const result = hasDetails ? conclusions[id].map(esc).join('<br>') : '—';
        return stageRow(hasDetails ? `#${id}` : '', label, stageBadge(stages[id]), result);
      }).join('') +
      stageRow('#changes', '代码变更记录', '', `文件数：${changesCount}`) +
      `</table></div>`
  );
  return parts.join('\n');
}

/** 在主报告中生成总览、可见验证阶段和代码变更记录。 */
function generateFinalPhase(projectRoot, runId, outDir, facts) {
  const runDir = qv.runDir(projectRoot, runId);
  pruneUiReportPages(outDir, facts);
  const verdict = computeVerdict(facts);
  const changes = gitChanges(projectRoot);
  const stages = defaultOverviewStages(facts);
  const options = { ...pageOptions(facts, stages), mainReport: true };
  const sections = [
    ['overview', '总览', (data, git) => indexPageBody(data, verdict, runDir, git, stages)],
    ['lint', '静态检查', (data) => lintPageBody(data, runDir, projectRoot, outDir, stages.lint)],
    ['build', '编译校验', (data) => buildPageBody(data, runDir, projectRoot, stages.build)],
    ['ui', 'UI 功能验证', (data) => uiPageBody(data, outDir, stages.ui, runDir, projectRoot)],
    ['ux', 'UX 规范检测', (data) => uxPageBody(data, outDir, stages.ux)],
    ['changes', '代码变更记录', (_data, git) => changesPageBody(git)],
  ];
  const body = sections.filter(([id]) => options.navigation.some(([page]) => page === id)).map(([id, title, render]) => {
    try {
      return reportSection(id, title, render(facts, changes));
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      facts.errors.push(`${title}: ${message}`);
      console.error(`REPORT: ${title} 生成失败：${message}`);
      const fallback = emptyFacts(projectRoot, runId);
      fallback.goal = facts.goal;
      fallback.meta = facts.meta;
      fallback.lint.final = 'degraded';
      fallback.api.status = 'degraded';
      fallback.build.final = 'degraded';
      fallback.ux.status = 'degraded';
      return reportSection(id, title, render(fallback, null));
    }
  }).join('\n');
  const reportPath = path.join(outDir, MAIN_REPORT_FILE);
  fs.writeFileSync(reportPath, renderPage('测试报告总览', 'overview', body, options), 'utf8');
  removeLegacyReportPages(outDir);
  return reportPath;
}

// ─────────────────────────── 入口 ───────────────────────────

const PHASES = ['ui', 'final'];

/** CLI 入口（可测试形态）：正常返回 0，异常返回非 0。 */
function main(argv) {
  const projectRoot = path.resolve(argv[0] || '.');
  let runId = '';
  let phase = '';
  let outDir = '';
  for (let i = 1; i < argv.length; i++) {
    if (argv[i] === '--run-id' && argv[i + 1] !== undefined) {
      runId = argv[i + 1];
      i++;
    } else if (argv[i] === '--phase' && argv[i + 1] !== undefined) {
      phase = argv[i + 1];
      i++;
    } else if (argv[i] === '--out' && argv[i + 1] !== undefined) {
      outDir = argv[i + 1];
      i++;
    }
  }
  if (/\{\{/.test(runId)) {
    runId = '';
  }
  if (!runId) {
    console.error('REPORT: --run-id <runId> 必填');
    return 2;
  }
  if (!outDir) {
    outDir = path.join(projectRoot, '.deveco-cli', 'reports', runId);
  }
  try {
    qv.runDir(projectRoot, runId);
    fs.mkdirSync(outDir, { recursive: true });
    const facts = collectFacts(projectRoot, runId);
    if (phase === 'ui') {
      const pages = generateUiPhase(projectRoot, runId, outDir, facts);
      console.log(`REPORT(ui): ${pages} 个 attempt 详情页 -> ${outDir}`);
    } else if (phase === 'final') {
      const reportPath = generateFinalPhase(projectRoot, runId, outDir, facts);
      console.log(`REPORT: ${reportPath}`);
    } else {
      console.error(`REPORT: 未知 phase "${phase}"（合法值 ui | final）`);
      return 2;
    }
    if (facts.errors.length > 0) {
      console.error(`REPORT: 部分证据或页面生成失败：${facts.errors.join('；')}`);
      return 1;
    }
  } catch (e) {
    console.error(`REPORT: ${phase} 阶段异常（不改变运行结论）: ${e.message}`);
    return 1;
  }
  return 0;
}

if (require.main === module) {
  process.exit(main(process.argv.slice(2)) || 0);
}

module.exports = {
  collectFacts,
  computeVerdict,
  generateUiPhase,
  generateFinalPhase,
  renderPage,
  renderChanges,
  esc,
  CSS,
  MAIN_REPORT_FILE,
  PHASES,
  main,
};
