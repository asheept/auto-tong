use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportPhase {
    Preparing,
    Downloading,
    Extracting,
    Java,
    Launcher,
    Preserving,
    Committing,
    Recording,
    Deferred,
    RecoveryRequired,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    Storage,
    Launcher,
    Java,
    Network,
    InvalidPack,
}

#[derive(Clone, Debug, Serialize)]
pub struct ImportProgress<'a> {
    pub job_id: u64,
    pub source_id: &'a str,
    pub file_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_file: Option<&'a str>,
    pub phase: ImportPhase,
    pub percent: u32,
    pub status: &'a str,
    pub terminal: bool,
    pub error_category: Option<ErrorCategory>,
    pub error: Option<&'a str>,
    pub retryable: bool,
}

#[derive(Default)]
pub struct LatestProgress(std::sync::Mutex<Option<serde_json::Value>>);

impl LatestProgress {
    pub fn record(&self, event: &ImportProgress<'_>) {
        let latest = if event.terminal && event.error.is_none() {
            None
        } else {
            serde_json::to_value(event).ok()
        };
        *self.0.lock().unwrap_or_else(|err| err.into_inner()) = latest;
    }

    pub fn clear_terminal(&self) {
        let mut latest = self.0.lock().unwrap_or_else(|err| err.into_inner());
        if latest
            .as_ref()
            .is_some_and(|value| value["terminal"] == true)
        {
            *latest = None;
        }
    }

    pub fn get(&self) -> Option<serde_json::Value> {
        self.0.lock().unwrap_or_else(|err| err.into_inner()).clone()
    }
}

pub(crate) fn check_cancelled(cancel: &tokio_util::sync::CancellationToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("사용자가 가져오기를 취소했습니다".into())
    } else {
        Ok(())
    }
}

pub fn next_job_id() -> u64 {
    NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_contract_matches_frontend_fixture() {
        let event = ImportProgress {
            job_id: 7,
            source_id: "C:/packs|nested/pack.zip",
            file_name: "pack.zip",
            current_file: None,
            phase: ImportPhase::Completed,
            percent: 100,
            status: "완료",
            terminal: true,
            error_category: None,
            error: None,
            retryable: false,
        };
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../../src/fixtures/import-progress.json")).unwrap();
        assert_eq!(serde_json::to_value(&event).unwrap(), expected);
        let latest = LatestProgress::default();
        latest.record(&ImportProgress {
            phase: ImportPhase::Downloading,
            current_file: Some("모드.jar"),
            terminal: false,
            ..event.clone()
        });
        latest.clear_terminal();
        assert_eq!(latest.get().unwrap()["phase"], "downloading");
        assert_eq!(latest.get().unwrap()["current_file"], "모드.jar");
        latest.record(&event);
        assert!(latest.get().is_none());
        latest.record(&ImportProgress {
            error: Some("offline"),
            ..event
        });
        assert_eq!(latest.get().unwrap()["error"], "offline");
        latest.clear_terminal();
        assert!(latest.get().is_none());
    }
}
