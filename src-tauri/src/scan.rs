//! Coalesce wake-ups while preserving the intent of a manual check.
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

#[derive(Default)]
pub(crate) struct Pending {
    pub requested: bool,
    pub manual: bool,
    pub check_failures: bool,
    pub changed: HashSet<PathBuf>,
    pub full: bool,
}

impl Pending {
    pub fn automatic(&mut self) {
        self.requested = true;
    }

    pub fn request(&mut self, check_failures: bool) {
        self.requested = true;
        self.manual = true;
        self.check_failures |= check_failures;
        // Explicit history retries always snapshot the requested source.
        // Only "Check now" must audit every other unchanged archive as well.
        self.full |= check_failures;
    }

    pub fn changed(&mut self, paths: Vec<PathBuf>) {
        self.automatic();
        if paths.is_empty() || self.changed.len() + paths.len() > 512 {
            self.full = true;
            self.changed.clear();
        } else if !self.full {
            self.changed.extend(paths);
        }
    }

    pub fn dirty(&self, path: &Path) -> bool {
        self.full || self.changed.contains(path)
    }
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct ScanStatus {
    pub revision: u64,
    pub running: bool,
    pub title: String,
    pub description: String,
    pub details: String,
}

#[derive(Default)]
pub(crate) struct LatestScan(Mutex<ScanStatus>);

#[tauri::command]
pub(crate) fn get_scan_status(state: tauri::State<'_, LatestScan>) -> ScanStatus {
    state.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) fn publish(app: &tauri::AppHandle, mut status: ScanStatus) {
    let state = app.state::<LatestScan>();
    let mut latest = state.0.lock().unwrap_or_else(|e| e.into_inner());
    status.revision = latest.revision + 1;
    *latest = status.clone();
    drop(latest);
    app.emit("scan-status", status).ok();
}

pub(crate) fn checking(app: &tauri::AppHandle, title: &str, description: &str) {
    publish(
        app,
        ScanStatus {
            running: true,
            title: title.into(),
            description: description.into(),
            ..ScanStatus::default()
        },
    );
}

#[derive(Default)]
pub(crate) struct Report {
    pub archives: usize,
    pub excluded: usize,
    pub unchanged: usize,
    pub installed: usize,
    pub deferred: usize,
    pub errors: usize,
    pub cancelled: bool,
    pub retry_at: Option<Instant>,
    notes: Vec<String>,
}

impl Report {
    pub fn retry_after(&mut self, seconds: u64) {
        let due = Instant::now() + Duration::from_secs(seconds.clamp(1, 3600));
        self.retry_at = Some(self.retry_at.map_or(due, |old| old.min(due)));
    }

    pub fn note(&mut self, name: &str, reason: &str) {
        if self.notes.len() < 12 {
            self.notes.push(if name.is_empty() {
                reason.to_owned()
            } else {
                format!("{name} · {reason}")
            });
        }
    }

    pub fn wait(&mut self, name: &str, reason: &str) {
        self.deferred += 1;
        self.note(name, reason);
    }

    pub fn error(&mut self, name: &str, reason: &str) {
        self.errors += 1;
        self.note(name, reason);
    }

    pub fn finish(&self) -> ScanStatus {
        let title = if self.cancelled {
            "가져오기 취소"
        } else if self.installed > 0 && (self.errors > 0 || self.deferred > 0) {
            "일부 가져오기 완료"
        } else if self.errors > 0 {
            "확인 필요"
        } else if self.deferred > 0 {
            "가져오기 보류"
        } else if self.installed > 0 {
            "가져오기 완료"
        } else if self.archives == 0 {
            "모드팩 없음"
        } else if self.excluded == self.archives {
            "구독과 일치하는 팩 없음"
        } else {
            "모두 최신 상태"
        };

        let counts = [
            (self.archives, "확인"),
            (self.installed, "설치"),
            (self.unchanged, "최신"),
            (self.excluded, "태그 제외"),
            (self.deferred, "보류"),
            (self.errors, "오류"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, s)| format!("{s} {n}건"))
        .collect::<Vec<_>>()
        .join(" · ");
        let mut description = counts.clone();
        if self.archives == 0 && self.notes.is_empty() {
            description = "폴더에 ZIP 또는 MRPACK 파일이 없습니다.".into();
        } else if self.installed == 0 && self.deferred + self.errors == 1 {
            description = self.notes.first().cloned().unwrap_or(description);
        }
        let details = if self.notes.is_empty() {
            String::new()
        } else {
            format!("{counts}\n\n{}", self.notes.join("\n"))
        };
        ScanStatus {
            title: title.into(),
            description,
            details,
            ..ScanStatus::default()
        }
    }
}

use crate::source::{self, Fingerprint, ReadStep, SourceIdentity};
use crate::tracker::{Decision, Tracker};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(crate) struct Cache(HashMap<String, (Instant, Fingerprint)>);

impl Cache {
    // Event paths and manual checks bypass this short-lived cache. Even a
    // change with identical size and timestamp is caught on the next audit.
    fn get(&self, candidate: &Candidate) -> Option<Fingerprint> {
        let (at, fp) = self.0.get(&candidate.identity.id)?;
        if !candidate.dirty
            && at.elapsed() < Duration::from_secs(180)
            && candidate.metadata == (fp.size, fp.modified_nanos)
        {
            Some(fp.clone())
        } else {
            None
        }
    }

