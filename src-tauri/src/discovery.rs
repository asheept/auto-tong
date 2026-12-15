//! Read-only path suggestions. Saving is a separate, explicit action.
use crate::prismlauncher;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct Paths {
    drive: String,
    exe: String,
    data: String,
    problem: Option<String>,
}

impl Paths {
    pub fn validate(self) -> Result<(), String> {
        self.problem.map_or(Ok(()), Err)
    }
}

fn tong_under(root: &Path) -> Option<PathBuf> {
    ["공유 드라이브", "Shared drives"]
        .iter()
        .map(|name| root.join(name).join("Tong"))
        .find(|path| path.is_dir())
}

fn unique_existing(paths: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut found = None::<PathBuf>;
    for path in paths {
        if let Some(previous) = &found {
            if !previous
                .to_string_lossy()
                .eq_ignore_ascii_case(&path.to_string_lossy())
            {
                return None;
            }
        } else {
            found = Some(path);
        }
    }
    found
}

fn find_tong(preferred: &Path, others: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    tong_under(preferred).or_else(|| unique_existing(others.filter_map(|root| tong_under(&root))))
}

fn suggested_drive() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let others = ('A'..='Z')
        .filter(|letter| *letter != 'G')
        .map(|letter| PathBuf::from(format!(r"{letter}:\")));
    find_tong(Path::new(r"G:\"), others)
}

#[cfg(target_os = "windows")]
fn running_launcher() -> Vec<PathBuf> {
    use std::os::windows::process::CommandExt;
    // Portable copies have no fixed installation directory.
    let query = r#"[Console]::OutputEncoding = [Text.UTF8Encoding]::new()
Get-Process -Name prismlauncher -ErrorAction SilentlyContinue | ForEach-Object { $_.Path }"#;
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", query])
        .creation_flags(0x08000000)
        .output()
        .ok()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(PathBuf::from)
                .filter(|path| path.is_file())
                .collect()
        })
        .unwrap_or_default()
}

fn suggested_launcher() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let running = running_launcher();
        if !running.is_empty() {
            return unique_existing(running.into_iter());
        }
    }
    let locations = [
        dirs::data_local_dir().map(|dir| dir.join("Programs")),
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        dirs::desktop_dir(),
    ];
    unique_existing(
        locations
            .into_iter()
            .flatten()
            .map(|dir| dir.join("PrismLauncher").join("prismlauncher.exe"))
            .filter(|file| file.is_file()),
    )
}

fn fill_missing(value: String, suggestion: impl FnOnce() -> Option<PathBuf>) -> String {
    if value.is_empty() {
        suggestion()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        value
    }
}

pub fn inspect(drive: String, exe: String, data: String, suggest: bool) -> Paths {
    let (drive, exe) = if suggest {
        (
            fill_missing(drive, suggested_drive),
            fill_missing(exe, suggested_launcher),
        )
    } else {
        (drive, exe)
    };
    let launcher_ready = Path::new(&exe).is_file();
    let result = if launcher_ready {
        prismlauncher::prism_data_dir(&exe, &data)
    } else {
        Err("PrismLauncher 실행 파일을 선택해 주세요.".into())
    };
    let problem = if !Path::new(&drive).is_dir() {
        Some("공유 폴더를 찾지 못했어요. Drive 연결을 확인하거나 폴더를 직접 선택해 주세요.".into())
    } else {
        result.as_ref().err().cloned()
    };
    Paths {
        drive,
        exe,
        data: result
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or(data),
        problem,
    }
}

#[tauri::command]
pub async fn detect_paths(drive: String, exe: String, data: String) -> Result<Paths, String> {
    check_paths(drive, exe, data, true).await
}

pub async fn check_paths(
    drive: String,
    exe: String,
    data: String,
    suggest: bool,
) -> Result<Paths, String> {
    // A disconnected mount must not leave manual selection disabled indefinitely.
    let task = tauri::async_runtime::spawn_blocking(move || inspect(drive, exe, data, suggest));
    tokio::time::timeout(std::time::Duration::from_secs(6), task)
        .await
        .map_err(|_| {
            "경로 확인이 지연되고 있습니다. Drive 연결을 확인하거나 직접 선택하세요.".to_string()
        })?
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn prefers_tong_and_requires_a_unique_alternative_mount() {
        let tmp = tempfile::tempdir().unwrap();
        let g = tmp.path().join("G");
        let h = tmp.path().join("H");
        let j = tmp.path().join("J");
        let other = || [h.clone(), j.clone()].into_iter();
        fs::create_dir_all(h.join("Shared drives/Tong")).unwrap();
        assert_eq!(find_tong(&g, other()), Some(h.join("Shared drives/Tong")));
        fs::create_dir_all(j.join("공유 드라이브/Tong")).unwrap();
        assert_eq!(find_tong(&g, other()), None);
        fs::create_dir_all(g.join("공유 드라이브/Tong")).unwrap();
        assert_eq!(find_tong(&g, other()), Some(g.join("공유 드라이브/Tong")));
    }

    #[test]
    fn saving_never_fills_missing_paths_implicitly() {
        let empty = inspect(String::new(), String::new(), String::new(), false);
        assert!(empty.drive.is_empty() && empty.exe.is_empty() && empty.data.is_empty());
        assert!(empty.validate().is_err());
    }

    #[test]
    fn suggestions_never_replace_saved_locations() {
        assert_eq!(
            fill_missing("manual".into(), || panic!("unexpected discovery")),
            "manual"
        );
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().to_string_lossy().into_owned();
        let exe = d.path().join("prismlauncher.exe");
        fs::write(&exe, "").unwrap();
        let exe = exe.to_string_lossy().into_owned();
        let result = inspect(folder.clone(), exe.clone(), folder.clone(), true);
        assert!(result.problem.is_some());
        assert!(!d.path().join("instances").exists());
        fs::create_dir(d.path().join("instances")).unwrap();
        let result = inspect(folder.clone(), exe.clone(), folder.clone(), true);
        assert_eq!(result.drive, folder);
        assert_eq!(result.exe, exe);
        assert_eq!(result.data, folder);
        result.validate().unwrap();
    }
}
