---
name: touchdeck-cli
description: Use the native touchdeck-cli binary to inspect, validate, back up, restore, and edit TouchDeck config.json safely with live GUI hot-reload.
---

# touchdeck-cli 사용 지침

## 기본 경로와 실행 원칙

| 항목 | 값 |
|---|---|
| 실행 파일 (NSIS 설치본) | `%LOCALAPPDATA%\TouchDeck\touchdeck-cli.exe` (`touchdeck.exe`와 동일 폴더) |
| 실행 파일 (포터블 ZIP) | `<포터블 폴더>\touchdeck-cli.exe` (`TouchDeck.exe`, `portable.flag`와 동일 폴더, `<포터블 폴더>\data\config.json` 자동 사용) |
| 실행 파일 (단독 CLI / 소스 빌드) | `TouchDeckCLI-v<버전>-windows-x64.exe` 또는 `src-tauri\target\release\touchdeck-cli.exe` |
| 기본 설정 경로 | 포터블(`data/` 또는 `portable.flag`) 시 `<exe>\data\config.json`, 그 외 `%APPDATA%\TouchDeck\config.json` |
| 격리 실행 경로 | `--config <임시경로>\config.json` |
| 백업 경로 | `<config 폴더>\backups\config-<YYYYMMDD-HHMMSS-mmm>-<종류>[-<라벨>].json` |
| 에셋 경로 | `<config 폴더>\assets\` |

- 모든 조회와 변경 명령에 `--json` 플래그를 붙여 구조화 JSON 응답을 파싱함
- 변경 명령은 먼저 `--dry-run`으로 검증 결과를 확인한 뒤 실제 명령을 실행함
- 실제 사용자 설정(`%APPDATA%\TouchDeck\config.json`)을 시험 용도로 수정하지 않고 `--config`로 임시 파일을 지정함
- `config.json`을 텍스트로 직접 덮어쓰지 않고 `touchdeck-cli` 명령으로 원자적 교체와 자동 백업을 수행함
- `discord_secrets.dat`와 DPAPI 비밀값은 CLI가 삭제·갱신하지 않으며 백업 생성 시 평문 비밀값은 제거함
- 손상된 `config.json`을 읽으면 종료 코드 `3`으로 중단하며 파일을 초기화하거나 덮어쓰지 않음

## 전역 옵션과 종료 코드

| 옵션 | 설명 |
|---|---|
| `--config <path>` | 대상 `config.json` 경로 지정 (생략 시 기본 설정 경로 사용) |
| `--json` | 성공·오류 모두 단일 JSON 객체를 stdout으로 출력 |
| `--dry-run` | 검증과 결과 미리보기만 수행하며 파일 수정·백업·아이콘 복사를 생략 |
| `-h`, `--help` | 루트 또는 명령 그룹별 도움말 출력 |
| `-V`, `--version` | CLI 버전 출력 |

| 종료 코드 | 코드명 | 원인 | 다음 동작 |
|---|---|---|---|
| `0` | `OK` | 정상 완료 | `data` 필드 확인 |
| `1` | `RUNTIME_ERROR` | I/O 오류 또는 백업/쓰기 실패 | 파일 잠금·권한 확인 후 재시도 |
| `2` | `USAGE_ERROR` | 잘못된 인자, 필수 옵션 누락, 모호한 이름 | `--help` 확인 후 명령 수정 |
| `3` | `VALIDATION_ERROR` | 잘못된 JSON, 범위 초과, 유효하지 않은 종목/명령 | `issues` 또는 `message` 확인 후 수정 |
| `4` | `NOT_FOUND` | 설정 파일, 페이지, 폴더, 타일, 아이콘, 백업 미존재 | `config path`·`page list`·`tile list`·`backup list`로 식별자 확인 |
| `5` | `CONFLICT` | 슬롯 점유(`--force` 미지정), 마지막 페이지 삭제, 폴더 깊이 한도(`20`) 초과, 자기 자신 내부 이동 | 대상 슬롯·폴더 경로·`--force` 여부 조정 |

### JSON 응답 형식

성공 응답 예시임:

```json
{
  "ok": true,
  "command": "tile add",
  "dryRun": false,
  "configPath": "C:\\Users\\example\\AppData\\Roaming\\TouchDeck\\config.json",
  "backupPath": "C:\\Users\\example\\AppData\\Roaming\\TouchDeck\\backups\\config-20261221-053000-123-auto.json",
  "exitCode": 0,
  "data": {}
}
```

오류 응답 예시임:

```json
{
  "ok": false,
  "code": "CONFLICT",
  "exitCode": 5,
  "message": "slot 0 is already occupied; pass --force to replace",
  "details": null
}
```

## 표준 작업 절차

1. `config path --json`으로 대상 `config.json` 경로와 존재 여부를 확인함
2. `config validate --json`으로 현재 설정이 유효한지 점검함
3. `page list --json`과 `tile list --all-pages --recursive --json`으로 페이지·폴더·슬롯 번호를 확인함
4. 변경 명령에 `--dry-run --json`을 먼저 붙여 충돌과 검증 오류 여부를 확인함
5. `--dry-run`을 제거하고 실제 명령을 실행해 반환된 `backupPath`와 `data`를 기록함
6. 실행 중인 TouchDeck 창이 있으면 약 150ms 디바운스 뒤 자동 반영됨

## 명령 목록

### `config`

| 서브커맨드 | 주요 옵션 | 동작 |
|---|---|---|
| `config path` | 없음 | `configPath`, `dataDir`, `assetsDir`, `backupsDir`, `exists`, `isPortable` 출력 |
| `config show` | `--section all\|window\|grid\|theme\|pages\|vault\|discord\|meta` | Discord 비밀값 제외 JSON 출력 |
| `config validate` | `--strict` | 범위·깊이(`20`)·종목·명령·아이콘 누락 검사 (`--strict` 시 경고도 종료 코드 `3`) |
| `config init` | `--force`, `--dry-run` | 기본 설정 생성 (기존 파일 존재 시 `--force` 필수) |
| `config set` | `--columns` (`2..10`), `--rows` (`1..8`), `--cell-size` (`60..200`), `--gap` (`0..32`), `--border-radius`, `--bg-type solid\|gradient\|image`, `--bg-color`, `--bg-opacity` (`0..100`), `--gradient-end-color`, `--bg-image` / `--clear-bg-image`, `--bg-blur`, `--bg-dim` (`0..100`), `--font-family`, `--button-color`, `--button-opacity` (`0..100`), `--button-style solid\|glass\|transparent`, `--auto-font-size`, `--icon-rounded`, `--window-x`, `--window-y` / `--clear-window-pos`, `--always-on-top`, `--desktop-layer`, `--locked`, `--language ko\|en\|ja\|auto`, `--auto-check-update`, `--patch-json <json>` | 지정 필드만 수정 (DPAPI Discord 비밀값 보존) |

### `page`

| 서브커맨드 | 인자 및 옵션 | 동작 |
|---|---|---|
| `page list` | 없음 | 전체 페이지 인덱스·ID·이름·타일 수·활성 여부 출력 |
| `page add` | `<name> [--id <id>] [--index <pos>] [--set-active]` | 페이지 추가 (`--index` 중간 삽입 시 참조 재매핑) |
| `page rename` | `<page> <new-name>` | 페이지 이름 변경 |
| `page remove` | `<page>` | 페이지 삭제 (마지막 1개는 `CONFLICT`), `page` 액션과 `activePage` 재매핑 |
| `page move` | `<page> --to <index>` | 페이지 순서 이동, `page` 액션과 `activePage` 재매핑 |
| `page set-active` | `<page>` | `activePage` 설정 (실행 중인 GUI가 즉시 해당 페이지로 전환) |

- `<page>`에는 페이지 `id`, 0부터 시작하는 인덱스, 또는 고유한 페이지 이름을 입력함

### `tile`

| 서브커맨드 | 주요 옵션 | 동작 |
|---|---|---|
| `tile list` | `--page <p>` 또는 `--all-pages`, `--folder <path>`, `--recursive` | 슬롯 번호 오름차순 목록 출력 |
| `tile get` | `--page <p>`, `--folder <path>`, `--slot <n>` 또는 `--id <tile-id>` | 타일 상세 JSON 출력 (`--id` 단독 지정 시 전체 페이지·폴더 검색) |
| `tile add` | `--page <p> [--folder <path>] [--slot <n>] [--force] (--type <t> ... \| --action-json <json> \| --item-json <json>) [시각 옵션]` | 타일 추가 (`--slot` 생략 시 첫 빈 슬롯 사용, 점유 시 `--force` 없으면 `CONFLICT`) |
| `tile update` | `--page <p> [--folder <path>] (--slot <n> \| --id <id>) [부분 패치 옵션 \| --type <t> \| --action-json <json>] [시각 옵션]` | 기존 액션 필드 부분 수정 또는 교체 (`unsupported` 액션 보존) |
| `tile remove` | `--page <p> [--folder <path>] (--slot <n> \| --id <id>) [--to-vault]` | 타일 삭제 (`--to-vault` 시 보관함 이동) |
| `tile move` | `--from-page <p> [--from-folder <path>] --from-slot <n> [--to-page <p>] [--to-folder <path>] [--to-slot <n>] [--force]` | 타일·폴더 이동 (자기 자신 내부 이동과 깊이 한도 초과 차단) |
| `tile swap` | `--page <p> [--folder <path>] --slot-a <n> --slot-b <n> [--page-b <p>] [--folder-b <path>]` | 같은 그리드 또는 다른 페이지/폴더 슬롯 교환 |

- `--folder <path>`는 슬롯 번호 또는 폴더 타일 `id`를 `/`로 연결해 지정함 (예: `--folder 4`, `--folder tools/sub`)
- 시각 옵션은 `--id`, `--label`, `--show-label`, `--font-size`, `--text-color`, `--bg-color`/`--clear-bg-color`, `--bg-opacity`/`--clear-bg-opacity`, `--badge`/`--clear-badge`, `--accent-color`/`--clear-accent-color`, `--icon`/`--clear-icon`임

### 액션 타입 (`--type`)

| 타입 | 필수·주요 옵션 |
|---|---|
| `app` | `--exe <path>`, `--args`, `--work-dir`, `--proc-name`, `--class-hint`, `--title-hint`, `--toggle-minimize [true\|false]`, `--no-window-wait [true\|false]` |
| `folder` | `--path <dir>` (탐색기 폴더 열기) |
| `url` | `--url <url>` |
| `media` | `--command play_pause\|next\|prev\|stop` |
| `volume` | `--command up\|down\|mute`, `--step <u8>`, `--target speaker\|mic` |
| `audio_device` | `--device-id <id>` 또는 `--clear-device-id` (생략 시 순환) |
| `hotkey` | `--keys "Ctrl+Shift+M"` 또는 반복 `--key <k>` |
| `page` | `--target-page <id\|index\|name>` |
| `multi` | `--steps-json '[{"action":{...},"delayMs":100}]'` |
| `discord` | `--command mute\|deaf\|disconnect` |
| `deck_folder` | 빈 타일 폴더 생성 (최대 깊이 `20`) |
| `clock` | 단축 타입 (`widget` + `kind: "clock"`) |
| `sys_stats` | `--metrics cpu_pct,ram_pct,gpu_pct,gpu_temp,gpu_clock,vram_pct,cpu_clock` |
| `now_playing` | 단축 타입 (`widget` + `kind: "now_playing"`) |
| `stock` | `--stock <market:symbol>` 또는 `--market <m> --symbol <s>` |
| `data` | `--rows-json '[...]'`, `--interval-ms <ms>`, `--confirmed [true\|false]` |
| `widget` | `--kind clock\|sys_stats\|now_playing\|stock\|data` + 위 위젯 옵션 |

- 지원 `stock` 시장 코드: `krx`(6자리 코드), `nas`/`nys`/`ams`(영문 티커), `kidx`(`KOSPI`, `KOSDAQ`), `kfut`(`FUT`), `uidx`(`IXIC`, `INX`, `DJI`), `fx`(`USDKRW`, `JPYKRW`), `ufut`(`NQ`), `energy`(`CL`), `crypto`(`BTC`, `ETH`)

### `icon` 및 `backup`

| 서브커맨드 | 인자 및 옵션 | 동작 |
|---|---|---|
| `icon set` | `--page <p> [--folder <path>] (--slot <n> \| --id <id>) (--file <img-path> \| --asset <rel-path>)` | 확장자(`.png`, `.jpg`, `.jpeg`, `.webp`, `.ico`, `.bmp`, `.gif`, `.svg`) 확인 뒤 `assets/` 복사 및 연결 (`--dry-run` 시 미복사) |
| `icon clear` | `--page <p> [--folder <path>] (--slot <n> \| --id <id>)` | 타일의 `iconPath` 해제 (기존 파일은 삭제하지 않음) |
| `backup list` | 없음 | `backups/` 내 백업 최신순 출력 |
| `backup create` | `[--label <tag>] [--dry-run]` | 비밀값 제거 수동 백업 생성 (자동 회전 삭제 대상에서 제외) |
| `backup restore` | `<id-or-path> [--dry-run]` | 현재 설정을 `before-restore` 백업한 뒤 대상 백업으로 원자적 복원 (라이브 Discord 인증·`autostart` 보존) |

- 자동(`auto`) 백업은 최근 `30`개만 유지하고 `manual` 및 `before-restore` 백업은 보존함

## 실행 예시

아래 예시는 격리 경로 `%TEMP%\td-demo\config.json` 기준이며 실제 실행 전 `--dry-run` 검증을 권장함(예시 경로는 미실행 견본임):

```powershell
$cli = "$env:LOCALAPPDATA\TouchDeck\touchdeck-cli.exe"
$cfg = "$env:TEMP\td-demo\config.json"