    pub fn forget(&mut self, id: &str) {
        self.0.remove(id);
    }

    pub fn remember(&mut self, id: &str, fp: &Fingerprint) {
        self.0.insert(id.to_owned(), (Instant::now(), fp.clone()));
    }
}

pub(crate) struct Candidate {
    pub path: PathBuf,
    pub relative: String,
    pub name: String,
    pub stem: String,
    pub identity: SourceIdentity,
    pub metadata: (u64, u128),
    pub observed_at: Instant,
    dirty: bool,
    priority: u8,
    direct: bool,
}

pub(crate) struct Pass {
    pub plan: Pending,
    pub report: Report,
    pub cache: Cache,
    pub yield_requested: Arc<AtomicBool>,
}

impl Pass {
    pub fn interrupted(&self, cancel: &CancellationToken) -> bool {
        cancel.is_cancelled() || self.yield_requested.load(Ordering::Acquire)
    }

    pub fn collect(
        &mut self,
        base: &Path,
        tags: &[String],
        tracker: &Tracker,
        cancel: &CancellationToken,
    ) -> Vec<Candidate> {
        let mut candidates = Vec::new();
        let root = match source::normalized_root(base) {
            Ok(root) => root,
            Err(e) => {
                self.report.error("", &e);
                return candidates;
            }
        };
        let mut present = HashSet::new();
        for entry in walkdir::WalkDir::new(base).follow_links(false) {
            if self.interrupted(cancel) {
                return Vec::new();
            }
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    self.report.error("", &format!("폴더 읽기 실패 · {e}"));
                    continue;
                }
            };
            let path = entry.path();
            if !entry.file_type().is_file()
                || !path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("mrpack")
                })
            {
                continue;
            }
            self.report.archives += 1;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !crate::watcher::matches_tags(&name, tags) {
                self.report.excluded += 1;
                continue;
            }
            let relative = path
                .strip_prefix(base)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned();
            let stem = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let identity = match source::identify_in(&root, &relative, &stem) {
                Ok(v) => v,
                Err(e) => {
                    self.report.error(&relative, &e);
                    continue;
                }
            };
            present.insert(identity.id.clone());
            let metadata = match source::observed_metadata(path) {
                Ok((0, _)) => {
                    self.report
                        .wait(&relative, "빈 파일입니다. 동기화가 끝나면 다시 확인합니다.");
                    continue;
                }
                Ok(md) => md,
                Err(e) => {
                    self.report.error(&relative, &e);
                    continue;
                }
            };
            let hint = tracker.scan_hint(&identity.id, metadata.0, metadata.1);
            let dirty = self.plan.dirty(path);
            let priority = if hint.requested {
                0
            } else if !hint.known || hint.changed {
                1
            } else if dirty && !self.plan.full {
                2
            } else {
                3
            };
            candidates.push(Candidate {
                path: path.to_owned(),
                relative,
                name,
                stem,
                identity,
                metadata,
                observed_at: Instant::now(),
                dirty,
                priority,
                direct: hint.requested || !hint.known || !hint.same_size,
            });
        }
        self.cache.0.retain(|k, _| present.contains(k));
        candidates.sort_by_key(|c| c.priority);
        candidates
    }

    /// New or differently sized items need no preliminary SHA pass.
    /// For a known file, compare content before paying for a temporary copy.
    pub fn probe(
        &mut self,
        c: &Candidate,
        progress: &mut impl FnMut(ReadStep, u64) -> Result<(), String>,
    ) -> Result<Option<Fingerprint>, String> {
        if c.direct {
            return Ok(None);
        }
        if let Some(fp) = self.cache.get(c) {
            return Ok(Some(fp));
        }
        self.cache.forget(&c.identity.id);
        let Some(fp) = source::probe_with(&c.path, progress)? else {
            self.report.retry_after(3);
            return Err("파일이 변경되고 있습니다. 동기화 후 다시 확인합니다.".into());
        };
        self.cache.remember(&c.identity.id, &fp);
        Ok(Some(fp))
    }

    pub fn should_install(
        &mut self,
        tracker: &Tracker,
        key: &str,
        fp: &Fingerprint,
        name: &str,
        target: &Path,
    ) -> bool {
        match tracker.decision(key, fp, self.plan.check_failures) {
            Decision::Import => return true,
            Decision::Installed => {
                // A user may deliberately remove an instance or point Prism at
                // another data directory. Do not reinstall without their request.
                if !target.join("instance.cfg").is_file() || !target.join("mmc-pack.json").is_file() {
                    self.report.wait(name, "현재 Prism 데이터 폴더에 설치 파일이 없습니다. 경로를 확인하거나 이력에서 다시 가져오세요.");
                } else {
                    self.report.unchanged += 1;
                }
            }
            Decision::Cancelled => self
                .report
                .wait(name, "취소한 팩입니다. 이력에서 다시 가져올 수 있습니다."),
            Decision::RetryLater(seconds) => {
                self.report
                    .wait(name, &format!("{seconds}초 후 재시도합니다."));
                self.report.retry_after(seconds);
            }
            Decision::ManualRetry => self
                .report
                .wait(name, "오류를 해결한 뒤 이력에서 다시 가져오세요."),
            Decision::HistoryUnavailable => self
                .report
                .error(name, "이력을 저장하지 못했습니다. 디스크 공간과 폴더 권한을 확인한 뒤 이력에서 다시 가져오세요."),
        }
        false
    }
}

