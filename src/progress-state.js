const phaseNames = {
  preparing: "준비 중", downloading: "다운로드 중", extracting: "압축 해제 중",
  java: "Java 확인 중", launcher: "런처 확인 중", preserving: "월드와 설정 보존 중", committing: "설치 확정 중", recording: "이력 저장 중",
  completed: "설치 완료", failed: "가져오기 실패", cancelled: "가져오기 취소",
  deferred: "가져오기 보류", recovery_required: "복구 필요",
};

// Length is measured along the centre of the stroke, including both half top edges.
function edgeGeometry(width, height, stroke = 2) {
  const inset = stroke / 2;
  const x = width / 2;
  const right = width - inset;
  const bottom = height - inset;
  return {
    path: `M${x} ${inset} H${right} V${bottom} H${inset} V${inset} H${x}`,
    length: 2 * (width + height - 2 * stroke),
    stroke,
  };
}

function progressView(event) {
  const { status, file_name: name, error, percent, terminal, phase } = event;
  const hasProgress = !terminal && ["downloading", "extracting"].includes(phase);
  const title = phase === "completed" && error ? "설치 완료 · 확인 필요" : phaseNames[phase] || status;
  return {
    title: hasProgress ? event.current_file || name : title,
    description: error || (hasProgress ? title + (event.current_file ? " · " + name : "") : name),
    details: error ? name + "\n\n" + error : "",
    percent: hasProgress && Number.isFinite(percent) ? Math.min(100, Math.max(0, percent)) : null,
    canCancel: !terminal && !["committing", "recording"].includes(phase),
  };
}

function createImportProgressController({ render, hide, onTerminal, setTimer = setTimeout, clearTimer = clearTimeout }) {
  let activeJobId = null;
  let terminal = false;
  let timer = null;

  return {
    receive(event) {
      if (!event || !Number.isSafeInteger(event.job_id) || event.job_id < 1) return;
      if (activeJobId !== null && event.job_id < activeJobId) return;
      if (event.job_id === activeJobId && terminal && !event.terminal) return;

      if (timer !== null) {
        clearTimer(timer);
        timer = null;
      }
      if (event.job_id !== activeJobId) {
        activeJobId = event.job_id;
        terminal = false;
      }
      render(event);
      if (event.terminal) {
        terminal = true;
        onTerminal(event);
        if (event.phase !== "recovery_required" && !event.error) {
          const completedJobId = event.job_id;
          timer = setTimer(() => {
            if (activeJobId === completedJobId && terminal) hide();
            timer = null;
          }, 3000);
        }
      }
    },
  };
}

// Scan revisions are separate from job ids. A delayed startup response or an
// old timer must never replace a newer manual request.
function createScanController({ render, setTimer = setTimeout, clearTimer = clearTimeout }) {
  let revision = 0;
  let timer = null;
  let generation = 0;
  let live = false;
  function show(value) {
    const current = ++generation;
    if (timer !== null) clearTimer(timer);
    timer = null;
    render(value);
    if (value && !value.running && !value.details) {
      timer = setTimer(() => {
        if (generation === current) show(null);
      }, 6000);
    }
  }
  return {
    begin() {
      show({ running: true, title: "폴더 확인 중", description: "구독한 모드팩을 찾고 있어요." });
    },
    receive(next, restoring = false) {
      if (!next || !Number.isSafeInteger(next.revision) || next.revision <= revision) return;
      // A completion can arrive through the startup query before the event.
      // Never consume its revision while a local click still awaits that event.
      if (restoring && !next.running && !live) return;
      revision = next.revision;
      live = Boolean(next.running);
      show(next);
    },
    clear() { live = false; show(null); },
  };
}

if (typeof module !== "undefined") module.exports = { createImportProgressController, createScanController, progressView, edgeGeometry };
if (typeof window !== "undefined") Object.assign(window, { createImportProgressController, createScanController, progressView, edgeGeometry });
