"use strict";

const { invoke } = window.__TAURI__.core;
const { open: choose } = window.__TAURI__.dialog;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
const form = $("settings-form");
const pickerButtons = ["btn-pick-drive", "btn-pick-prism", "btn-pick-prism-data", "btn-auto-data", "btn-detect"];
const historyLabels = {
  ok: "설치 완료", failed: "실패", retry_failed: "다시 가져오기 실패 · 기존 설치 유지",
  migration_pending: "이전 이력 연결 확인 필요", cancelled: "사용자가 취소함",
  launcher_warning: "설치 완료 · 런처 재실행 확인 필요",
  unrecorded: "이력 저장 실패 · 저장 공간 확인 후 다시 시도",
};
const formatTime = new Intl.DateTimeFormat("ko-KR", { dateStyle: "medium", timeStyle: "short" });
const notice = $("reimport-modal");
let saved = null;
let paths = null;
let isAutoData = true;
let busy = false;
let finding = false;
let baseline = "";
let scanStatus = null;
let editingRevision = 0;
let historyRevision = 0;
let importEvent = null;
let cancelRequestedJobId = null;
let updateStatus = null;
let errorDetails = "";
let toastTimer;
let retryTarget = null;
const configured = () => Boolean(saved?.drive_sync_folder && saved?.prismlauncher_exe);

function showToast(text, error = false) {
  const toast = $("toast");
  clearTimeout(toastTimer);
  toast.hidden = false;
  toast.classList.toggle("error", error);
  toast.setAttribute("role", error ? "alert" : "status");
  toast.textContent = String(text);
  toastTimer = setTimeout(() => { toast.hidden = true; }, error ? 7000 : 2700);
}

const meter = $("edge-meter");
const fill = $("edge-fill");
let edgeLength = 0;
let currentPercent = null;

function measureEdge() {
  const rect = $("glass").getBoundingClientRect();
  const { path, length, stroke } = window.edgeGeometry(rect.width, rect.height);
  edgeLength = length;
  meter.setAttribute("stroke-width", stroke);
  $("edge-track").setAttribute("d", path);
  fill.setAttribute("d", path);
  fill.style.strokeDasharray = length + " " + length;
  markProgress(currentPercent);
}
function markProgress(percent) {
  currentPercent = percent;
  const active = percent !== null;
  meter.toggleAttribute("hidden", !active);
  $("sync").classList.toggle("transferring", active);
  $("progress-percent").textContent = active ? percent + "%" : "";
  if (!active) {
    meter.removeAttribute("aria-valuenow");
    fill.style.strokeDashoffset = edgeLength;
    return;
  }
  meter.setAttribute("aria-valuenow", percent);
  fill.style.strokeDashoffset = edgeLength * (1 - percent / 100);
}
measureEdge();
new ResizeObserver(measureEdge).observe($("glass"));

function status(title, description, details = "", percent = null) {
  $("sync-status").textContent = title;
  $("sync-status").title = title;
  $("sync-description").textContent = description;
  $("sync-description").title = description;
  errorDetails = details;
  $("btn-details").hidden = !details;
  $("sync").classList.toggle("warning", Boolean(details));
  markProgress(percent);
}

function draftKey() {
  return JSON.stringify([draftPaths(), $("subscribed_tags").value, $("poll_interval_secs").value, $("autostart").checked]);
}
function controls() {
  const locked = busy || finding;
  const dirty = baseline !== "" && draftKey() !== baseline;
  const active = importEvent && !importEvent.terminal;
  for (const id of pickerButtons) $(id).disabled = locked;
  $("btn-save").disabled = locked || !saved;
  $("btn-save").querySelector("span").textContent = configured() ? "저장" : "감시 시작";
  $("btn-revert").hidden = !dirty;
  $("btn-revert").disabled = locked;
  $("btn-cancel-import").hidden = !active;
  $("btn-cancel-import").disabled = !active || !window.progressView(importEvent).canCancel ||
    cancelRequestedJobId === importEvent.job_id;
  $("btn-check-now").hidden = !!active;
  const scanning = Boolean(scanStatus?.running);
  $("btn-check-now").querySelector("span").textContent = scanning ? "확인 중…" : "지금 확인";
  $("btn-check-now").disabled = locked || dirty || !configured() || scanning;
  $("btn-check-now").title = dirty || !configured() ? "설정을 먼저 저장하세요." : "현재 폴더 확인";
}
function renderHome() {
  controls();
  if (importEvent) {
    const view = window.progressView(importEvent);
    status(view.title, view.description, view.details, view.percent);
  } else if (scanStatus) {
    status(scanStatus.title, scanStatus.description, scanStatus.details);
  } else if (paths?.problem) {
    status("연결 확인 필요", paths.problem, paths.problem);
  } else if (!paths) {
    status("연결 확인 중", "공유 드라이브와 런처를 찾고 있어요.");
  } else if (!configured()) {
    status("연결 준비 완료", "경로를 확인한 뒤 감시 시작을 눌러 주세요.");
  } else {
    status("감시 중", "새 모드팩을 기다리고 있어요.");
  }
}

