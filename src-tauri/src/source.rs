use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub size: u64,
    pub modified_nanos: u128,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct SourceIdentity {
    pub id: String,
    pub root: String,
    pub relative_path: String,
    pub suggested_instance_id: String,
}

pub(crate) fn normalized_root(root: &Path) -> Result<String, String> {
    let path = fs::canonicalize(root).map_err(|e| format!("원본 루트 확인 실패: {e}"))?;
    let text = path
        .to_str()
        .ok_or("원본 루트 이름이 UTF-8이 아닙니다")?
        .replace('\\', "/");
    #[cfg(target_os = "windows")]
    let text = text.to_lowercase();
    Ok(text.trim_end_matches('/').to_string())
}

pub fn identify(root: &Path, relative: &str, stem: &str) -> Result<SourceIdentity, String> {
    identify_in(&normalized_root(root)?, relative, stem)
}

pub(crate) fn identify_in(
    root: &str,
    relative: &str,
    stem: &str,
) -> Result<SourceIdentity, String> {
    crate::import_path::safe_relative(relative)?;
    let relative_path = relative.replace('\\', "/");
    #[cfg(target_os = "windows")]
    let relative_path = relative_path.to_lowercase();
    let digest = Sha256::digest(format!("{root}\0{relative_path}").as_bytes());
    let digest_hex = format!("{:x}", digest);
    let id = format!("source-{digest_hex}");
    let display: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '@') {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    let display = display.trim_matches('-');
    let display = if display.is_empty() { "pack" } else { display };
    let suggested_instance_id = format!("{}-{}", display, &digest_hex[..4]);
    crate::import_path::safe_relative(&suggested_instance_id)?;
    Ok(SourceIdentity {
        id,
        root: root.to_owned(),
        relative_path,
        suggested_instance_id,
    })
}

pub(crate) fn observed_metadata(path: &Path) -> Result<(u64, u128), String> {
    let metadata = fs::metadata(path).map_err(|e| format!("원본 파일 정보 읽기 실패: {e}"))?;
    if !metadata.is_file() {
        return Err("원본이 일반 파일이 아닙니다".into());
    }
    let modified = metadata
        .modified()
        .map_err(|e| format!("원본 수정 시간 읽기 실패: {e}"))?
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("원본 수정 시간이 잘못되었습니다: {e}"))?
        .as_nanos();
    Ok((metadata.len(), modified))
}

