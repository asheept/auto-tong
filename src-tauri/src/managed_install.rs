use crate::job::check_cancelled;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

const MANIFEST: &str = ".auto-tong-managed.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ManagedManifest {
    schema_version: u32,
    source_id: String,
    files: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cfg_base: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CommitJournal {
    schema_version: u32,
    phase: CommitPhase,
    commit_token: String,
    source_id: String,
    history_key: String,
    modified_secs: u64,
    target: PathBuf,
    backup_root: PathBuf,
    stage_instance: PathBuf,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum CommitPhase {
    Prepared,
    BackupMoved,
    Installed,
    Recorded,
}

pub struct CommitReceipt {
    journal_path: PathBuf,
    journal: CommitJournal,
}

fn write_journal(path: &Path, journal: &CommitJournal) -> Result<(), String> {
    let parent = path.parent().ok_or("설치 journal 폴더 없음")?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".auto-tong-journal-write-")
        .tempfile_in(parent)
        .map_err(|e| format!("설치 journal 임시 파일 생성 실패: {e}"))?;
    serde_json::to_writer_pretty(&mut temporary, journal)
        .map_err(|e| format!("설치 journal 쓰기 실패: {e}"))?;
    temporary.write_all(b"\n").map_err(|e| e.to_string())?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|e| format!("설치 journal 동기화 실패: {e}"))?;
    temporary
        .persist(path)
        .map_err(|e| format!("설치 journal 저장 실패: {}", e.error))?;
    Ok(())
}

type Tree = BTreeMap<String, Option<String>>;

#[derive(Debug)]
pub struct PreparedInstall {
    stage: PathBuf,
    target: PathBuf,
    source_id: String,
    baseline: Option<Tree>,
}

fn capture(root: &Path) -> Result<Option<Tree>, String> {
    // Commit is atomic with respect to cancellation after the final gate.
    capture_with_cancel(root, &CancellationToken::new())
}

fn capture_with_cancel(root: &Path, cancel: &CancellationToken) -> Result<Option<Tree>, String> {
    check_cancelled(cancel)?;
    if !root
        .try_exists()
        .map_err(|e| format!("인스턴스 상태 확인 실패: {e}"))?
    {
        return Ok(None);
    }
    if !root.is_dir() {
        return Err("인스턴스 경로에 일반 파일이 있습니다.".into());
    }
    let mut tree = Tree::new();
    for (name, path, dir) in checked_entries(root, cancel)? {
        tree.insert(
            name,
            if dir {
                None
            } else {
                Some(sha256_file(&path, cancel)?)
            },
        );
    }
    Ok(Some(tree))
}