function currentPaths(config) {
  return { drive: config.drive_sync_folder, exe: config.prismlauncher_exe, data: config.prismlauncher_data_dir || "" };
}

function fillPaths(result) {
  for (const [field, key] of [["drive_sync_folder","drive"], ["prismlauncher_exe","exe"], ["prismlauncher_data_dir","data"]]) {
    $(field).value = result[key] || "";
    $(field).title = $(field).value;
  }
  $("path-note").textContent = result.problem || (isAutoData ? "데이터 폴더를 자동으로 찾았습니다." : "직접 지정한 데이터 폴더를 사용합니다.");
  $("path-note").classList.toggle("problem", !!result.problem);
}

function restoreForm() {
  if (!saved) return;
  editingRevision++;
  isAutoData = !saved.prismlauncher_data_dir;
  fillPaths(paths);
  $("subscribed_tags").value = (saved.subscribed_tags || []).join(", ");
  $("poll_interval_secs").value = saved.poll_interval_secs;
  $("autostart").checked = saved.autostart;
  baseline = draftKey();
  form.querySelector(".scroll").scrollTop = 0;
  controls();
}
$("btn-revert").onclick = restoreForm;
form.addEventListener("input", controls);

function editingState(loading) {
  finding = loading;
  controls();
}

async function refreshPaths(values) {
  const token = ++editingRevision;
  editingState(true);
  $("path-note").textContent = "경로를 확인하고 있어요.";
  try {
    const result = await invoke("detect_paths", values);
    if (token !== editingRevision) return;
    isAutoData = !values.data;
    fillPaths(result);
  } catch (error) {
    if (token === editingRevision) {
      isAutoData = !values.data;
      fillPaths({ ...values, problem: String(error) });
    }
  } finally {
    if (token === editingRevision) editingState(false);
  }
}

async function load() {
  busy = true;
  try {
    saved = await invoke("get_config");
    paths = await invoke("detect_paths", currentPaths(saved));
  } catch (error) {
    paths = { ...currentPaths(saved || {}), problem: String(error) };
  } finally {
    busy = false;
    restoreForm();
    renderHome();
  }
}

function historyView(open) {
  form.hidden = open;
  $("history-view").hidden = !open;
  $("btn-back").hidden = !open;
  $("btn-history").hidden = open;
  $("toast").hidden = true;
  if (open) {
    $("history-view").querySelector(".scroll").scrollTop = 0;
    $("history-title").focus({ preventScroll: true });
  } else {
    $("btn-history").focus({ preventScroll: true });
  }
}
function home() { historyView(false); }
$("btn-back").onclick = home;
document.addEventListener("keydown", event => {
  if (event.key === "Escape" && !notice.open && form.hidden) home();
});

function draftPaths() {
  return {
    drive: $("drive_sync_folder").value, exe: $("prismlauncher_exe").value,
    data: isAutoData ? "" : $("prismlauncher_data_dir").value,
  };
}

for (const [button, key, title] of [
  ["btn-pick-drive","drive","공유 드라이브 폴더 선택"],
  ["btn-pick-prism","exe","PrismLauncher 선택"],
  ["btn-pick-prism-data","data","Prism 데이터 폴더 선택"],
]) {
  $(button).onclick = async () => {
    const values = draftPaths();
    const token = editingRevision;
    try {
      const selected = await choose({
        title, defaultPath: values[key] || (key === "data" && $("prismlauncher_data_dir").value) || undefined,
        ...(key === "exe" ? {filters: [{name: "PrismLauncher", extensions: ["exe"]}]} : {directory: true}),
      });
      if (selected && token === editingRevision) {
        if (key === "exe" && values.exe !== selected) values.data = "";
        values[key] = selected;
        await refreshPaths(values);
      }
    } catch (error) { showToast(error, true); }
  };
}
$("btn-auto-data").onclick = () => refreshPaths({ ...draftPaths(), data: "" });
$("btn-detect").onclick = () => refreshPaths({ drive: "", exe: "", data: "" });

