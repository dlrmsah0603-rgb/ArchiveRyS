# ArchiveRyS

[yt-dlp-gui-v2](https://github.com/kannagi0303/yt-dlp-gui-v2)를 기반으로, 기존 URL 입력 다운로드 기능에 **특정 YouTube 채널의 실시간 스트림 감시 및 자동 녹화 기능**을 추가한 Windows용 포터블 GUI 애플리케이션입니다.

<img src="./.github/screenshot01.png" width="633" alt="ArchiveRyS screenshot">

## 주요 기능

### 1. 채널 라이브 감시 및 자동 녹화
우상단 메뉴(`▾`) → **채널 감시 (Channel Watch)** 탭에서 특정 YouTube 채널의 실시간 방송을 감시하고 자동으로 녹화할 수 있습니다.

- **라이브 및 예정 방송 감지**: 채널의 `/streams` 및 `/live` 탭을 `yt-dlp`로 주기적으로 확인합니다(기본 60초, 10~3600초 설정 가능). 예정된 방송 시작이 10분 이내로 다가오면 확인 간격을 15초로 단축합니다.
- **멤버십 전용 / 연령제한 스트림 지원**: 고급(Advance) 탭에 설정된 브라우저 쿠키 또는 `cookies.txt`를 재사용하여 멤버십·연령제한 라이브도 감시 및 녹화할 수 있습니다.
- **채널별 프리셋 설정**:
  - 화질: 최고 화질 / 1080p / 720p / 오디오만
  - 처음부터 녹화 (`--live-from-start`)
  - 쿠키 사용 여부
  - 출력 폴더 (비워두면 앱 기본 다운로드 폴더 사용)
- **동시 녹화 및 자동 재시도**: 기존 단일 큐와 독립된 프로세스로 동작해 여러 채널의 라이브를 동시에 녹화할 수 있습니다(기본 최대 3개, 1~16개 설정 가능). 연결이 끊기면 최대 3회 자동 재시도하며, 결과물은 `.mkv`로 병합 저장됩니다.
- **설정 유지 및 중복 방지**: 감시 목록과 이미 녹화한 영상 ID는 설정 파일 옆의 `channel_watch.json`에 저장되어 재시작 후에도 유지되며 중복 녹화를 방지합니다.
- **Windows 토스트 알림**: 녹화 시작, 완료, 실패 시 Windows 알림을 띄웁니다.

### 2. 시스템 트레이 최소화
- 채널 감시가 활성화되어 있거나 녹화가 진행 중일 때 Windows 시스템 트레이 아이콘이 자동으로 생성됩니다.
- 감시 중 창 닫기(`X`) 버튼을 누르면 앱이 종료되지 않고 트레이로 숨겨져 백그라운드에서 계속 감시·녹화합니다.
- 트레이 아이콘을 클릭하거나 우클릭 메뉴에서 **열기** / **종료**를 선택할 수 있습니다.

### 3. 메인 큐 화면 실시간 녹화 현황
- 녹화 중이거나 이번 세션에 녹화한 항목이 있으면 메인 화면 큐 상단에 **라이브 녹화** 스트립이 표시됩니다.
- 현재 진행 중인 녹화 상태(`● REC`, 진행 로그) 확인, 중지, 완료 항목 지우기, 채널 감시 탭 바로가기를 지원합니다.

### 4. 기본 미디어 다운로드 (`yt-dlp-gui-v2` 기능)
- 단일/배치 URL 분석 및 다운로드, 세부 포맷·자막·구간 선택
- `yt-dlp`, `ffmpeg`, `deno`, `aria2`, `gallery-dl` 등 필수 도구의 앱 내 설치 및 자동 업데이트
- Windows 포터블 실행(별도 설치 불필요) 및 다국어 UI 지원
- Chromium 기반 브라우저 확장 프로그램 및 Native Messaging 호스트(`yt-dlp-host`) 지원

---

## 채널 감시 사용 방법

1. 앱을 실행한 뒤, 필요한 경우 **고급(Advance)** 탭에서 YouTube 쿠키를 설정합니다(멤버십·연령제한 방송용).
2. 우상단 메뉴(`▾`)에서 **채널 감시** 탭을 엽니다.
3. 채널 URL(예: `https://www.youtube.com/@IRyS/`)과 화질·옵션을 입력하고 **채널 추가**를 누릅니다.
4. 상단의 **감시 사용**을 체크하고 확인 간격 및 최대 동시 녹화 수를 원하는 값으로 맞춥니다.
5. 감시 중 창을 닫으면 트레이로 최소화되어 계속 동작하며, 완전 종료는 트레이 아이콘 우클릭 → **종료**로 할 수 있습니다.

---

## 빌드 방법

### 사전 요구사항
- **Rust** (`stable-x86_64-pc-windows-msvc`)
- **Visual Studio** 또는 **Visual Studio Build Tools** — *C++를 사용한 데스크톱 개발* 워크로드 (`link.exe` 포함)
- **Node.js** 및 **pnpm** (브라우저 확장 프로그램까지 포함한 전체 릴리스 빌드 시 필요)

### Cargo로 직접 빌드 / 실행 (데스크톱 앱)
```powershell
# 디버그 빌드 및 실행
cargo run

# 릴리스 빌드 (target\release\yt-dlp-gui.exe 생성)
cargo build --release

# 채널 감시 단위 테스트
cargo test channel_watch
```

### `build.cmd` 스크립트 사용
```cmd
:: 1) 개발 모드 실행 (cargo run)
.\build.cmd 1

:: 2) Native Host 전용 개발 실행
.\build.cmd 2

:: 3) 전체 릴리스 빌드 (dist\yt-dlp-gui.exe, yt-dlp-host.exe, extension.zip)
.\build.cmd 3
```
> **참고**: `.\build.cmd 3`을 처음 실행하기 전에는 `extension` 폴더에서 의존성을 먼저 설치해야 합니다.
> ```powershell
> cd extension
> pnpm install
> cd ..
> .\build.cmd 3
> ```

---

## 기반 프로젝트 및 라이선스

- 본 프로젝트는 [kannagi0303/yt-dlp-gui-v2](https://github.com/kannagi0303/yt-dlp-gui-v2) (Authors: かんなぎ / Shirase Hiyori)를 기반으로 수정·확장되었습니다.
- 라이선스: [MIT License](./LICENSE.txt)
- 서드파티 고지: [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md)