#[cfg(test)]
pub fn commit_stage(
    stage_instance: &Path,
    target: &Path,
    source_id: &str,
    history_key: &str,
    modified_secs: u64,
) -> Result<CommitReceipt, String> {
    commit_stage_with_hook(
        stage_instance,
        target,
        source_id,
        history_key,
        modified_secs,
        |_| Ok(()),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommitCheckpoint {
    InitialJournalWrite,
    InitialJournalPublish,
    Prepared,
    BackupRenamed,
    BackupRecorded,
    StageRenamed,
    InstalledRecorded,
}

#[cfg(test)]
fn commit_stage_with_hook(
    stage_instance: &Path,
    target: &Path,
    source_id: &str,
    history_key: &str,
    modified_secs: u64,
    checkpoint: impl FnMut(CommitCheckpoint) -> Result<(), String>,
) -> Result<CommitReceipt, String> {
    PreparedInstall {
        stage: stage_instance.to_owned(),
        target: target.to_owned(),
        source_id: source_id.to_owned(),
        baseline: capture(target)?,
    }
    .commit_with_hook(history_key, modified_secs, checkpoint)
}

impl PreparedInstall {
    pub fn commit(self, history_key: &str, modified_secs: u64) -> Result<CommitReceipt, String> {
        self.commit_with_hook(history_key, modified_secs, |_| Ok(()))
    }

    fn commit_with_hook(
        self,
        history_key: &str,
        modified_secs: u64,
        mut checkpoint: impl FnMut(CommitCheckpoint) -> Result<(), String>,
    ) -> Result<CommitReceipt, String> {
        let stage_instance = self.stage.as_path();
        let target = self.target.as_path();
        let source_id = &self.source_id;
        if target.try_exists().map_err(|e| e.to_string())? != self.baseline.is_some() {
            return Err(
                "준비 중 기존 인스턴스가 추가되거나 이동되었습니다. 다시 확인하세요.".into(),
            );
        }
        let instances = target.parent().ok_or("인스턴스 상위 폴더 없음")?;
        let root = instances.parent().ok_or("Prism 데이터 폴더 없음")?;
        let backup = tempfile::Builder::new()
            .prefix(".auto-tong-backup-")
            .tempdir_in(root)
            .map_err(|e| format!("설치 백업 폴더 생성 실패: {e}"))?;
        let mut initial_journal = tempfile::Builder::new()
            .prefix(".auto-tong-journal-write-")
            .tempfile_in(root)
            .map_err(|e| format!("설치 journal 임시 파일 생성 실패: {e}"))?;
        let unique_name = initial_journal
            .path()
            .file_name()
            .ok_or("설치 journal 임시 이름 없음")?
            .to_string_lossy();
        let journal_path = root.join(format!(".auto-tong-journal-{unique_name}.json"));
        let commit_token = journal_path
            .file_name()
            .ok_or("설치 journal 이름 없음")?
            .to_string_lossy()
            .to_string();
        let mut journal = CommitJournal {
            schema_version: 1,
            phase: CommitPhase::Prepared,
            commit_token,
            source_id: source_id.to_string(),
            history_key: history_key.to_string(),
            modified_secs,
            target: target.to_path_buf(),
            backup_root: backup.path().to_path_buf(),
            stage_instance: stage_instance.to_path_buf(),
        };
        checkpoint(CommitCheckpoint::InitialJournalWrite)?;
        serde_json::to_writer_pretty(&mut initial_journal, &journal)
            .map_err(|e| format!("설치 journal 쓰기 실패: {e}"))?;
        initial_journal
            .write_all(b"\n")
            .map_err(|e| format!("설치 journal 쓰기 실패: {e}"))?;
        initial_journal
            .as_file()
            .sync_all()
            .map_err(|e| format!("설치 journal 동기화 실패: {e}"))?;
        checkpoint(CommitCheckpoint::InitialJournalPublish)?;
        initial_journal
            .persist_noclobber(&journal_path)
            .map_err(|e| format!("설치 journal 저장 실패: {}", e.error))?;
        journal.backup_root = backup.keep();
        checkpoint(CommitCheckpoint::Prepared)?;
        let old = journal.backup_root.join("old");
        if target.exists() {
            fs::rename(target, &old).map_err(|e| format!("기존 인스턴스 백업 실패: {e}"))?;
        }
        checkpoint(CommitCheckpoint::BackupRenamed)?;
        journal.phase = CommitPhase::BackupMoved;
        write_journal(&journal_path, &journal)?;
        checkpoint(CommitCheckpoint::BackupRecorded)?;
        // Verify the displaced tree, so changes made between merging and the
        // rename (including a new save) cannot disappear during backup cleanup.
        let result = capture(&old).and_then(|actual| {
            if actual != self.baseline {
                return Err(concat!(
                    "설치 준비 중 기존 파일이 바뀌었습니다. 변경 내용을 보존하고 설치를 중단합니다. ",
                    "게임을 닫은 뒤 다시 가져오세요."
                ).into());
            }
            fs::rename(stage_instance, target).map_err(|e| format!("새 인스턴스 확정 실패: {e}"))
        });
        if let Err(error) = result {
            restore_previous(&journal_path, &journal).map_err(|restore| {
                format!(
                    "{error} · 복구 확인 필요: {restore} · 백업: {}",
                    journal.backup_root.display()
                )
            })?;
            return Err(error);
        }
        checkpoint(CommitCheckpoint::StageRenamed)?;
        journal.phase = CommitPhase::Installed;
        write_journal(&journal_path, &journal)?;
        checkpoint(CommitCheckpoint::InstalledRecorded)?;
        Ok(CommitReceipt {
            journal_path,
            journal,
        })
    }
}

// A locked journal may survive cleanup. Mark the backup before restoring it,
// and only remove the marker once the corresponding journal is gone.
fn restore_previous(path: &Path, journal: &CommitJournal) -> Result<(), String> {
    let old = journal.backup_root.join("old");
    let marker = journal.backup_root.join("restoring");
    if !marker.try_exists().map_err(|e| e.to_string())? {
        fs::File::create_new(&marker)
            .and_then(|f| f.sync_all())
            .map_err(|e| format!("복원 상태 저장 실패: {e}"))?;
    }
    if old.try_exists().map_err(|e| e.to_string())? {
        if journal.target.try_exists().map_err(|e| e.to_string())? {
            return Err(format!(
                "복원 위치가 이미 사용 중입니다. 이전 인스턴스 보관 위치: {}",
                old.display()
            ));
        }
        fs::rename(&old, &journal.target).map_err(|e| format!("기존 인스턴스 복원 실패: {e}"))?;
    }
    fs::remove_file(path).map_err(|e| format!("복구 journal 정리 실패: {e}"))?;
    // Only remove the empty backup after rollback. Never recursively delete a
    // folder which could contain a user's previous installation here.
    if let Err(e) = fs::remove_file(&marker).and_then(|_| fs::remove_dir(&journal.backup_root)) {
        log::warn!("빈 복구 폴더 정리 보류: {e}");
    }
    Ok(())
}

impl CommitReceipt {
    pub fn token(&self) -> &str {
        &self.journal.commit_token
    }

    pub fn finish(mut self) -> Result<(), String> {
        self.journal.phase = CommitPhase::Recorded;
        write_journal(&self.journal_path, &self.journal)?;
        fs::remove_dir_all(&self.journal.backup_root)
            .map_err(|e| format!("설치 백업 정리 실패: {e}"))?;
        fs::remove_file(&self.journal_path).map_err(|e| format!("설치 journal 정리 실패: {e}"))?;
        Ok(())
    }
}

pub fn recover_journals(
    root: &Path,
    was_recorded: impl Fn(&str, u64, &str) -> bool,
) -> Result<usize, String> {
    if !root.exists() {
        return Ok(0);
    }
    let mut recovered = 0;
    for entry in fs::read_dir(root).map_err(|e| format!("설치 journal 검사 실패: {e}"))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with(".auto-tong-journal-") || !name.ends_with(".json") {
            continue;
        }
        let journal_path = entry.path();
        let journal: CommitJournal = serde_json::from_slice(
            &fs::read(&journal_path).map_err(|e| format!("설치 journal 읽기 실패: {e}"))?,
        )
        .map_err(|e| format!("설치 journal 손상 {}: {e}", journal_path.display()))?;
        if journal.schema_version != 1
            || journal.target.parent().and_then(Path::parent) != Some(root)
            || journal.backup_root.parent() != Some(root)
            || journal
                .stage_instance
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                != Some(root)
        {
            return Err(format!(
                "설치 journal 경로 검증 실패: {}",
                journal_path.display()
            ));
        }
        let old = journal.backup_root.join("old");
        if journal.phase != CommitPhase::Recorded
            && !was_recorded(
                &journal.history_key,
                journal.modified_secs,
                &journal.commit_token,
            )
        {
            // A v1 rollback may have removed its backup while final journal
            // deletion was still blocked. In that case the target is already restored.
            if !journal
                .backup_root
                .try_exists()
                .map_err(|e| e.to_string())?
            {
                fs::remove_file(&journal_path)
                    .map_err(|e| format!("복구 journal 정리 실패: {e}"))?;
                recovered += 1;
                continue;
            }
            let restoring = journal
                .backup_root
                .join("restoring")
                .try_exists()
                .map_err(|e| e.to_string())?;
            if !restoring
                && journal.target.try_exists().map_err(|e| e.to_string())?
                && (old.try_exists().map_err(|e| e.to_string())?
                    || journal.phase != CommitPhase::Prepared)
            {
                let quarantine = tempfile::Builder::new()
                    .prefix(".auto-tong-recovery-")
                    .tempdir_in(root)
                    .map_err(|e| format!("복구 보관 폴더 생성 실패: {e}"))?
                    .keep();
                fs::rename(&journal.target, quarantine.join("new"))
                    .map_err(|e| format!("미기록 설치 보관 실패: {e}"))?;
            }
            restore_previous(&journal_path, &journal)?;
            recovered += 1;
            continue;
        }
        if journal.backup_root.exists() {
            fs::remove_dir_all(&journal.backup_root)
                .map_err(|e| format!("복구 백업 정리 실패: {e}"))?;
        }
        fs::remove_file(&journal_path).map_err(|e| format!("복구 journal 정리 실패: {e}"))?;
        recovered += 1;
    }
    Ok(recovered)
}

fn checked_entries(
    root: &Path,
    cancel: &CancellationToken,
) -> Result<Vec<(String, PathBuf, bool)>, String> {
    let mut entries = Vec::new();
    if !root.exists() {
        return Ok(entries);
    }
    for entry in walkdir::WalkDir::new(root).follow_links(false) {
        check_cancelled(cancel)?;
        let entry = entry.map_err(|e| format!("인스턴스 파일 검사 실패: {e}"))?;
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|e| format!("인스턴스 메타데이터 검사 실패: {e}"))?;
        if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
            return Err(format!(
                "링크 또는 junction이 있는 인스턴스는 자동 수정하지 않습니다: {}",
                entry.path().display()
            ));
        }
        if entry.path() == root {
            continue;
        }
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(format!(
                "특수 파일은 가져올 수 없습니다: {}",
                entry.path().display()
            ));
        }
        let relative = entry
            .path()
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_str()
            .ok_or("인스턴스 파일 이름이 UTF-8이 아닙니다")?
            .replace('\\', "/");
        crate::import_path::safe_relative(&relative)?;
        entries.push((relative, entry.path().to_path_buf(), metadata.is_dir()));
    }
    Ok(entries)
}