pub struct SourceSnapshot {
    _directory: tempfile::TempDir,
    pub archive: PathBuf,
    pub fingerprint: Fingerprint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadStep {
    Checking,
    Copying,
    Verifying,
}

fn sha256_file(
    path: &Path,
    step: ReadStep,
    progress: &mut impl FnMut(ReadStep, u64) -> Result<(), String>,
) -> Result<String, String> {
    let mut bytes = 0u64;
    progress(step, 0)?;
    let mut input = fs::File::open(path).map_err(|e| format!("원본 해시 열기 실패: {e}"))?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = input
            .read(&mut buffer)
            .map_err(|e| format!("원본 해시 읽기 실패: {e}"))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        bytes += count as u64;
        progress(step, bytes)?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// Compare same-size candidates without writing a temporary copy.
pub(crate) fn probe_with(
    path: &Path,
    progress: &mut impl FnMut(ReadStep, u64) -> Result<(), String>,
) -> Result<Option<Fingerprint>, String> {
    let (size, modified_nanos) = observed_metadata(path)?;
    if size == 0 {
        return Ok(None);
    }
    let sha256 = sha256_file(path, ReadStep::Checking, progress)?;
    if observed_metadata(path)? != (size, modified_nanos) {
        return Ok(None);
    }
    Ok(Some(Fingerprint {
        size,
        modified_nanos,
        sha256,
    }))
}

fn copy_verified(
    path: &Path,
    progress: &mut impl FnMut(ReadStep, u64) -> Result<(), String>,
) -> Result<Option<SourceSnapshot>, String> {
    progress(ReadStep::Copying, 0)?;
    let (size, modified_nanos) = observed_metadata(path)?;
    if size == 0 {
        return Ok(None);
    }
    let name = path.file_name().ok_or("원본 파일 이름 없음")?;
    let directory = tempfile::Builder::new()
        .prefix("auto-tong-source-")
        .tempdir()
        .map_err(|e| format!("원본 snapshot 폴더 생성 실패: {e}"))?;
    let archive = directory.path().join(name);
    let mut input = fs::File::open(path).map_err(|e| format!("원본 열기 실패: {e}"))?;
    let mut output =
        fs::File::create(&archive).map_err(|e| format!("원본 snapshot 생성 실패: {e}"))?;
    let mut hash = Sha256::new();
    let mut copied = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = input
            .read(&mut buffer)
            .map_err(|e| format!("원본 복사 읽기 실패: {e}"))?;
        if count == 0 {
            break;
        }
        output
            .write_all(&buffer[..count])
            .map_err(|e| format!("원본 snapshot 쓰기 실패: {e}"))?;
        hash.update(&buffer[..count]);
        copied += count as u64;
        progress(ReadStep::Copying, copied)?;
    }
    output
        .sync_all()
        .map_err(|e| format!("원본 snapshot 동기화 실패: {e}"))?;
    let copied_hash = format!("{:x}", hash.finalize());
    let (after_size, after_modified) = observed_metadata(path)?;
    if copied != size
        || after_size != size
        || after_modified != modified_nanos
        || sha256_file(path, ReadStep::Verifying, progress)? != copied_hash
        || observed_metadata(path)? != (size, modified_nanos)
    {
        return Ok(None);
    }
    Ok(Some(SourceSnapshot {
        _directory: directory,
        archive,
        fingerprint: Fingerprint {
            size,
            modified_nanos,
            sha256: copied_hash,
        },
    }))
}

/// All candidates begin stabilizing as soon as their metadata is observed.
/// Reading earlier files counts towards the one-second quiet window.
pub(crate) async fn snapshot_when_stable(
    path: &Path,
    before: (u64, u128),
    since: std::time::Instant,
    progress: &mut impl FnMut(ReadStep, u64) -> Result<(), String>,
) -> Result<Option<SourceSnapshot>, String> {
    tokio::time::sleep_until((since + Duration::from_secs(1)).into()).await;
    if observed_metadata(path)? != before || before.0 == 0 {
        return Ok(None);
    }
    let Some(snapshot) = copy_verified(path, progress)? else {
        return Ok(None);
    };
    if (
        snapshot.fingerprint.size,
        snapshot.fingerprint.modified_nanos,
    ) != before
    {
        return Ok(None);
    }
    Ok(Some(snapshot))
}

#[cfg(test)]
pub fn probe_fingerprint(path: &Path) -> Result<Option<Fingerprint>, String> {
    probe_with(path, &mut |_, _| Ok(()))
}

#[cfg(test)]
fn copy_snapshot_with(
    path: &Path,
    mut after_chunk: impl FnMut(),
) -> Result<SourceSnapshot, String> {
    copy_verified(path, &mut |step, n| {
        if step == ReadStep::Copying && n > 0 {
            after_chunk();
        }
        Ok(())
    })?
    .ok_or_else(|| "복사 중 원본이 바뀌었습니다".into())
}

pub fn observed_seconds(fingerprint: &Fingerprint) -> u64 {
    (fingerprint.modified_nanos / 1_000_000_000) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_names_root_changes_and_windows_spelling_have_stable_distinct_ids() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let a = identify(root.path(), "a/pack.zip", "pack").unwrap();
        let b = identify(root.path(), "b/pack.zip", "pack").unwrap();
        let moved = identify(other.path(), "a/pack.zip", "pack").unwrap();
        assert_ne!(a.id, b.id);
        assert_ne!(a.id, moved.id);
        #[cfg(target_os = "windows")]
        {
            let spelling = identify(root.path(), "A\\PACK.ZIP", "pack").unwrap();
            assert_eq!(a.id, spelling.id);
        }
    }