# 1. 기본 설정 생성 및 검증
& $cli --config $cfg --json config init
& $cli --config $cfg --json config set --columns 6 --rows 4 --language ko
& $cli --config $cfg --json config validate

# 2. 페이지 추가 및 활성 페이지 전환
& $cli --config $cfg --json page add "Trading" --id page-trade --set-active

# 3. 즉시 실행(noWindowWait) app 타일과 선물 시세 타일 추가
& $cli --config $cfg --json tile add --page 0 --slot 0 --type app --id btn-tapo `
  --label "Tapo" --exe "C:\tools\tapo-toggle-silent.exe" --proc-name "tapo" `
  --toggle-minimize false --no-window-wait true --dry-run

& $cli --config $cfg --json tile add --page page-trade --slot 0 --type stock `
  --id btn-nq --label "NQ" --stock ufut:NQ
& $cli --config $cfg --json tile add --page page-trade --slot 1 --type stock `
  --id btn-cl --label "WTI" --stock energy:CL

# 4. 타일 폴더 생성 및 하위 타일 추가·부분 수정
& $cli --config $cfg --json tile add --page 0 --slot 5 --type deck_folder --id fld-tools --label "Tools"
& $cli --config $cfg --json tile add --page 0 --folder fld-tools --slot 0 --type url --label "Docs" --url "https://example.com"
& $cli --config $cfg --json tile update --id btn-tapo --label "Tapo Toggle" --no-window-wait true