#[cfg(target_os = "windows")]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(target_os = "windows"))]
fn is_reparse_point(_: &fs::Metadata) -> bool {
    false
}

fn sha256_file(path: &Path, cancel: &CancellationToken) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("파일 해시 열기 실패: {e}"))?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        check_cancelled(cancel)?;
        let count = file
            .read(&mut buffer)
            .map_err(|e| format!("파일 해시 읽기 실패: {e}"))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn read_manifest(target: &Path) -> Result<Option<ManagedManifest>, String> {
    let path = target.join(MANIFEST);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path).map_err(|e| format!("관리 파일 목록 읽기 실패: {e}"))?;
    let manifest: ManagedManifest =
        serde_json::from_slice(&raw).map_err(|e| format!("관리 파일 목록 손상: {e}"))?;
    if manifest.schema_version != 1 {
        return Err("지원하지 않는 관리 파일 목록 버전".into());
    }
    for (name, hash) in &manifest.files {
        crate::import_path::safe_relative(name)?;
        if name == MANIFEST || hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("관리 파일 목록의 경로 또는 해시가 잘못되었습니다".into());
        }
    }
    Ok(Some(manifest))
}

// A world is one unit. Never transplant individual regions from a newer
// bundled copy into an existing save, even when the old pack owned them.
fn game_path(name: &str) -> String {
    let path = name.to_lowercase();
    path.strip_prefix(".minecraft/")
        .or_else(|| path.strip_prefix("minecraft/"))
        .unwrap_or(&path)
        .to_owned()
}

fn world(name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    let prefix = if lower.starts_with(".minecraft/") {
        ".minecraft/"
    } else if lower.starts_with("minecraft/") {
        "minecraft/"
    } else {
        ""
    };
    let folder = lower
        .strip_prefix(prefix)?
        .strip_prefix("saves/")?
        .split('/')
        .next()?;
    Some(format!("{prefix}saves/{folder}"))
}

fn personal(name: &str) -> bool {
    let path = game_path(name);
    path.starts_with("saves/")
        || path.starts_with("screenshots/")
        || matches!(
            path.as_str(),
            "options.txt"
                | "optionsof.txt"
                | "optionsshaders.txt"
                | "servers.dat"
                | "servers.dat_old"
                | "hotbar.nbt"
        )
}

fn split_runtime(cfg: &str) -> (String, BTreeMap<String, String>) {
    let mut base = String::new();
    let mut fields = BTreeMap::new();
    let mut general = true;
    for line in cfg.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            general = trimmed == "[General]";
        }
        if general {
            if let Some((key, value)) = trimmed.split_once('=') {
                if matches!(key, "lastLaunchTime" | "lastTimePlayed" | "totalTimePlayed")
                    && value.parse::<u64>().is_ok()
                {
                    fields.insert(key.to_owned(), value.to_owned());
                    continue;
                }
            }
        }
        base.push_str(line);
    }
    (base, fields)
}