    #[test]
    fn identity_keeps_full_hash_and_uses_safe_four_digit_display_suffix() {
        let root = tempfile::tempdir().unwrap();
        let identity = identify(root.path(), "nested/pack.zip", "@pack").unwrap();
        let digest = identity.id.strip_prefix("source-").unwrap();

        assert_eq!(digest.len(), 64);
        assert!(digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        assert_eq!(
            identity.suggested_instance_id,
            format!("@pack-{}", &digest[..4])
        );

        let long = identify(root.path(), "long.zip", &"a".repeat(80)).unwrap();
        assert_eq!(
            long.suggested_instance_id.rsplit_once('-').unwrap().0.len(),
            48
        );
        let fallback = identify(root.path(), "fallback.zip", "???").unwrap();
        assert!(fallback.suggested_instance_id.starts_with("pack-"));
    }

    #[test]
    fn same_size_same_time_change_and_copy_race_are_detected() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("pack.zip");
        fs::write(&source, b"first").unwrap();
        let first = copy_snapshot_with(&source, || {}).unwrap();
        let modified: std::time::SystemTime = fs::metadata(&source).unwrap().modified().unwrap();
        fs::write(&source, b"other").unwrap();
        fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        let second = copy_snapshot_with(&source, || {}).unwrap();
        assert_eq!(first.fingerprint.size, second.fingerprint.size);
        assert_eq!(
            first.fingerprint.modified_nanos,
            second.fingerprint.modified_nanos
        );
        assert_ne!(first.fingerprint.sha256, second.fingerprint.sha256);

        let mut changed = false;
        let error = copy_snapshot_with(&source, || {
            if !changed {
                fs::write(&source, b"third").unwrap();
                fs::File::options()
                    .write(true)
                    .open(&source)
                    .unwrap()
                    .set_times(fs::FileTimes::new().set_modified(modified))
                    .unwrap();
                changed = true;
            }
        })
        .err()
        .unwrap();
        assert!(error.contains("복사 중 원본이 바뀌었습니다"));
    }

    #[tokio::test]
    async fn snapshot_reads_a_new_archive_in_two_passes_and_stops_on_interruption() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.zip");
        let original = vec![0x55; 128 * 1024 + 5];
        fs::write(&path, &original).unwrap();
        let metadata = observed_metadata(&path).unwrap();
        let since = std::time::Instant::now() - Duration::from_secs(2);
        let mut passes = Vec::new();
        let mut copied = 0;
        let mut verified = 0;
        let snapshot = snapshot_when_stable(&path, metadata, since, &mut |step, n| {
            if n == 0 {
                passes.push(step);
            }
            match step {
                ReadStep::Copying => copied = n,
                ReadStep::Verifying => verified = n,
                ReadStep::Checking => panic!("unexpected extra probe"),
            }
            Ok(())
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(passes, [ReadStep::Copying, ReadStep::Verifying]);
        assert_eq!((copied, verified), (metadata.0, metadata.0));
        assert_eq!(fs::read(&snapshot.archive).unwrap(), original);
        let archive = snapshot.archive.clone();
        drop(snapshot);
        assert!(!archive.exists());
        let mut chunks = 0;
        let aborted = snapshot_when_stable(&path, metadata, since, &mut |step, n| {
            assert_eq!(step, ReadStep::Copying);
            if n > 0 {
                chunks += 1;
                return Err("interrupted".into());
            }
            Ok(())
        })
        .await;
        assert!(matches!(aborted,Err(reason) if reason=="interrupted"));
        assert_eq!(chunks, 1);
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[tokio::test]
    async fn change_mid_copy_is_a_retryable_deferral() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("pack.zip");
        fs::write(&source, b"first").unwrap();
        let observed = observed_metadata(&source).unwrap();
        let mut updated = false;
        let result = snapshot_when_stable(
            &source,
            observed,
            std::time::Instant::now() - Duration::from_secs(2),
            &mut |step, n| {
                if step == ReadStep::Copying && n > 0 && !updated {
                    fs::write(&source, b"new version").unwrap();
                    updated = true;
                }
                Ok(())
            },
        )
        .await;
        assert!(updated && result.unwrap().is_none());
    }

    #[tokio::test]
    async fn changing_during_the_quiet_window_defers_before_copying() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.mrpack");
        fs::write(&path, b"half").unwrap();
        let observed = observed_metadata(&path).unwrap();
        fs::write(&path, b"finished").unwrap();
        let since = std::time::Instant::now() - Duration::from_secs(2);
        let result = snapshot_when_stable(&path, observed, since, &mut |_, _| {
            panic!("unstable archive must not be copied")
        })
        .await;
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn probe_detects_same_size_same_time_change_without_copying() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("pack.zip");
        fs::write(&path, b"first").unwrap();
        let first = probe_fingerprint(&path).unwrap().unwrap();
        fs::write(&path, b"other").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_modified(UNIX_EPOCH + Duration::from_nanos(first.modified_nanos as u64)),
            )
            .unwrap();
        let second = probe_fingerprint(&path).unwrap().unwrap();
        assert_eq!(first.size, second.size);
        assert_eq!(first.modified_nanos, second.modified_nanos);
        assert_ne!(first.sha256, second.sha256);
    }
}
