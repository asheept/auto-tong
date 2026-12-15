const assert = require("node:assert/strict");
const test = require("node:test");
const fs = require("node:fs");
const path = require("node:path");
const { createImportProgressController, createScanController, progressView, edgeGeometry } = require("./progress-state.js");

test("window progress follows the inset edge clockwise from the top centre", () => {
  for (const [w, h] of [[480,520], [360,740], [1280,720]]) {
    const { path, length, stroke } = edgeGeometry(w, h);
    assert.equal(stroke, 2);
    assert.equal(path, `M${w/2} 1 H${w-1} V${h-1} H1 V1 H${w/2}`);
    assert.equal(length / 4, (w-2) / 2 + (h-2) / 2);
  }
});

test("the active file is displayed before the overall pack while downloading", () => {
  const event = { phase: "downloading", terminal: false, current_file: "테스트.jar", file_name: "팩.mrpack", percent: 37 };
  const view = progressView(event);
  assert.equal(view.title, event.current_file);
  assert.equal(view.percent, 37);
  assert.match(view.description, /팩.mrpack/);
  assert.equal(progressView({ ...event, phase: "extracting", current_file: null }).title, "팩.mrpack");
});

test("percent applies to transfer phases only and commit is not cancellable", () => {
  for (const phase of ["downloading", "extracting", "java", "preserving", "committing", "recording"]) {
    const view = progressView({ phase, terminal: false, file_name: "Tong.zip", percent: 100 });
    assert.equal(view.percent, ["downloading", "extracting"].includes(phase) ? 100 : null);
    assert.equal(view.canCancel, !["committing", "recording"].includes(phase));
    assert.ok(view.title);
  }
});

test("a completed install with a launcher warning keeps both the file and the error", () => {
  const view = progressView({ phase: "completed", terminal: true, file_name: "한글.zip",
    error: "런처 재실행 실패", percent: 100 });
  assert.equal(view.canCancel, false);
  assert.equal(view.percent, null);
  assert.match(view.title, /설치 완료/);
  assert.match(view.details, /한글.zip/);
  assert.match(view.details, /런처 재실행 실패/);
});

test("fixture uses the terminal job contract", () => {
  const event = JSON.parse(fs.readFileSync(path.join(__dirname, "fixtures/import-progress.json"), "utf8"));
  assert.equal(event.phase, "completed");
  assert.equal(event.terminal, true);
  assert.equal(event.job_id, 7);
});

test("old timers and events cannot hide or replace a newer job", () => {
  const timers = new Map();
  let nextTimer = 0;
  const shown = [];
  let hides = 0;
  let terminalCount = 0;
  const controller = createImportProgressController({
    render: (event) => shown.push(event.job_id),
    hide: () => hides++,
    onTerminal: () => terminalCount++,
    setTimer: (fn) => { const id = ++nextTimer; timers.set(id, fn); return id; },
    clearTimer: (id) => timers.delete(id),
  });
  controller.receive({ job_id: 1, phase: "completed", terminal: true });
  const staleTimer = timers.get(1);
  controller.receive({ job_id: 2, phase: "downloading", terminal: false, percent: 100 });
  staleTimer();
  controller.receive({ job_id: 1, phase: "failed", terminal: true });
  assert.deepEqual(shown, [1, 2]);
  assert.equal(hides, 0);
  assert.equal(terminalCount, 1);
  controller.receive({ job_id: 2, phase: "completed", terminal: true });
  timers.get(2)();
  assert.equal(hides, 1);
});

test("recovery-required status remains visible until another job resolves it", () => {
  const timers = [];
  const shown = [];
  let hides = 0;
  const controller = createImportProgressController({
    render: (event) => shown.push(event.phase),
    hide: () => hides++,
    onTerminal: () => {},
    setTimer: (fn) => { timers.push(fn); return timers.length; },
    clearTimer: () => {},
  });
  controller.receive({ job_id: 10, phase: "recovery_required", terminal: true });
  assert.deepEqual(shown, ["recovery_required"]);
  assert.equal(timers.length, 0);
  assert.equal(hides, 0);
});

test("completed install with launcher restart error remains visible", () => {
  let timerCount = 0;
  const controller = createImportProgressController({
    render: () => {}, hide: () => {}, onTerminal: () => {},
    setTimer: () => { timerCount++; return timerCount; }, clearTimer: () => {},
  });
  controller.receive({ job_id: 11, phase: "completed", terminal: true, error: "launcher did not restart" });
  assert.equal(timerCount, 0);
});

test("scan status starts synchronously and ignores stale events and timers", () => {
  const timers = [];
  let displayed;
  const scan = createScanController({
    render: value => { displayed = value; },
    setTimer: fn => timers.push(fn),
    clearTimer() {},
  });
  scan.begin();
  assert.equal(displayed.running, true);
  scan.receive({revision: 2, running: false, title: "모두 최신 상태"});
  assert.equal(displayed.title, "모두 최신 상태");
  scan.begin();
  scan.receive({revision: 1, running: false, title: "old"});
  timers[0]();
  assert.equal(displayed.running, true);
  scan.receive({revision: 3, running: true, title: "복사 중"});
  scan.receive({revision: 2, running: false}, true);
  assert.equal(displayed.title, "복사 중");
  scan.receive({revision: 4, running: false, details: "연결을 확인하세요."});
  assert.equal(displayed.details, "연결을 확인하세요.");
  assert.equal(timers.length, 1);
  scan.clear();
  assert.equal(displayed, null);
});

test("reopening restores an active scan and ignores a previous session summary", () => {
  let value = null;
  const scan = createScanController({render: state => { value = state; }});
  scan.receive({revision: 1, running: false, title: "완료"}, true);
  assert.equal(value, null);
  scan.receive({revision: 2, running: true, title: "변경 확인 중"}, true);
  assert.equal(value.title, "변경 확인 중");
  assert.equal(progressView({phase:"preserving", file_name:"pack.zip", terminal:false}).canCancel, true);
});

test("a startup result cannot swallow the matching completion or undo a local check", () => {
  let value;
  const scan = createScanController({render: state => { value = state; }, setTimer: () => 1});
  scan.begin();
  const done = {revision: 9, running: false, title: "확인 완료"};
  scan.receive(done, true);
  assert.equal(value.running, true);
  scan.receive(done);
  assert.equal(value.title, "확인 완료");
  scan.receive({revision: 10, running: true, title: "검사 중"});
  scan.receive({...done, revision: 11}, true);
  assert.equal(value.running, false);
  scan.receive({revision: 10, running: true, title: "stale"});
  assert.equal(value.title, "확인 완료");
  assert.equal(progressView({phase: "launcher", file_name: "A.zip"}).title, "런처 확인 중");
});