fn cfg_hash(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n");
    format!(
        "{:x}",
        Sha256::digest(normalized.trim_end_matches('\n').as_bytes())
    )
}

/// Older manifests recorded the exact file bytes, before Prism rewrote
/// line endings or appended play-time fields.
fn matches_cfg_base(base: &str, manifest: &ManagedManifest) -> bool {
    if let Some(known) = &manifest.cfg_base {
        return cfg_hash(base) == *known;
    }
    let Some(known) = manifest.files.get("instance.cfg") else {
        return false;
    };
    let normalized = base.replace("\r\n", "\n");
    let lf = normalized.trim_end_matches('\n');
    ["\n", "\r\n"].iter().any(|eol| {
        let mut text = lf.replace('\n', eol);
        let digest = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
        if digest(&text) == *known {
            return true;
        }
        text.push_str(eol);
        digest(&text) == *known
    })
}

/// Carry only launcher statistics over to a new instance.cfg. Other edits
/// are still handled by the ordinary conflict check.
fn preserve_play_time(
    stage: &crate::confined_output::ConfinedOutput,
    previous: &crate::confined_output::ConfinedOutput,
    manifest: &ManagedManifest,
) -> Result<bool, String> {
    let Some(old) = previous.read_to_string("instance.cfg")? else {
        return Ok(false);
    };
    let Some(new) = stage.read_to_string("instance.cfg")? else {
        return Ok(false);
    };
    let (base, stats) = split_runtime(&old);
    let (next, mut values) = split_runtime(&new);
    if cfg_hash(&base) != cfg_hash(&next) && !matches_cfg_base(&base, manifest) {
        return Ok(false);
    }
    if stats.is_empty() {
        return Ok(true);
    }
    let eol = if new.contains("\r\n") { "\r\n" } else { "\n" };
    values.extend(stats);
    let mut result = String::new();
    let mut inserted = false;
    for line in next.split_inclusive('\n') {
        result.push_str(line);
        if !inserted && line.trim() == "[General]" {
            if !result.ends_with('\n') {
                result.push_str(eol);
            }
            for (k, v) in &values {
                result.push_str(&format!("{k}={v}{eol}"));
            }
            inserted = true;
        }
    }
    if !inserted {
        return Ok(false);
    }
    stage.write_file("instance.cfg", result, true)?;
    Ok(true)
}

fn copy_personal_file(
    previous: &crate::confined_output::ConfinedOutput,
    stage: &crate::confined_output::ConfinedOutput,
    name: &str,
    expected: &str,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let mut source = previous
        .open_file(name)?
        .ok_or("기존 사용자 파일이 사라졌습니다")?;
    let mut dest = stage.create_file(name, false)?;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        check_cancelled(cancel)?;
        let count = source
            .read(&mut buf)
            .map_err(|e| format!("사용자 파일 읽기 실패 {name}: {e}"))?;
        if count == 0 {
            break;
        }
        digest.update(&buf[..count]);
        dest.write_all(&buf[..count])
            .map_err(|e| format!("사용자 파일 보존 실패 {name}: {e}"))?;
    }
    if format!("{:x}", digest.finalize()) != expected {
        return Err(format!("보존 중 파일이 바뀌어 설치를 중단했습니다: {name}"));
    }
    Ok(())
}

/// Caller owns a unique stage outside Prism's instances directory.
#[cfg(test)]
pub fn merge_into_stage(
    stage: &Path,
    target: &Path,
    source_id: &str,
) -> Result<PreparedInstall, String> {
    prepare_install(stage, target, source_id, &CancellationToken::new())
}

/// All writes stay in the disposable stage until the final commit.
pub fn prepare_install(
    stage: &Path,
    target: &Path,
    source_id: &str,
    cancel: &CancellationToken,
) -> Result<PreparedInstall, String> {
    merge_into_stage_with_available(stage, target, source_id, cancel, |path| {
        fs2::available_space(path).map_err(|e| format!("남은 저장 공간 확인 실패: {e}"))
    })
}