$("settings-form").onsubmit = async event => {
  event.preventDefault();
  if (busy || $("btn-save").disabled) return;
  const tags = $("subscribed_tags").value.split(",").map(value => value.trim()).filter(Boolean);
  if (tags.some(tag => !tag.replace(/^@+/, "").trim())) {
    $("subscribed_tags").focus();
    return showToast("구독할 태그 이름을 입력하세요.", true);
  }
  const draft = draftPaths();
  const config = {
    drive_sync_folder: draft.drive, prismlauncher_exe: draft.exe, prismlauncher_data_dir: draft.data,
    subscribed_tags: tags.length ? tags : ["everyone"],
    poll_interval_secs: $("poll_interval_secs").valueAsNumber, autostart: $("autostart").checked,
  };
  busy = true;
  for (const input of form.querySelectorAll("input")) input.disabled = true;
  editingState(true);
  try {
    const applied = await invoke("save_config", { newConfig: config });
    saved = { ...config, revision: applied.revision };
    paths = {...draft, data: $("prismlauncher_data_dir").value};
    scan.clear();
    restoreForm();
    showToast(applied.watchMode === "event" ? "설정을 저장하고 파일 감시를 시작했어요." : "설정 저장 완료 · 주기적으로 확인합니다.");
  } catch (error) {
    $("path-note").textContent = String(error);
    $("path-note").classList.add("problem");
    $("path-note").scrollIntoView({ block: "nearest" });
  } finally {
    for (const input of form.querySelectorAll("input")) input.disabled = false;
    busy = false;
    editingState(false);
    renderHome();
  }
};

