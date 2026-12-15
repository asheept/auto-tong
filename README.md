<div align="center">
  <img src="src-tauri/icons/128x128.png" width="80" height="80" alt="">
  <h1>Auto-Tong</h1>
  <p>공유 폴더에 올라오는 마인크래프트 모드팩을 PrismLauncher로 자동으로 가져오는 Windows 앱입니다.</p>
  <p><a href="https://github.com/asheept/auto-tong/releases/latest"><strong>Windows 64비트용 다운로드</strong></a> · <a href="https://github.com/asheept/auto-tong/issues">문제 신고</a></p>
</div>

함께 플레이하는 사람이 공유 폴더에 `겨울마을_@everyone.mrpack`을 올리면, `everyone`을 구독한 사람의 PrismLauncher에 모드팩이 설치됩니다. 매번 압축을 풀거나 직접 가져올 필요가 없습니다.

## 1. 설치하기

1. [PrismLauncher](https://prismlauncher.org/download/windows/)를 설치하고 한 번 실행합니다.
2. [데스크톱용 Google Drive](https://support.google.com/drive/answer/10838124?hl=ko)에 로그인하고 Windows 파일 탐색기에서 모드팩이 있는 폴더를 열어 봅니다. 다른 동기화 앱을 사용해도 파일 탐색기에서 폴더를 열 수 있으면 됩니다.
3. [최신 릴리스](https://github.com/asheept/auto-tong/releases/latest)의 **Assets**에서 이름이 `x64-setup.exe`로 끝나는 파일을 받아 실행합니다. v0.3.1의 설치 파일은 `Auto-Tong_0.3.1_x64-setup.exe`입니다.

## 2. 처음 설정하기

Auto-Tong을 실행하고 각 항목 옆의 **찾기**를 누르세요. 창이 보이지 않으면 작업 표시줄 오른쪽의 숨겨진 아이콘에서 Auto-Tong을 더블클릭하세요.

| 설정 항목 | 선택할 위치 |
| --- | --- |
| Drive 동기화 폴더 | 모드팩이 올라오는 폴더를 선택합니다. 그 아래의 하위 폴더도 함께 확인합니다. |
| PrismLauncher 경로 | 설치 폴더 안의 `prismlauncher.exe` 파일을 선택합니다. |
| PrismLauncher 데이터 폴더 | 표준 설치라면 비워 두어도 됩니다. 직접 선택할 때는 PrismLauncher의 **폴더 → Launcher Root**에서 열린 폴더를 지정하세요. 그 안에 `instances` 폴더가 있어야 합니다. |

> [!TIP]
> Windows 기본 데이터 위치는 `%APPDATA%\PrismLauncher`입니다. 일반 설치와 포터블 버전을 함께 쓰는 경우에는 사용 중인 런처의 [데이터 폴더](https://prismlauncher.org/wiki/getting-started/data-location/)를 직접 지정하세요.

**구독 태그**에 원하는 이름을 쉼표로 구분해 입력하고 **저장**을 누르세요. 파일을 바로 확인하려면 **지금 가져오기**를 누르세요. 설치가 끝나면 PrismLauncher 목록에 모드팩이 하나의 실행 항목(인스턴스)으로 표시됩니다. 이 항목을 더블클릭해 게임을 시작하세요.

## 3. 어떤 모드팩을 가져오나요?

파일명에 구독 태그 중 하나가 들어 있으면 가져옵니다. 대소문자는 구분하지 않으며 `@`는 생략할 수 있습니다. 태그를 비우면 기본값 `everyone`을 사용합니다.

| 구독 태그 | 파일명 | 결과 |
| --- | --- | --- |
| `everyone` | `겨울마을_@everyone.mrpack` | 가져옴 |
| `everyone` | `건축팀_@build.zip` | 건너뜀 |
| `everyone, build` | `건축팀_@build.zip` | 가져옴 |

태그는 파일명 일부와도 일치합니다. 예를 들어 `build`는 `rebuild`에도 일치하므로, 팀마다 구분하기 쉬운 이름을 정해 두세요.

**지원 파일**은 Modrinth 모드팩(`.mrpack`), PrismLauncher에서 내보낸 인스턴스(`.zip`), 실행 버전 정보가 포함된 일부 바닐라 `.minecraft` 압축 파일입니다. `mods` 폴더만 압축한 ZIP은 지원하지 않습니다.

> [!IMPORTANT]
> 기존 모드팩을 갱신하거나 다시 가져오기 전에 중요한 월드와 개인 설정은 별도로 백업하세요. 특히 처음 받은 팩에 포함된 월드가 다음 버전에서 빠지면 해당 월드의 일부 파일도 사라질 수 있습니다.

## 평소 사용법

- 저장한 폴더에 파일 변경이 감지되면 자동으로 확인합니다. 기본 **확인 주기**는 60초이며, 설정에서 이 값과 Windows 시작 시 자동 실행 여부를 바꿀 수 있습니다.
- 다시 설치하려면 설정 창 아래의 **가져오기 이력**에서 파일을 누른 뒤 **예**를 선택하세요. 원본 파일이 현재 동기화 폴더에 있고 구독 태그와 일치해야 합니다.
- **가져오기 취소**는 설치가 확정되기 전까지만 가능합니다. 취소한 모드팩은 이력에서 다시 가져올 수 있습니다.
- 설정 창을 닫아도 **시스템 트레이**에서 계속 실행됩니다. 완전히 끄려면 트레이 아이콘을 마우스 오른쪽 버튼으로 누르고 **종료**를 선택합니다.
- 앱을 시작할 때 새 버전을 자동으로 확인합니다. 직접 확인하려면 설정 창 아래의 **업데이트 확인**을 누르세요.

## 문제가 생겼을 때

| 증상 | 먼저 해 볼 일 |
| --- | --- |
| 파일을 올렸는데 설치되지 않아요 | 파일 탐색기에서 원본 파일이 열리는지 확인하세요. 파일명과 구독 태그를 확인한 뒤 **저장 → 지금 가져오기**를 누르세요. |
| 게임 실행 중이라고 나와요 | 게임을 종료하면 자동으로 다시 확인합니다. 설치 확정 중에 보류됐다면 PrismLauncher도 종료하세요. |
| 데이터 폴더를 찾지 못해요 | PrismLauncher에서 **폴더 → Launcher Root**를 엽니다. `instances`가 들어 있는 상위 폴더를 지정하세요. |
| 다운로드나 Java 준비에 실패했어요 | 인터넷 연결과 디스크 여유 공간을 확인하고 **가져오기 이력**에서 다시 시도하세요. |
| 설치 복구가 필요하다고 나와요 | 앱을 종료하고 관련 파일과 월드를 백업하세요. `.auto-tong-`으로 시작하는 복구 파일과 폴더는 그대로 두고 [복구 안내](docs/development.md#가져오기-보류와-복구)를 확인하세요. |

문제가 계속되면 [GitHub 이슈](https://github.com/asheept/auto-tong/issues)에 앱 버전과 오류 문구, 문제가 발생한 순서를 알려 주세요. 로그는 `%APPDATA%\auto-tong\auto-tong.log`에 있습니다. 공개 글을 올릴 때는 사용자 이름과 개인 폴더 경로를 가려 주세요.

---

[버전별 변경 내역](https://github.com/asheept/auto-tong/releases) · [개발 및 빌드 안내](docs/development.md) · [설계 문서](openspec/README.md)
