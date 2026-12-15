## Why

지금 확인을 눌러도 새 팩을 찾을 때까지 화면에 변화가 없어 사용자가 대기 원인을 알기 어려웠다. 원본을 반복해서 읽거나 같은 파일을 다시 받으며, 업데이트의 일부 경로에서는 월드와 플레이 시간이 유실될 수 있었다.

## What Changes

- 검사 시작, 대기 사유, 부분 성공, 설치 단계를 표시한다.
- 자동 검사와 수동 재시도를 조정하고 확인한 로컬 파일을 재사용한다.
- 기존 월드와 설정을 보존하고 기록 실패 시 이전 상태로 복원한다.
- ZIP에 실행 환경이 여러 개 들어 있으면 선택 프로필과 폴더 구조를 대조한다.

## Capabilities

### Modified Capabilities

- `import-orchestration`
- `reliable-modpack-install`
- `desktop-operation-status`

## Impact

Windows용 Tauri 작업자, 이력 저장소, 임시 설치, 파일 읽기와 설정 화면에 적용한다. 추가 의존성이나 서버, 영구 다운로드 캐시는 필요하지 않다. v0.4.0부터 적용한다.