async function loadHistory() {
  const token = ++historyRevision;
  const history = await invoke("get_import_history");
  if (token !== historyRevision) return;
  $("history-empty").hidden = history.length > 0;
  const list = document.createDocumentFragment();
  for (const item of history.slice().reverse()) {
    const li = document.createElement("li");
    const action = document.createElement("button");
    const text = document.createElement("span");
    const detail = document.createElement("small");
    const root = (item.source_root || "").replace(/^\/\/\?\//, "").replaceAll("/", "\\");
    const location = root ? root + "\\" + item.path : item.path;
    text.textContent = item.path;
    text.title = location;
    const label = historyLabels[item.status] || item.status;
    const time = item.timestamp ? " · " + formatTime.format(item.timestamp * 1000) : "";
    detail.textContent = label + time;
    if (item.status !== "ok") detail.className = "warn";
    text.append(detail);
    if (root && root.toLowerCase() !== saved?.drive_sync_folder?.toLowerCase()) {
      const origin = document.createElement("small");
      origin.textContent = root;
      text.append(origin);
    }
    action.append(text);
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    const use = document.createElementNS(svg.namespaceURI, "use");
    use.setAttribute("href", "#next");
    svg.append(use);
    action.append(svg);
    action.onclick = () => {
      if (!configured()) return showToast("감시할 폴더를 먼저 저장해 주세요.", true);
      if (item.status === "migration_pending") {
        return showDialog("연결 확인 필요", "이전 이력의 인스턴스를 확인해 주세요.\n\n" + item.path);
      }
      showDialog("다시 가져오기", location + "\n\n이 모드팩을 다시 가져올까요? 설치가 완료되면 현재 모드팩이 갱신됩니다.", item);
    };
    li.append(action);
    list.append(li);
  }
  $("history-list").replaceChildren(list);
}

$("btn-history").onclick = () => {
  historyView(true);
  loadHistory().catch(err => showToast(err, true));
};

function showDialog(title, message, item = null) {
  retryTarget = item;
  $("reimport-modal-title").textContent = title;
  $("reimport-modal-msg").textContent = message;
  $("reimport-confirm").hidden = !item;
  $("reimport-cancel").textContent = item ? "취소" : "닫기";
  notice.showModal();
}
$("btn-details").onclick = () => showDialog($("sync-status").textContent, errorDetails);
$("reimport-cancel").onclick = () => notice.close();
$("reimport-confirm").onclick = async () => {
  if (!retryTarget) return;
  const item = retryTarget;
  retryTarget = null;
  notice.close();
  const start = !scanStatus?.running && (!importEvent || importEvent.terminal);
  if (start) {
    home();
    scan.begin();
  }
  try {
    await invoke("reimport", { relativePath: item.path, sourceRoot: item.source_root || null });
    home();
    showToast("다시 가져오기를 요청했어요.");
  } catch (error) {
    if (start) scan.clear();
    showDialog("요청하지 못했어요", String(error));
  }
};
notice.addEventListener("click", e => {
  const r = notice.getBoundingClientRect();
  if (e.target === notice && (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom)) notice.close();
});

const scan = window.createScanController({
  render(value) {
    scanStatus = value;
    // A manual summary contains the results of every item. Keep a launcher
    // restart warning or an unresolved recovery error visible until a new check.
    const warning = importEvent?.phase === "recovery_required" ||
      (importEvent?.phase === "completed" && importEvent.error);
    if (importEvent?.terminal && (value?.running || (value?.details && !warning))) {
      importEvent = null;
    }
    renderHome();
  },
});

async function observeScan() {
  await listen("scan-status", event => scan.receive(event.payload));
  scan.receive(await invoke("get_scan_status"), true);
}

$("btn-check-now").onclick = async () => {
  if ($("btn-check-now").disabled) return;
  $("toast").hidden = true;
  scan.begin();
  try {
    // Healthy paths are checked by the worker. Reconnect only if the last
    // inspection failed, without holding up the common case on a Drive mount.
    if (paths?.problem) {
      paths = await invoke("detect_paths", currentPaths(saved));
      fillPaths(paths);
      if (paths.problem) {
        scan.clear();
        return;
      }
    }
    await invoke("check_now");
  } catch (error) {
    scan.clear();
    showToast(error, true);
  }
};

const controller = window.createImportProgressController({
  render(event) {
    importEvent = event;
    if (scanStatus && !scanStatus.running) scan.clear();
    $("toast").hidden = true;
    renderHome();
  },
  hide() { importEvent = null; renderHome(); },
  onTerminal() {
    if (!$("history-view").hidden) loadHistory().catch(err => showToast(err, true));
  },
});
async function observeImport() {
  await listen("import-progress", event => controller.receive(event.payload));
  const latest = await invoke("get_import_progress");
  if (!importEvent && latest && !(latest.terminal && scanStatus)) controller.receive(latest);
}
$("btn-cancel-import").onclick = async () => {
  if (!importEvent || importEvent.terminal) return;
  cancelRequestedJobId = importEvent.job_id;
  renderHome();
  try { showToast(await invoke("cancel_import")); }
  catch (error) { cancelRequestedJobId = null; showToast(error, true); renderHome(); }
};

function renderUpdateStatus(incoming) {
  const next = window.applyUpdateStatus(updateStatus, incoming);
  if (next === updateStatus) return;
  updateStatus = next;
  $("btn-update").disabled = next.running;
  $("btn-update").textContent = next.buttonText;
  $("update-status").textContent = next.message;
  $("update-status").title = next.message;
  $("update-status").hidden = !next.message;
}
async function syncUpdate() {
  try { renderUpdateStatus(await invoke("get_update_status")); }
  catch (error) {
    $("btn-update").disabled = false;
    $("btn-update").textContent = "업데이트 확인";
    $("update-status").textContent = String(error);
    $("update-status").hidden = false;
  }
}
$("update-status").onclick = () => showDialog("업데이트", $("update-status").textContent);
$("btn-update").onclick = async () => {
  $("btn-update").disabled = true;
  $("btn-update").textContent = "업데이트 중...";
  try { await invoke("check_update"); }
  catch (error) { showToast(error, true); }
  finally { await syncUpdate(); }
};
listen("update-status", e => renderUpdateStatus(e.payload)).then(syncUpdate).catch(err => showToast(err, true));
invoke("get_version").then(v => { $("version").textContent = "Auto-Tong v" + v; }).catch(error => showToast(error, true));
observeScan().catch(err => showToast(err, true));
observeImport().catch(err => showToast(err, true));
window.addEventListener("focus", () => {
  if (!busy && !finding && (!saved || (paths?.problem && draftKey() === baseline))) load();
});
load();
