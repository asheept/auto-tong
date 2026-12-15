# Auto-Tong 개발 및 운영 안내

[설치와 사용법으로 돌아가기](../README.md)

Windows에서 PrismLauncher의 모드팩을 동기화 폴더에서 자동으로 가져오는 Tauri 2 앱입니다. 코드 점검과 변경 계획은 [OpenSpec 안내](../openspec/README.md)에 있습니다.

## 개발 환경

- Node.js 22와 npm
- Rust stable의 `stable-x86_64-pc-windows-msvc` toolchain
- Visual Studio 2022 BuildTools의 C++ 빌드 도구와 Windows SDK
- Tauri 2의 Windows 빌드 환경(WebView2 포함)

이 개발 PC에서는 기본 `stable-x86_64-pc-windows-gnu` toolchain에 `dlltool`이 없어 MSVC toolchain을 명시해야 합니다. PowerShell에서 아래 명령을 실행합니다.

```powershell
cd src-tauri
cargo +stable-x86_64-pc-windows-msvc test --locked
cargo +stable-x86_64-pc-windows-msvc fmt --all -- --check
cargo +stable-x86_64-pc-windows-msvc clippy --all-targets --locked -- -D warnings
cd ..
node --check src/main.js
node --check src/stars.js
node --test src/progress-state.test.js
node --test src/update-state.test.js
node --test scripts/check-version.test.js
node --test scripts/check-capabilities.test.js
npm run check:version
```

앱 실행과 패키징은 저장소 루트에서 `npm ci`, `npm run dev`, `npm run build`를 사용합니다. 앱을 실행하면 감시 폴더와 PrismLauncher에 실제 쓰기가 발생할 수 있으므로 기능 검증에는 별도 설정과 임시 Prism 데이터 폴더를 사용합니다.

## 작업 상태

[OpenSpec 구현 작업](../openspec/changes/archive/2026-09-30-harden-auto-tong-import-workflow/tasks.md)의 체크박스는 검증이 끝난 항목만 완료로 표시합니다. 수정과 실제 Windows·Prism·WebView2 검증 결과는 [검증 기록](../openspec/changes/archive/2026-09-30-harden-auto-tong-import-workflow/verification-report.md)에 있습니다. 기준 명세는 `openspec/specs/`에 반영했습니다. 2026-09-30의 초기 진단은 수정 전 오류 동작을 재현한 자료로 보존합니다.

## MRPACK 다운로드 제한

운영 빌드는 HTTPS 다운로드와 HTTPS 리다이렉트만 허용합니다. 테스트 빌드의 로컬 fixture에는 `127.0.0.1` HTTP를 허용합니다. 사용자 정보가 포함된 URL은 거부합니다. 리다이렉트는 최대 5회, 연결 제한 시간은 10초, 데이터 읽기 대기는 30초, 요청 전체는 15분입니다. 파일 하나의 매니페스트 크기는 최대 512 MiB, 클라이언트 다운로드 대상 전체는 최대 4 GiB이며, 실제 수신량은 각 파일의 선언 크기를 넘을 수 없습니다. 오류는 해당 파일의 가져오기 실패로 표시합니다.

ZIP과 MRPACK 압축 파일은 대상 폴더를 만들기 전에 엔트리 20,000개, 파일 하나의 해제 크기 512 MiB, 전체 해제 크기 4 GiB 제한을 확인합니다. 초과하면 어떤 제한인지 오류에 표시합니다.

## Minecraft Java 요구사항