fn merge_into_stage_with_available(
    stage: &Path,
    target: &Path,
    source_id: &str,
    cancel: &CancellationToken,
    available: impl Fn(&Path) -> Result<u64, String>,
) -> Result<PreparedInstall, String> {
    if !stage.is_dir() {
        return Err("준비한 인스턴스가 없습니다".into());
    }
    if stage.join(MANIFEST).exists() {
        return Err("팩에 앱 관리 파일 목록과 충돌하는 파일이 있습니다".into());
    }
    let stage_entries = checked_entries(stage, cancel)?;
    let baseline = capture_with_cancel(target, cancel)?;
    let old_manifest = read_manifest(target)?;
    if old_manifest
        .as_ref()
        .is_some_and(|old| old.source_id != source_id)
    {
        return Err("기존 인스턴스가 다른 원본에 속합니다. 자동 덮어쓰기를 보류합니다".into());
    }
    let empty = Tree::new();
    let previous = baseline.as_ref().unwrap_or(&empty);
    let worlds: std::collections::HashSet<_> =
        previous.keys().filter_map(|name| world(name)).collect();
    let personal_files: std::collections::HashSet<_> = previous
        .iter()
        .filter(|(name, hash)| hash.is_some() && personal(name))
        .map(|(name, _)| name.to_lowercase())
        .collect();
    let stage_output = crate::confined_output::ConfinedOutput::open(stage)?;
    let previous_output = baseline
        .as_ref()
        .map(|_| crate::confined_output::ConfinedOutput::open(target))
        .transpose()?;
    let mut new_files = BTreeMap::new();
    let mut cfg_base = None;
    let mut compatible_cfg = false;
    for (relative, path, is_dir) in stage_entries {
        check_cancelled(cancel)?;
        if is_dir {
            continue;
        }
        if world(&relative).is_some_and(|folder| worlds.contains(&folder))
            || (old_manifest.is_some() && personal_files.contains(&relative.to_lowercase()))
        {
            // The stage is temporary. Existing files are never modified.
            stage_output.remove_file(&relative)?;
            continue;
        }
        if relative == "instance.cfg" {
            if let (Some(output), Some(manifest)) = (&previous_output, &old_manifest) {
                compatible_cfg = preserve_play_time(&stage_output, output, manifest)?;
            }
            if let Some(cfg) = stage_output.read_to_string(&relative)? {
                cfg_base = Some(cfg_hash(&split_runtime(&cfg).0));
            }
        }
        new_files.insert(relative, sha256_file(&path, cancel)?);
    }

    let mut preserve_bytes = 0u64;
    let mut preserve = Vec::new();
    for (name, hash) in previous {
        if name == MANIFEST {
            continue;
        }
        let Some(actual) = hash else { continue };
        let unchanged = !personal(name)
            && old_manifest
                .as_ref()
                .and_then(|m| m.files.get(name))
                .is_some_and(|h| h.eq_ignore_ascii_case(actual));
        if let Some(next) = new_files.get(name) {
            if !unchanged && actual != next && !(name == "instance.cfg" && compatible_cfg) {
                return Err(format!("사용자가 수정한 파일과 새 팩이 충돌합니다: {name}"));
            }
        } else if !unchanged {
            let len = fs::metadata(target.join(name))
                .map_err(|e| format!("보존 파일 크기 확인 실패: {e}"))?
                .len();
            preserve_bytes = preserve_bytes
                .checked_add(len)
                .ok_or("보존 파일 크기 계산 범위 초과")?;
            preserve.push((name, actual));
        }
    }
    if available(stage)? < preserve_bytes.saturating_add(1024 * 1024) {
        return Err(format!("재가져오기 준비 공간 부족: 사용자 파일 {preserve_bytes} bytes 보존에 필요한 여유 공간을 확보하세요"));
    }
    if let Some(output) = &previous_output {
        for (name, hash) in previous {
            check_cancelled(cancel)?;
            if hash.is_none() {
                stage_output.create_dir(name)?;
            }
        }
        for (name, hash) in preserve {
            copy_personal_file(output, &stage_output, name, hash, cancel)?;
        }
    }
    check_cancelled(cancel)?;
    // Personal data is never considered obsolete managed content, including
    // files that originally shipped with a pack using an older manifest.
    new_files.retain(|name, _| !personal(name));
    let manifest = ManagedManifest {
        schema_version: 1,
        source_id: source_id.to_string(),
        files: new_files,
        cfg_base,
    };
    let mut file = stage_output.create_file(MANIFEST, false)?;
    serde_json::to_writer_pretty(&mut file, &manifest)
        .map_err(|e| format!("관리 파일 목록 쓰기 실패: {e}"))?;
    file.write_all(b"\n").map_err(|e| e.to_string())?;
    file.sync_all()
        .map_err(|e| format!("관리 파일 목록 동기화 실패: {e}"))?;
    Ok(PreparedInstall {
        stage: stage.to_owned(),
        target: target.to_owned(),
        source_id: source_id.to_owned(),
        baseline,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_initial_journal_failure_is_clean(stop: CommitCheckpoint) {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("PrismData");
        let target = data.join("instances/pack");
        let stage = data.join(".auto-tong-stage-test/instances/pack");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(target.join("marker"), b"old").unwrap();
        fs::write(stage.join("marker"), b"new").unwrap();

        let existing_journal = data.join(".auto-tong-journal-existing.json");
        let existing_backup = data.join(".auto-tong-backup-existing");
        fs::write(&existing_journal, b"existing journal").unwrap();
        fs::create_dir(&existing_backup).unwrap();
        fs::write(existing_backup.join("marker"), b"existing backup").unwrap();

        assert!(
            commit_stage_with_hook(&stage, &target, "source", "pack.zip", 1, |point| {
                if point == stop {
                    Err("injected initial journal failure".into())
                } else {
                    Ok(())
                }
            })
            .is_err()
        );

        assert_eq!(fs::read(target.join("marker")).unwrap(), b"old");
        assert_eq!(fs::read(stage.join("marker")).unwrap(), b"new");
        assert_eq!(fs::read(&existing_journal).unwrap(), b"existing journal");
        assert_eq!(
            fs::read(existing_backup.join("marker")).unwrap(),
            b"existing backup"
        );
        let mut artifacts: Vec<_> = fs::read_dir(&data)
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name().to_string_lossy().to_string();
                (name.starts_with(".auto-tong-journal-") || name.starts_with(".auto-tong-backup-"))
                    .then_some(name)
            })
            .collect();
        artifacts.sort();
        assert_eq!(
            artifacts,
            vec![
                ".auto-tong-backup-existing".to_string(),
                ".auto-tong-journal-existing.json".to_string()
            ]
        );
    }

    #[test]
    fn reimport_preserves_user_files_and_removes_only_unchanged_managed_files() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("installed");
        let first = root.path().join("first");
        fs::create_dir_all(first.join("mods")).unwrap();
        fs::write(first.join("mods/old.jar"), b"old").unwrap();
        fs::write(first.join("instance.cfg"), b"cfg1").unwrap();
        merge_into_stage(&first, &target, "source-a").unwrap();
        fs::rename(&first, &target).unwrap();
        fs::write(target.join("options.txt"), b"user choices").unwrap();
        fs::create_dir_all(target.join("saves/world")).unwrap();
        fs::write(target.join("saves/world/level.dat"), b"world").unwrap();
        fs::create_dir_all(target.join("screenshots")).unwrap();
        fs::write(target.join("screenshots/capture.png"), b"picture").unwrap();
        fs::create_dir_all(target.join("config")).unwrap();
        fs::write(target.join("config/user.toml"), b"user config").unwrap();

        let next = root.path().join("next");
        fs::create_dir_all(next.join("mods")).unwrap();
        fs::write(next.join("mods/new.jar"), b"new").unwrap();
        fs::write(next.join("instance.cfg"), b"cfg2").unwrap();
        merge_into_stage(&next, &target, "source-a").unwrap();
        assert!(!next.join("mods/old.jar").exists());
        assert_eq!(fs::read(next.join("mods/new.jar")).unwrap(), b"new");
        assert_eq!(fs::read(next.join("options.txt")).unwrap(), b"user choices");
        assert_eq!(
            fs::read(next.join("saves/world/level.dat")).unwrap(),
            b"world"
        );
        assert_eq!(
            fs::read(next.join("screenshots/capture.png")).unwrap(),
            b"picture"
        );
        assert_eq!(
            fs::read(next.join("config/user.toml")).unwrap(),
            b"user config"
        );
        assert_eq!(fs::read(next.join("instance.cfg")).unwrap(), b"cfg2");
    }

    #[test]
    fn edited_owned_file_and_unknown_collision_block_reimport() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("installed");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("options.txt"), b"user").unwrap();
        let next = root.path().join("next");
        fs::create_dir_all(&next).unwrap();
        fs::write(next.join("options.txt"), b"pack").unwrap();
        assert!(merge_into_stage(&next, &target, "source-a").is_err());
        assert_eq!(fs::read(target.join("options.txt")).unwrap(), b"user");

        fs::remove_file(next.join("options.txt")).unwrap();
        fs::write(next.join("mods.jar"), b"original").unwrap();
        merge_into_stage(&next, &target, "source-a").unwrap();
        fs::rename(&target, root.path().join("legacy")).unwrap();
        fs::rename(&next, &target).unwrap();
        fs::write(target.join("mods.jar"), b"user edit").unwrap();
        let third = root.path().join("third");
        fs::create_dir_all(&third).unwrap();
        fs::write(third.join("mods.jar"), b"update").unwrap();
        assert!(merge_into_stage(&third, &target, "source-a").is_err());
        assert_eq!(fs::read(target.join("mods.jar")).unwrap(), b"user edit");
    }

    #[test]
    fn cancelling_at_preservation_does_not_publish_a_partial_world_or_manifest() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("instances/p");
        let stage = root.path().join("temp/instances/p");
        put(&target, ".minecraft/saves/world/level.dat", "original");
        put(&stage, "instance.cfg", "[General]\nname=New");
        let before = capture(&target).unwrap();
        let cancel = CancellationToken::new();
        let result = merge_into_stage_with_available(&stage, &target, "id", &cancel, |_| {
            cancel.cancel();
            Ok(u64::MAX)
        });
        assert!(result.unwrap_err().contains("취소"));
        assert!(!stage.join(MANIFEST).exists());
        assert_eq!(capture(&target).unwrap(), before);
        assert!(!stage.join(".minecraft/saves/world/level.dat").exists());
    }

    #[test]
    fn insufficient_space_blocks_copy_before_changing_installed_instance() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("installed");
        let stage = root.path().join("stage");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(target.join("options.txt"), b"user data").unwrap();
        fs::write(stage.join("new.jar"), b"pack data").unwrap();
        let error = merge_into_stage_with_available(
            &stage,
            &target,
            "source",
            &CancellationToken::new(),
            |_| Ok(0),
        )
        .unwrap_err();
        assert!(error.contains("공간 부족"));
        assert_eq!(fs::read(target.join("options.txt")).unwrap(), b"user data");
        assert!(!stage.join(MANIFEST).exists());
    }

    #[test]
    fn initial_journal_write_failure_leaves_no_artifacts_or_changes() {
        assert_initial_journal_failure_is_clean(CommitCheckpoint::InitialJournalWrite);
    }

    #[test]
    fn initial_journal_publish_failure_leaves_no_artifacts_or_changes() {
        assert_initial_journal_failure_is_clean(CommitCheckpoint::InitialJournalPublish);
    }

    #[test]
    fn initial_journal_collision_preserves_existing_file_and_instances() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("PrismData");
        let target = data.join("instances/pack");
        let stage = data.join(".auto-tong-stage-test/instances/pack");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(target.join("marker"), b"old").unwrap();
        fs::write(stage.join("marker"), b"new").unwrap();

        let mut collision_path = None;
        let result = commit_stage_with_hook(&stage, &target, "source", "pack.zip", 1, |point| {
            if point == CommitCheckpoint::InitialJournalPublish {
                let pending_name = fs::read_dir(&data)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
                    .find(|name| name.starts_with(".auto-tong-journal-write-"))
                    .unwrap();
                let path = data.join(format!(".auto-tong-journal-{pending_name}.json"));
                fs::write(&path, b"existing collision").unwrap();
                collision_path = Some(path);
            }
            Ok(())
        });

        assert!(result.is_err());
        let collision_path = collision_path.unwrap();
        assert_eq!(fs::read(&collision_path).unwrap(), b"existing collision");
        assert_eq!(fs::read(target.join("marker")).unwrap(), b"old");
        assert_eq!(fs::read(stage.join("marker")).unwrap(), b"new");
        assert!(!fs::read_dir(&data).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".auto-tong-backup-")));
        assert!(!fs::read_dir(&data).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".auto-tong-journal-write-")));
    }

    #[test]
    fn interrupted_commit_restores_old_instance_at_each_checkpoint() {
        for stop in [
            CommitCheckpoint::Prepared,
            CommitCheckpoint::BackupRenamed,
            CommitCheckpoint::BackupRecorded,
            CommitCheckpoint::StageRenamed,
            CommitCheckpoint::InstalledRecorded,
        ] {
            let root = tempfile::tempdir().unwrap();
            let data = root.path().join("PrismData");
            let instances = data.join("instances");
            let target = instances.join("pack");
            let stage = data
                .join(".auto-tong-stage-test")
                .join("instances")
                .join("pack");
            fs::create_dir_all(&target).unwrap();
            fs::create_dir_all(&stage).unwrap();
            fs::write(target.join("marker"), b"old").unwrap();
            fs::write(stage.join("marker"), b"new").unwrap();
            assert!(
                commit_stage_with_hook(&stage, &target, "source", "pack.zip", 1, |point| {
                    if point == stop {
                        Err("simulated crash".into())
                    } else {
                        Ok(())
                    }
                })
                .is_err()
            );
            recover_journals(&data, |_, _, _| false).unwrap();
            assert_eq!(fs::read(target.join("marker")).unwrap(), b"old", "{stop:?}");
            assert!(!fs::read_dir(&data).unwrap().any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".auto-tong-journal-")));
        }
    }

    #[test]
    fn recorded_commit_is_kept_and_backup_cleaned_after_restart() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("PrismData");
        let instances = data.join("instances");
        let target = instances.join("pack");
        let stage = data
            .join(".auto-tong-stage-test")
            .join("instances")
            .join("pack");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(target.join("marker"), b"old").unwrap();
        fs::write(stage.join("marker"), b"new").unwrap();
        let receipt = commit_stage(&stage, &target, "source", "pack.zip", 2).unwrap();
        drop(receipt);
        recover_journals(&data, |key, modified, _| key == "pack.zip" && modified == 2).unwrap();
        assert_eq!(fs::read(target.join("marker")).unwrap(), b"new");
        assert!(!fs::read_dir(&data).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".auto-tong-backup-")));
    }

    #[test]
    fn damaged_journal_blocks_automatic_recovery() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join(".auto-tong-journal-bad.json"), b"{").unwrap();
        assert!(recover_journals(root.path(), |_, _, _| false).is_err());
        assert!(root.path().join(".auto-tong-journal-bad.json").exists());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn locked_existing_file_defers_commit_and_keeps_old_instance() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("PrismData");
        let target = data.join("instances/pack");
        let stage = data.join(".auto-tong-stage-test/instances/pack");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(target.join("marker"), b"old").unwrap();
        fs::write(stage.join("marker"), b"new").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(target.join("marker"))
            .unwrap();
        assert!(commit_stage(&stage, &target, "source", "pack.zip", 1).is_err());
        assert!(target.exists());
        drop(lock);
        recover_journals(&data, |_, _, _| false).unwrap();
        assert_eq!(fs::read(target.join("marker")).unwrap(), b"old");
    }

    fn put(dir: &Path, name: &str, bytes: &str) {
        let file = dir.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }

    #[test]
    fn bundled_world_is_kept_as_a_unit_across_omissions_and_name_collisions() {
        for game in [".minecraft/", "minecraft/", ""] {
            let d = tempfile::tempdir().unwrap();
            let target = d.path().join("instances/p");
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            let s1 = d.path().join("stage1/instances/p");
            let first = s1.join(game);
            put(&first, "saves/Island/level.dat", "initial");
            put(&first, "saves/Island/region/r.0.0.mca", "original chunk");
            put(&first, "options.txt", "my options");
            put(&first, "servers.dat", "my list");
            put(&first, "screenshots/a.png", "original");
            put(&first, "mods/old.jar", "obsolete");
            merge_into_stage(&s1, &target, "id")
                .unwrap()
                .commit("id", 1)
                .unwrap()
                .finish()
                .unwrap();
            // Simulate a v0.3.1 manifest which still claims the bundled files.
            let mut legacy = read_manifest(&target).unwrap().unwrap();
            for rel in [
                "saves/Island/level.dat",
                "saves/Island/region/r.0.0.mca",
                "options.txt",
                "servers.dat",
                "screenshots/a.png",
            ] {
                let name = format!("{game}{rel}");
                legacy.files.insert(
                    name.clone(),
                    sha256_file(&target.join(&name), &CancellationToken::new()).unwrap(),
                );
            }
            fs::write(target.join(MANIFEST), serde_json::to_vec(&legacy).unwrap()).unwrap();
            put(&target.join(game), "saves/Island/level.dat", "player edit");
            for n in [2, 3] {
                let stage = d.path().join(format!("stage{n}/instances/p"));
                let new = stage.join(game);
                put(&new, "mods/new.jar", "current");
                if n == 3 {
                    put(&new, "saves/Island/level.dat", "another world");
                    put(&new, "saves/Island/region/r.2.0.mca", "foreign chunk");
                    put(&new, "saves/Island/region/r.0.0.mca", "bad overwrite");
                    put(&new, "saves/Other/level.dat", "fresh world");
                    put(&new, "options.txt", "pack options");
                    put(&new, "screenshots/a.png", "pack image");
                }
                merge_into_stage(&stage, &target, "id")
                    .unwrap()
                    .commit("id", n)
                    .unwrap()
                    .finish()
                    .unwrap();
                let live = target.join(game);
                for (file, content) in [
                    ("saves/Island/level.dat", "player edit"),
                    ("saves/Island/region/r.0.0.mca", "original chunk"),
                    ("options.txt", "my options"),
                    ("servers.dat", "my list"),
                    ("screenshots/a.png", "original"),
                ] {
                    assert_eq!(fs::read_to_string(live.join(file)).unwrap(), content);
                }
                assert!(!live.join("mods/old.jar").exists());
                assert!(!live.join("saves/Island/region/r.2.0.mca").exists());
                assert!(live.join("mods/new.jar").exists());
                if n == 3 {
                    assert!(live.join("saves/Other/level.dat").exists())
                }
                assert!(!read_manifest(&target)
                    .unwrap()
                    .unwrap()
                    .files
                    .keys()
                    .any(|key| personal(key)));
            }
        }
    }

    #[test]
    fn late_modification_addition_and_deletion_abort_and_restore_the_target() {
        for kind in ["modified", "added", "deleted"] {
            let d = tempfile::tempdir().unwrap();
            let target = d.path().join("instances/p");
            let stage = d.path().join("stage/instances/p");
            put(&target, ".minecraft/options.txt", "before");
            put(&stage, ".minecraft/mods/new.jar", "test");
            let prepared = merge_into_stage(&stage, &target, "id").unwrap();
            match kind {
                "modified" => put(&target, ".minecraft/options.txt", "change"),
                "added" => put(&target, ".minecraft/saves/new/level.dat", "my world"),
                _ => fs::remove_file(target.join(".minecraft/options.txt")).unwrap(),
            }
            let after = capture(&target).unwrap();
            assert!(prepared
                .commit("id", 1)
                .err()
                .unwrap()
                .contains("기존 파일이 바뀌었습니다"));
            assert_eq!(capture(&target).unwrap(), after);
            assert_eq!(recover_journals(d.path(), |_, _, _| false).unwrap(), 0);
            assert_eq!(capture(&target).unwrap(), after);
        }
    }

    #[cfg(windows)]
    #[test]
    fn locked_journal_cleanup_does_not_move_restored_world_on_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("instances/p");
        let stage = d.path().join("stage/instances/p");
        put(&target, "marker", "old");
        put(&stage, "marker", "new");
        let receipt = commit_stage(&stage, &target, "id", "id", 1).unwrap();
        let journal = d.path().join(receipt.token());
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&journal)
            .unwrap();
        for _ in 0..2 {
            assert!(recover_journals(d.path(), |_, _, _| false)
                .unwrap_err()
                .contains("journal 정리 실패"));
            assert_eq!(fs::read(target.join("marker")).unwrap(), b"old");
        }
        drop(lock);
        assert_eq!(recover_journals(d.path(), |_, _, _| false).unwrap(), 1);
        assert_eq!(recover_journals(d.path(), |_, _, _| false).unwrap(), 0);
        assert_eq!(fs::read(target.join("marker")).unwrap(), b"old");
        let preserved: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .filter_map(|e| fs::read_to_string(e.unwrap().path().join("new/marker")).ok())
            .collect();
        assert_eq!(preserved, ["new"]);
    }

    #[test]
    fn prism_newlines_match_legacy_and_current_manifests_without_masking_edits() {
        let old = "[General]\r\nname=Old\r\n";
        let mut manifest = ManagedManifest {
            schema_version: 1,
            source_id: "id".to_owned(),
            cfg_base: None,
            files: BTreeMap::from([(
                "instance.cfg".into(),
                format!("{:x}", Sha256::digest(old.as_bytes())),
            )]),
        };
        for stored in [None, Some(cfg_hash(old))] {
            manifest.cfg_base = stored;
            assert!(matches_cfg_base("[General]\nname=Old", &manifest));
            assert!(matches_cfg_base("[General]\r\nname=Old\r\n", &manifest));
            assert!(!matches_cfg_base("[General]\nname=New", &manifest));
            assert!(!matches_cfg_base(
                "[General]\nname=Old\nJavaPath=other",
                &manifest
            ));
        }
    }

    #[test]
    fn prism_play_time_survives_updates_without_ignoring_other_config_edits() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("instances/p");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let first = root.path().join("one/instances/p");
        put(&first, "instance.cfg", "[General]\nname=Old\n");
        merge_into_stage(&first, &target, "id")
            .unwrap()
            .commit("id", 1)
            .unwrap()
            .finish()
            .unwrap();
        put(
            &target,
            "instance.cfg",
            "[General]\r\nname=Old\r\nlastLaunchTime=12345\r\ntotalTimePlayed=75\r\nlastTimePlayed=20\r\n",
        );
        let stage = root.path().join("two/instances/p");
        put(
            &stage,
            "instance.cfg",
            "[General]\nname=Next\ntotalTimePlayed=0\n",
        );
        merge_into_stage(&stage, &target, "id")
            .unwrap()
            .commit("id", 2)
            .unwrap()
            .finish()
            .unwrap();
        let result = fs::read_to_string(target.join("instance.cfg")).unwrap();
        assert!(result.contains("name=Next"));
        assert!(result.contains("totalTimePlayed=75"));
        assert!(result.contains("lastLaunchTime=12345"));
        assert_eq!(result.matches("totalTimePlayed=").count(), 1);
        put(
            &target,
            "instance.cfg",
            "[General]\nname=Personal\nlastTimePlayed=40\n",
        );
        put(&stage, "instance.cfg", "[General]\nname=Another\n");
        assert!(merge_into_stage(&stage, &target, "id")
            .unwrap_err()
            .contains("충돌"));
        assert!(fs::read_to_string(target.join("instance.cfg"))
            .unwrap()
            .contains("Personal"));
    }
}