# 5. 아이콘 설정·해제 및 백업 복원
& $cli --config $cfg --json icon set --id btn-tapo --file "C:\icons\tapo.png"
& $cli --config $cfg --json icon clear --id btn-tapo
& $cli --config $cfg --json backup create --label before-reorg
& $cli --config $cfg --json backup list
```

## 라이브 반영 (Hot-Reload) 동작

- 실행 중인 TouchDeck GUI는 `config.json`이 있는 폴더를 Win32 `FindFirstChangeNotificationW`로 감시함
- 연속 저장은 150ms 디바운스(최대 대기 500ms)로 묶어 최종 상태 1회만 `config-reloaded` 이벤트로 프런트에 전달함
- GUI 자체 저장 바이트는 내부 기록과 대조해 무시하며, 프런트는 외부 리로드를 다시 저장하지 않아 무한 저장 루프를 차단함
- 공백·줄바꿈만 다른 동일 의미의 JSON 변경은 리로드를 건너뜀
- 구문 오류나 미완성 JSON이 감지되면 무시하고 기존 GUI 화면과 디스크 파일을 그대로 유지함
- `page set-active`로 `activePage` 값이 바뀌면 실행 중인 GUI가 해당 페이지로 전환되며, 타일 수정 시 `activePage`가 동일하면 사용자가 보고 있는 현재 페이지를 유지함
- 외부 변경과 함께 추가된 아이콘 파일은 미해결 캐시를 비워 즉시 다시 조회함