Java 버전은 [Prism의 Minecraft 버전 메타데이터](https://raw.githubusercontent.com/PrismLauncher/meta-launcher/master/net.minecraft/26.1.json)의 `compatibleJavaMajors`를 확인하고, UID·버전·요구 버전을 검증한 메타데이터만 캐시합니다. 네트워크 장애 시 확인된 1.16 이하, 1.17, 1.18–1.21 및 26.1 규칙을 사용합니다. Minecraft 26.1은 [공식 릴리스 노트](https://www.minecraft.net/en-us/article/minecraft-java-edition-26-1)에 따라 Java 25를 요구합니다. 알 수 없는 버전은 Java를 임의로 지정하지 않고 오류를 표시합니다.

Adoptium의 배포 메타데이터에서 SHA-256 체크섬을 확인하고, 다운로드한 압축 파일의 해시와 실행 파일 버전·아키텍처를 확인한 다음 Java 폴더를 교체합니다. Java 준비 실패는 가져오기 완료로 기록하지 않습니다. 버전을 판별할 수 없으면 팩의 Minecraft 버전 표기를 확인하고 네트워크 연결 후 이력의 해당 항목을 선택해 **다시 가져오기**를 실행합니다. 다운로드 또는 Java 검증 실패면 네트워크 연결, Prism 데이터 폴더의 쓰기 권한과 남은 저장 공간을 확인한 뒤 재시도합니다.

## 가져오기 검사와 처리 순서

- 이벤트 감시, 주기 확인, **지금 확인**, 이력에서의 재시도가 하나의 작업자를 공유합니다. 파일 확인 중 수동 요청이 오면 읽기 사이에서 양보합니다. 설치 중인 팩은 끝까지 처리하고 다음 검사로 넘어갑니다. 취소는 현재 작업에만 적용합니다.
- 명시적으로 다시 가져올 항목을 먼저 확인하고, 새 파일과 크기나 수정 시각이 바뀐 파일, 변경 이벤트가 있던 항목을 우선합니다. 자동 확인은 크기와 수정 시각이 같은 파일의 지문을 메모리에서 180초 미만 동안 재사용합니다. 이벤트가 잡힌 파일이나 **지금 확인**은 이를 건너뜁니다. 동일 내용의 수정 시각만 달라진 경우에는 재설치하지 않습니다.
- 각 후보의 크기와 수정 시각을 처음 확인한 시점부터 1초간 변하지 않았는지 봅니다. 새 파일과 크기가 달라진 파일은 복사 중 SHA-256을 계산하고 원본을 다시 읽어 대조합니다. 설치에는 검증한 임시 파일을 사용합니다. 검사나 복사 중 원본의 변경이 확인되면 약 3초 후 다음 확인을 예약합니다.
- 설치된 것으로 기록된 팩도 현재 위치의 `instance.cfg`와 `mmc-pack.json`을 확인합니다. 파일이 없으면 사용자가 경로를 확인하고 이력에서 다시 가져오도록 안내합니다. 기존 팩의 나머지 파일을 모두 검증하는 복구 검사는 별개입니다.
- MRPACK은 같은 인스턴스의 같은 상대 경로에서 크기와 SHA-512가 일치한 파일만 새 임시 폴더에 복사해 재사용합니다. 기존 파일을 변경하거나 영구 캐시를 만들지 않습니다. ZIP 형식 판정과 압축 해제는 같은 파일 핸들과 루트를 사용합니다. 바닐라 ZIP에 실행 후보가 여럿이면 `launcher_profiles.json`의 선택 프로필을 우선합니다. 모드 로더나 버전을 확정하기 어려우면 안내 후 중단합니다.

## 가져오기 보류와 복구

가져오기는 Prism 데이터 폴더의 `instances` 밖에 만든 임시 폴더에서 준비합니다. 런처가 쓰기를 끝낸 뒤 기존 설치에서 사용자 데이터를 병합합니다. 기존 월드와 같은 이름의 월드가 팩에 포함되어 있어도 기존 폴더의 파일을 함께 보존합니다. 옵션, 서버 목록, 스크린샷과 단축바는 이전 팩의 관리 목록에 포함되어 있어도 제거하지 않습니다. `instance.cfg`의 일반 설정 중 숫자형 `lastLaunchTime`, `lastTimePlayed`, `totalTimePlayed`를 이어받고 줄바꿈 차이를 허용합니다. 다른 수정 사항이 새 팩과 충돌하면 자동 교체를 중단합니다. 중요한 월드는 별도 백업을 권장합니다.

기존 설치를 백업 위치로 옮긴 뒤 병합 전 상태와 경로별 해시를 대조합니다. 그사이 파일이 추가, 삭제, 변경됐으면 이전 상태를 복원합니다. 설치 이력을 기록하지 못하면 새 설치를 `.auto-tong-recovery-*`에 옮기고 이전 상태를 복원한 뒤에만 런처를 다시 시작합니다. 저장하지 못한 이력은 현재 프로세스에서 반복 설치를 차단합니다. 저장 공간과 폴더 권한을 확인한 후 이력에서 다시 가져오세요.

강제 종료 또는 잠금으로 `.auto-tong-journal-*`과 `.auto-tong-backup-*`이 남으면 다음 검사에서 Drive 연결보다 로컬 복구를 먼저 확인합니다. 이전 설치 복원 후 기록 정리만 실패한 경우 같은 폴더를 다시 이동하지 않습니다. 복구에 실패하면 가져오기를 중단하고 **설치 복구 필요** 알림을 보냅니다. 복원한 인스턴스와 별도 보관본을 확인하기 전에는 관련 폴더를 삭제하지 마세요.

이력 v1을 처음 읽으면 `%APPDATA%/auto-tong/processed.v1.backup.json`에 원본을 보존하고 `processed.json`을 v2로 이전합니다. 이후 정상 저장 직전의 파일은 `processed.backup.json`에 보관합니다. 이력 JSON이 손상되면 유효한 백업에서 복구하고 손상본을 `processed.corrupt-*.json`으로 남깁니다. 백업까지 읽을 수 없으면 앱 시작을 중단하므로 자동 재가져오기가 발생하지 않습니다. 같은 이름의 이전 인스턴스가 둘 이상의 원본에 대응하면 자동 연결을 보류합니다.

이전 앱 버전으로 되돌릴 때는 앱과 PrismLauncher를 종료하고, 미완료 journal이 있으면 먼저 현재 버전으로 복구한 뒤 `processed.json`과 v2 백업을 별도로 보관합니다. 그 다음 `processed.v1.backup.json`을 `processed.json`으로 복사합니다. v1 백업이 없으면 v2 이력을 구버전 앱으로 읽히게 하지 말고 자동 감시를 중지한 상태에서 복구 대상을 확인하세요.

## PrismLauncher 데이터 위치

[실행 파일, 데이터 루트와 포터블 선택 순서](rime.md#prismlauncher-데이터-위치)를 참고하세요.

## 버전과 배포

`src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `package.json`, `package-lock.json`의 제품 버전을 동일하게 유지합니다. npm 패키지명과 Cargo 패키지명은 `auto-tong`입니다. 버전을 바꾼 뒤 `npm install --package-lock-only`와 `cargo +stable-x86_64-pc-windows-msvc check`로 잠금 파일을 갱신하고, `npm run check:version`으로 확인합니다. 릴리스 태그는 정확히 `v<제품 버전>`이어야 하며 release workflow가 빌드 전에 검사합니다.

배포 전에는 PR 검증 workflow와 로컬 테스트를 확인합니다. 릴리스 workflow는 저장소의 `TAURI_SIGNING_PRIVATE_KEY` 및 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` secret으로 updater 아티팩트를 서명합니다. secret이 없거나 서명이 실패하면 배포를 중단합니다. Windows 설치 파일의 별도 Authenticode 서명은 현재 workflow에 설정되어 있지 않습니다.

자동 업데이트가 실패할 때는 앱과 PrismLauncher를 종료하고 설정 파일 및 사용 중인 인스턴스를 백업한 뒤, 프로젝트의 GitHub 릴리스에서 해당 버전 설치 파일을 내려받아 수동 설치합니다. 이전 버전으로 되돌려야 하면 같은 백업을 유지하고 이전 릴리스 설치 파일로 수동 설치합니다. 앱은 시작할 때 자동 업데이트를 검사하므로, 문제 버전이 최신 릴리스인 동안에는 복구판이 배포될 때까지 네트워크를 연결하지 않은 상태에서 이전 버전을 실행합니다. 설치 파일과 백업을 삭제하기 전에 설정과 인스턴스가 정상인지 확인합니다.

업데이트 실패가 반복되면 원인을 네트워크·서명·권한·기타로 나누어 안내합니다. 네트워크 오류는 연결을 확인하고, 서명 오류는 배포본 검증 상태를 확인하며, 권한 오류는 앱 종료와 파일 잠금을 확인합니다. 실패 원인을 알 수 없으면 로그와 공식 릴리스를 확인합니다. 버전 비교는 prerelease 순서와 빌드 메타데이터를 반영합니다.

자동 및 수동 업데이트는 하나의 실행 상태를 사용합니다. 검사부터 다운로드·설치까지 다른 업데이트 요청은 중복 실행하지 않고, 설정 화면의 버튼은 실제 실행 상태가 끝날 때 다시 활성화됩니다.

## 설정 변경 중 작업

설정에 지정한 태그는 쉼표로 나눕니다. `@` 또는 공백만 입력된 태그는 저장 시 오류로 표시합니다. 저장 버튼은 revision을 저장하고 감시 폴더의 이벤트 감시 또는 주기 확인 대체 상태를 적용한 응답을 받은 뒤 완료를 표시합니다. 적용 응답이 없으면 설정이 저장되었더라도 완료라고 표시하지 않습니다. 이미 시작한 가져오기는 시작 시 설정으로 끝나며, 새 설정은 다음 스캔부터 적용합니다.

**가져오기 취소**는 네트워크 대기, ZIP 압축 해제, 월드와 설정을 보존하는 동안 사용할 수 있습니다. 설치 확정 단계부터 취소하지 않습니다. 취소는 성공으로 기록하지 않습니다. 같은 원본을 다시 가져오려면 이력에서 수동 재시도를 선택합니다.

MRPACK의 연결 오류, 읽기 시간 초과, 응답 조기 종료, HTTP 408·425·429·5xx에는 최초 실패 후 약 30초, 두 번째 실패 후 약 120초의 자동 재시도가 있습니다. 대기 중 **지금 확인**을 누르면 바로 시도합니다. 손상된 팩, 해시 불일치, 404, Java 검증 실패나 저장 오류는 같은 내용으로 계속 시도하지 않습니다. 오류를 해결한 뒤 이력에서 다시 시도합니다. 재시도 대기 시간은 작업자 대기열과 실제 네트워크 시간만큼 더 길어질 수 있습니다.

[가져오기 엔진 설계](../openspec/changes/improve-import-engine/design.md) · [검증 범위](../openspec/changes/improve-import-engine/tasks.md)

## 반복 가져오기 알림 수정 (0.3.1)

0.3.1에서는 실행 중 같은 미해결 복구·가져오기 오류 알림을 중복 표시하지 않습니다. 원본 삭제와 별개로 남아 있는 설치 복구 기록은 보존하며, 실제 복구 또는 새 콘텐츠가 확인되면 새 오류를 다시 알립니다. 게임 실행 중에는 가져오기 준비 전에 기다리고, 설치 확정 도중 보류됐다면 PrismLauncher까지 종료된 뒤 자동으로 재개합니다.

v0.3.1에서는 임시 폴더 준비 실패도 기존 재시도 한도에 포함했습니다. v0.4.0에서는 위의 일시적 통신 오류에만 자동 재시도합니다. 내용이 같고 수정 시각만 바뀌어도 실패 횟수를 초기화하지 않습니다. 실패/취소 이력 저장에 실패하면 같은 콘텐츠의 자동 가져오기를 실행 중 중지하고, 저장 문제 해결 후 이력의 수동 재시도를 사용합니다. 이 보호 상태와 알림 중복 방지는 앱 재시작 때 초기화됩니다. 기존 손상 기록을 자동 삭제하지 않습니다.

[변경 및 검증 기록](../openspec/changes/stop-repeated-import-notifications/verification-report.md): Rust 100개·JavaScript 8개 테스트와 Windows 개발 빌드 통과. 설치 파일과 자동 업데이트 배포 상태는 [0.3.1 릴리스](https://github.com/asheept/auto-tong/releases/tag/v0.3.1)에서 확인할 수 있습니다.