/// Keep the webview responsive without publishing an event on every 64 KiB read.
pub(crate) fn reading<'a>(
    app: &'a tauri::AppHandle,
    manual: bool,
    c: &'a Candidate,
    cancel: &'a CancellationToken,
    interrupt: Arc<AtomicBool>,
) -> impl FnMut(ReadStep, u64) -> Result<(), String> + 'a {
    let mut previous = None;
    let mut updated = Instant::now();
    move |step, n| {
        if cancel.is_cancelled() || interrupt.load(Ordering::Acquire) {
            return Err("다음 검사로 전환합니다.".into());
        }
        if manual && (previous != Some(step) || updated.elapsed() >= Duration::from_millis(120)) {
            let title = match step {
                ReadStep::Checking => "변경 확인 중",
                ReadStep::Copying => "원본 복사 중",
                ReadStep::Verifying => "복사본 검증 중",
            };
            let percent = n.saturating_mul(100) / c.metadata.0.max(1);
            checking(app, title, &format!("{}% · {}", percent.min(100), c.name));
            previous = Some(step);
            updated = Instant::now();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn pass() -> Pass {
        Pass {
            plan: Pending::default(),
            cache: Cache::default(),
            report: Report::default(),
            yield_requested: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn history_requests_bypass_cache_only_for_the_requested_pack() {
        let mut plan = Pending::default();
        plan.request(false);
        assert!(plan.manual && !plan.check_failures && !plan.full);
        plan.changed(vec![PathBuf::from("changed.zip")]);
        assert!(plan.dirty(Path::new("changed.zip")));
        assert!(!plan.dirty(Path::new("other.zip")));
        plan.request(true);
        plan.request(false);
        assert!(plan.check_failures && plan.full);
    }

    #[test]
    fn priority_and_status_distinguish_retries_new_files_and_exclusions() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("drive");
        let instances = root.path().join("instances");
        fs::create_dir_all(&instances).unwrap();
        fs::create_dir_all(&base).unwrap();
        let tracker = Tracker::open_at(root.path().join("history.json")).unwrap();
        for name in [
            "a@everyone.zip",
            "z@everyone.zip",
            "b@everyone.mrpack",
            "other.zip",
            "notes.txt",
        ] {
            let item = base.join(name);
            fs::write(&item, b"original").unwrap();
            if name.starts_with('a') || name.starts_with('z') {
                let id = source::identify(&base, name, name).unwrap();
                let map = tracker.resolve_source(&id, name, &instances).unwrap();
                let fp = source::probe_fingerprint(&item).unwrap().unwrap();
                tracker
                    .mark_processed_with_fingerprint(
                        &map.history_key,
                        source::observed_seconds(&fp),
                        "token",
                        Some(&fp),
                    )
                    .unwrap();
                if name.starts_with('z') {
                    tracker.request_reimport(&map.history_key).unwrap();
                }
            }
        }
        let mut scan = pass();
        let work = scan.collect(&base, &[], &tracker, &CancellationToken::new());
        assert_eq!(
            work.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["z@everyone.zip", "b@everyone.mrpack", "a@everyone.zip"]
        );
        assert_eq!((scan.report.archives, scan.report.excluded), (4, 1));
        assert!(work[0].direct && work[1].direct && !work[2].direct);
        scan.report.installed = 2;
        scan.report.unchanged = 1;
        assert_eq!(
            scan.report.finish().description,
            "확인 4건 · 설치 2건 · 최신 1건 · 태그 제외 1건"
        );
    }

    #[test]
    fn auto_cache_manual_audit_and_events_detect_same_metadata_edits() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let item = base.join("pack-everyone.zip");
        fs::write(&item, b"first").unwrap();
        let tracker = Tracker::open_at(base.join("history.json")).unwrap();
        let mut scan = pass();
        let mut c = scan
            .collect(base, &[], &tracker, &CancellationToken::new())
            .remove(0);
        let mapping = tracker.resolve_source(&c.identity, &c.stem, base).unwrap();
        let mut reads = 0;
        let mut count = |_: ReadStep, n: u64| {
            if n == 0 {
                reads += 1;
            }
            Ok(())
        };
        assert!(scan.probe(&c, &mut count).unwrap().is_none());
        let fp = source::probe_fingerprint(&item).unwrap().unwrap();
        tracker
            .mark_processed_with_fingerprint(
                &mapping.history_key,
                source::observed_seconds(&fp),
                "one",
                Some(&fp),
            )
            .unwrap();
        scan.cache.remember(&c.identity.id, &fp);
        c = scan
            .collect(base, &[], &tracker, &CancellationToken::new())
            .remove(0);
        assert_eq!(scan.probe(&c, &mut count).unwrap(), Some(fp.clone()));
        assert_eq!(reads, 0, "hot checks should do no full reads");
        let time = fs::metadata(&item).unwrap().modified().unwrap();
        fs::write(&item, b"other").unwrap();
        fs::File::options()
            .write(true)
            .open(&item)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(time))
            .unwrap();
        for trigger in 0..3 {
            scan.cache.remember(&c.identity.id, &fp);
            scan.plan = Pending::default();
            match trigger {
                0 => scan.plan.request(true),
                1 => scan.plan.changed(vec![item.clone()]),
                _ => scan.cache.0.get_mut(&c.identity.id).unwrap().0 -= Duration::from_secs(181),
            }
            let c = scan
                .collect(base, &[], &tracker, &CancellationToken::new())
                .remove(0);
            let new = scan.probe(&c, &mut |_, _| Ok(())).unwrap().unwrap();
            assert_ne!(fp.sha256, new.sha256);
            assert!(scan.should_install(
                &tracker,
                &mapping.history_key,
                &new,
                &c.name,
                &base.join("instances/p")
            ));
        }
    }

    #[test]
    fn empty_destination_does_not_count_as_current_or_trigger_unwanted_reinstallation() {
        let root = tempfile::tempdir().unwrap();
        let tracker = Tracker::open_at(root.path().join("history.json")).unwrap();
        let item = root.path().join("test.zip");
        fs::write(&item, b"pack").unwrap();
        let fp = source::probe_fingerprint(&item).unwrap().unwrap();
        tracker
            .mark_processed_with_fingerprint("pack", source::observed_seconds(&fp), "ok", Some(&fp))
            .unwrap();
        let target = root.path().join("other/instances/p");
        let mut scan = pass();
        assert!(!scan.should_install(&tracker, "pack", &fp, "pack.zip", &target));
        assert_eq!((scan.report.unchanged, scan.report.deferred), (0, 1));
        assert!(scan
            .report
            .finish()
            .description
            .contains("Prism 데이터 폴더"));
        assert!(!target.exists());
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("instance.cfg"), "[General]").unwrap();
        fs::write(target.join("mmc-pack.json"), "{}").unwrap();
        assert!(!scan.should_install(&tracker, "pack", &fp, "pack.zip", &target));
        assert_eq!(scan.report.unchanged, 1);
        tracker.request_reimport("pack").unwrap();
        assert!(scan.should_install(&tracker, "pack", &fp, "pack.zip", &target));
    }

    #[test]
    fn summaries_explain_noop_and_partial_scans() {
        let mut r = Report::default();
        assert_eq!(r.finish().title, "모드팩 없음");
        r.archives = 2;
        r.excluded = 2;
        assert!(r.finish().title.contains("구독"));
        r.excluded = 0;
        r.unchanged = 2;
        assert_eq!(r.finish().title, "모두 최신 상태");
        r.wait("sync.zip", "동기화 중");
        assert!(r.finish().description.contains("sync.zip"));
        r.retry_after(120);
        let late = r.retry_at.unwrap();
        r.retry_after(30);
        assert!(r.retry_at.unwrap() < late);
        r.error("bad.zip", "읽기 실패");
        assert!(r.finish().details.contains("bad.zip"));
        assert!(!r.finish().running);
        r.installed = 1;
        assert_eq!(r.finish().title, "일부 가져오기 완료");
        assert!(r.finish().description.contains("설치 1건"));
        assert!(r.finish().details.contains("동기화 중"));
        r.cancelled = true;
        assert!(r.finish().title.contains("취소"));
    }
}
