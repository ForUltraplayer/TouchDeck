<p align="center">
  <img src="src-tauri/icons/icon.png" alt="TouchDeck" width="96" height="96">
</p>

<h1 align="center">TouchDeck</h1>

<p align="center">
  <strong>Windows 터치모니터와 데스크톱을 위한 초경량 Stream Deck 대안 런처 (Tauri v2 + Rust)</strong>
</p>

<p align="center">
  <a href="https://github.com/ForUltraplayer/TouchDeck/releases/latest"><img src="https://img.shields.io/github/v/release/ForUltraplayer/TouchDeck?label=Release&color=22c55e" alt="Latest Release"></a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4" alt="Windows 10/11 x64">
  <img src="https://img.shields.io/badge/Built%20with-Tauri%20v2%20%C2%B7%20Rust-orange" alt="Tauri v2 · Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue" alt="MIT License"></a>
</p>

<p align="center">
  한국어 · <a href="README.en.md">English</a><br>
  <a href="#특징">특징</a> ·
  <a href="#설치">설치</a> ·
  <a href="#빠른-시작">빠른 시작</a> ·
  <a href="#세부-레퍼런스">세부 레퍼런스</a> ·
  <a href="#소스에서-빌드">빌드</a> ·
  <a href="#라이선스">라이선스</a>
</p>

---

웹서버, SQLite DB, 별도 에이전트 없이 단일 네이티브 앱(`Tauri v2 + Rust`)으로 동작하는 Windows용 Stream Deck 대안 런처입니다.

시스템 트레이에서 조용히 상주하며, 버튼 드래그 앤 드롭 등록부터 Discord · 볼륨 · 하드웨어 · 주식 시세 · 타일 폴더 · CLI 자동화까지 한 화면에서 다룹니다.

![TouchDeck Preview](docs/preview.png)

> [!NOTE]
> **포터블 모드 & 주요 변경 안내**: 실행 파일 옆에 `data/` 폴더(또는 `portable.flag`)를 두면 설정과 아이콘이 폴더째 이동되지만, **Discord 연동 정보와 웹 서버 인증 정보(`data_secrets.dat`)는 현재 Windows 사용자 계정(DPAPI)으로 암호화되므로 다른 PC나 계정에서는 다시 입력 · 승인해야 합니다.** 또한 **0.3.6부터 하드웨어 타일의 기본 소스에서 CPU 온도 항목이 빠지고 LHM 소스로 통합**되었습니다.

## 특징

- **드래그 앤 드롭 등록 & 고해상도 아이콘**: `.lnk`, `.exe`, `.cmd`, `.bat`, `.vbs`, 폴더, `.url` 파일을 빈 칸에 끌어다 놓으면 경로 · 인자 · 작업 디렉터리를 자동 해석하고 `IShellLinkW` + `SHIL_JUMBO`로 **256×256 아이콘**을 추출합니다. 웹 URL은 고해상도 파비콘을 자동으로 가져오며, 기존 버튼에 이미지(`.png`, `.jpg`, `.webp`, `.ico`)를 드롭하면 아이콘이 즉시 교체됩니다.
- **포커스 유지 (`WS_EX_NOACTIVATE`) & 실행 창 제어**: 버튼을 눌러도 게임 · 에디터 · 브라우저의 포커스를 뺏지 않습니다. 실행 중 상태 점과 최소화 해제(`SW_RESTORE` · 선택 시 재터치 최소화 토글), CLI용 **창 대기 안 함 (즉시 실행)**(8초 중복 대기 생략), `IShellWindows` 탐색기 중복 방지, `app-*` 최신 버전 폴더 자동 탐색을 지원합니다.
- **Stream Deck 제어 & 위젯 타일**: 버튼 보관함 · 기본 프리셋 서랍, Discord 양방향 RPC(`discord-ipc-0` + OAuth2), 볼륨 · 마이크 음소거 · 오디오 출력 장치 전환, SMTC 미디어 제어 · 현재 곡 제목, 단축키 녹화(`F13`~`F24` · `PrintScreen` · 숫자패드 포함) 및 딜레이 멀티 액션, 시계 · 하드웨어(기본 / LHM / 직접 입력) · 주식/지수/환율/코인 시세 타일을 제공합니다.
- **멀티 페이지 · 타일 폴더 · 자유로운 디자인**: 좌우 스와이프와 여러 단의 중첩 타일 폴더를 지원합니다. `2×1`~`10×8` 격자, `76px`~`180px` 칸 크기, 단색/그라데이션/이미지 배경(블러 · 어둡기), 3종 버튼 스타일(솔리드 / 반투명 글래스 / 투명+그림자), 미리보기 포함 5탭 편집 창(**동작 · 데이터 · 표시 항목 · 모양 · 관리**)을 제공합니다.
- **네이티브 CLI (`touchdeck-cli`) & 라이브 반영**: AI 에이전트와 스크립트에서 `config.json`을 안전하게 편집하고, 실행 중인 앱이 150 ms 디바운스로 즉시 반영(Hot-Reload)합니다.
- **자동 업데이트 & 안정적인 창 관리**: 시작 시 `ForUltraplayer/TouchDeck` 최신 릴리스를 확인하고 `SHA256SUMS` 검증 후 본체와 `touchdeck-cli.exe`(설치본 · 포터블판, 또는 같은 폴더에 이미 있는 경우)의 원클릭 교체 · 재시작을 지원합니다. `skipTaskbar` 트레이 관리, 멀티모니터 좌표 자동 보정, `Win+D` 방어, Windows 시작 프로그램 등록/해제를 제공합니다.

## 설치

[GitHub Releases](https://github.com/ForUltraplayer/TouchDeck/releases/latest)에서 용도에 맞는 파일을 내려받으세요.

| 파일 | 용도 |
|---|---|
| `TouchDeck-<버전>-windows-x64-setup.exe` | **설치 파일(권장)**. `%LOCALAPPDATA%\TouchDeck`에 `touchdeck.exe`와 `touchdeck-cli.exe`를 함께 설치하고 시작 메뉴 · 바탕화면 바로가기를 만듭니다. |
| `TouchDeck-<버전>-windows-x64-portable.zip` | 포터블판. `TouchDeck.exe`, `touchdeck-cli.exe`, `portable.flag`를 포함하며 압축을 푼 폴더의 `data/`에 설정을 저장합니다. |
| `TouchDeck-<버전>-windows-x64.exe` | 단일 실행 파일. 앱 내 자동 업데이트가 내려받는 파일이며, 직접 쓸 때는 이 파일이 프로그램 본체이므로 지우면 안 됩니다. |
| `TouchDeckCLI-<버전>-windows-x64.exe` | 단독 CLI 실행 파일. 설치본 · 포터블판(또는 실행 파일 옆에 `touchdeck-cli.exe`가 이미 있는 경우)의 앱 내 자동 업데이트가 함께 내려받아 갱신하며, 설치본이나 포터블 ZIP 없이 단독으로도 사용할 수 있습니다. |
| `SHA256SUMS` | 위 파일들의 SHA-256 해시. 앱 내 자동 업데이트는 이 값과 대조한 뒤에만 교체합니다. |

제거는 Windows 설정의 **앱 > 설치된 앱**(또는 제어판의 프로그램 제거)에서 진행하면 시작 프로그램 등록까지 함께 정리됩니다. 버튼 설정과 아이콘은 `%APPDATA%\TouchDeck`에 남으므로 완전히 지우려면 해당 폴더를 직접 삭제하세요.

## 빠른 시작

### GUI 기본 사용

1. TouchDeck을 실행하고 편집 모드를 켠 뒤, 바탕화면 바로가기 · 실행 파일 · 폴더 · `.url` 파일을 빈 칸에 끌어다 놓습니다.
2. 기본 프리셋 서랍에서 볼륨 · 미디어 · Discord · 시계 · 하드웨어 · 주식 시세 타일을 꺼내 배치하고, 타일을 눌러 **동작 · 데이터 · 표시 항목 · 모양 · 관리** 탭에서 세부 설정을 맞춥니다.
3. 다른 PC로 그대로 옮기고 싶다면 실행 파일 옆에 `data/` 폴더를 만들거나 설정에서 **"포터블 모드 전환"**을 누르세요.

### CLI (`touchdeck-cli`) 연동

- **설치본 위치**: `%LOCALAPPDATA%\TouchDeck\touchdeck-cli.exe`
- **포터블 위치**: `<포터블 폴더>\touchdeck-cli.exe`
- **주요 명령군**: `config` · `page` · `tile` (`--folder` 지원) · `icon` · `backup`

전체 명령표, 옵션, 실행 예시는 [`skills/touchdeck-cli/SKILL.md`](skills/touchdeck-cli/SKILL.md)에서 확인할 수 있습니다.

## 세부 레퍼런스

<details>
<summary><strong>주식 · 지수 · 환율 · 코인 시세 타일</strong></summary>

> **비트코인 · 이더리움은 업비트 공식 공개 API(키 불필요)로, 나스닥 100 선물과 WTI 유가는 Yahoo Finance 공개 차트 조회로, 나머지 시세는 네이버 증권의 비공식 조회로 받습니다.** 네이버와 Yahoo 조회는 공식 API가 아니므로 예고 없이 중단되거나 형식이 바뀔 수 있으며, 그때는 타일에 `시세 형식 변경` 또는 `시세 서버 오류`가 표시됩니다.

- 기본 프리셋 서랍의 **주식 시세** 타일을 꺼내거나, 정보 타일 편집에서 종류를 **주식 · 지수 · 환율 · 코인 시세**로 바꾼 뒤 종목을 고릅니다. **종목 검색**에 이름이나 티커(예: `삼성`, `엔비디아`, `AAPL`)를 2글자 이상 입력하거나, 시장과 종목을 직접 입력합니다. 국내는 6자리 종목코드(예: `005930`), 미국은 거래소와 티커(예: NASDAQ `AAPL`)입니다.
- 검색 결과에는 타일로 표시할 수 있는 종목만 나옵니다. 네이버 코드가 티커와 다른 일부 미국 종목(예: `BRK.B`, 접미사 `.K`가 붙는 NYSE Arca ETF)은 검색에서 빠집니다.
- 지수 · 선물 · 환율 · 코인은 목록에서 바로 고릅니다: 코스피, 코스닥, 코스피 200 선물(최근월), 나스닥 종합, S&P 500, 다우존스, 원/달러, 원/엔(100엔 기준), 나스닥 100 선물, WTI 유가, 비트코인, 이더리움. 다른 코인 검색은 지원하지 않습니다.
- 환율은 하나은행 고시 환율입니다. 지수 · 선물은 포인트(`pt`), 환율 · 코인은 원, WTI는 달러/배럴(`$/bbl`) 단위로 표시합니다.
- 나스닥 100 선물과 WTI 유가는 네이버가 로그인하지 않은 조회에 CME 그룹 상품 시세를 주지 않아 Yahoo Finance의 최근월 연결 시세(`NQ=F`, `CL=F`)로 받습니다. 기존 타일 설정은 그대로 쓰며 전일 대비는 Yahoo가 주는 전일 정산가 기준입니다. 지연 시세로 보고 타일에 `10분 지연`을 함께 표시하며 장중에도 1분마다 조회합니다.
- 코인의 전일 대비는 업비트 기준인 UTC 0시(KST 09:00) 가격 대비입니다.
- 조회 간격은 장중 10초, 장외 30분입니다. 장중은 아래 시간에 마감 가격 반영을 위한 10분을 더한 시간이며, 휴장일은 따로 판정하지 않습니다.
  - 국내 주식 08:00~20:00(넥스트레이드 프리 · 애프터마켓 포함, ETF도 같은 시간), 국내 지수 09:00~15:30, 코스피 200 선물 08:45~15:45(야간 거래는 장외로 취급), 환율 09:00~다음 날 02:00(KST) — 평일만 장중
  - 미국 주식 일요일 21:00~금요일 20:00(미국 동부 시각, 매일 20:00~21:00 제외: 주간거래 21:00~04:00 · 프리마켓 04:00~09:30 · 정규장 09:30~16:00 · 애프터마켓 16:00~20:00), 미국 지수 정규장 09:30~16:00
  - 나스닥 100 선물 · WTI 일요일 17:00~금요일 16:00(미국 중부 시각), 매일 16:00~17:00 휴장
  - 코인은 24시간 장중으로 보고 10초마다 조회(업비트 제한 IP당 초당 10회 안, 두 코인을 한 번에 조회)
- 연속 실패 시 재시도 간격을 15초부터 두 배씩 늘려 최대 10분(종목 없음은 30분)까지 기다립니다. 나스닥 100 선물과 WTI 유가는 네트워크 오류가 아닌 실패(서버 오류, 형식 변경, 종목 없음)일 때 1분보다 짧게 기다리지 않습니다.
- 같은 종목 타일이 여러 개여도 한 번만 조회하며, 현재 페이지에 보이는 타일만 조회하고 창을 트레이로 숨기면 조회를 멈춥니다.
- 타일에는 종목명, 현재가, 전일 대비 금액 · 등락률(상승 빨강, 하락 파랑)과 마지막 조회 시각을 표시합니다. 실패해도 마지막 정상 값을 유지하고 `종목 없음`, `네트워크 오류`, `시세 서버 오류`, `시세 형식 변경`을 구분해 표시합니다.
- 넥스트레이드 거래 국내 주식은 프리마켓(08:00~08:50, 마지막 가격은 KRX 개장 전까지 유지)과 애프터마켓(15:30~20:00) 동안 `프리` 또는 `애프터`를 표시하고, 그 밖의 시간에는 KRX 가격을 표시합니다.
- 미국 주식은 주간거래(한국 낮 시간) · 프리마켓 · 애프터마켓 동안 `주간` · `프리` · `애프터`를 표시합니다(미국 지수 · 선물 제외). 세션 전환 직후 새 세션 첫 체결 전까지 직전 장외 시세를 유지하며, 정규장 새 체결 또는 체결 후 12시간이 지나면 정규장 가격으로 돌아갑니다(앱 재시작 시 유지값 해제). 알 수 없는 세션 값은 `장외` 표시로 보여 줍니다.

</details>

<details>
<summary><strong>하드웨어 타일: LHM · 직접 입력</strong></summary>

> **0.3.6부터 하드웨어 타일의 기본 소스에서 CPU 온도 항목이 빠졌습니다.** 기존 타일의 CPU 온도 항목은 `→LHM`으로 표시되며, 기본 소스에서는 새로 고를 수 없습니다.

- 편집 창 **동작** 탭에서 **하드웨어** 카드를 고르고 **데이터** 탭에서 소스를 선택합니다: **기본 (설치 불필요)**(CPU · RAM · GPU 사용률 등), **LHM**(온도 · 팬 등 전체 센서), **직접 입력 (고급)**(로컬 URL 값). 표시 항목이 있는 상태에서 기본 소스로 바꾸면 항목이 지워지므로 확인을 묻습니다.
- 타일당 최대 4개 항목을 넣을 수 있고, **표시 항목** 탭에서 이름(최대 24자) · 단위 · 표시 자릿수 · 제목 색과 갱신 주기(`2.5 · 5 · 10 · 30초`)를 설정합니다. 순서는 왼쪽 손잡이 드래그 또는 위 · 아래 단추로 바꿉니다.
- **값 색 자동**: 사용률(`%`)은 70% 이상 노랑 / 90% 이상 빨강, 온도(`°C`)는 70°C 이상 노랑 / 85°C 이상 빨강입니다. LHM이 장치 한계 온도(DDR5 `High Limit` · `Critical High Limit`, NVMe `Warning Temperature` · `Critical Temperature`)를 주면 그 값을 기준으로 삼습니다. 전압 · 전력 · 클럭 · 팬 등은 중립 색입니다. 기본 소스 타일의 항목 제목 색은 **모양** 탭에서 고릅니다.
- **LHM** 소스(LibreHardwareMonitor 0.9.6 이상):
  1. LHM을 실행하고 Remote Web Server → Run을 켭니다(기본 주소 `http://127.0.0.1:8085`).
  2. 설정 변경 후 File → Exit로 정상 종료했다가 다시 실행합니다(강제 종료 시 설정 미저장).
  3. 다른 PC의 접속을 막으려면 **연결 설정 > 방화벽 > 다른 PC 접속 차단**을 누르고 Windows 관리자 승인을 허용합니다.
  - **주의**: LHM 0.9.6 웹 서버는 `127.0.0.1`만 지정할 수 없어 이 PC의 모든 네트워크 주소에서 열립니다. **다른 PC 접속 차단**은 해당 포트의 인바운드 TCP 차단 규칙(예: `TouchDeck - Block LHM web server (TCP 8085)`)을 추가하며(중복 방지, 첫 실행 허용 규칙보다 우선), **차단 해제**는 같은 이름의 규칙만 지웁니다.
  - LHM 0.9.6은 재시작 시 웹 서버 인증이 깨지는 결함([LHM 이슈 #1552](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/issues/1552))이 있어 인증 사용을 권하지 않습니다.
- **직접 입력 (고급)**: `127.0.0.1`, `localhost`, `[::1]`의 `http://` 주소와 JSON Pointer(예: `/value`)만 허용합니다. GET만 보내고 리다이렉트 · 프록시를 쓰지 않으며, 연결 0.5초 · 전체 1초 초과 또는 1 MiB 초과 응답은 실패로 처리합니다. `localhost`는 IPv6(`::1`)를 먼저 시도하므로 IPv4 전용 서버는 `127.0.0.1`을 입력하세요.
- 같은 주소는 타일이 여러 개여도 한 번만 요청하고, 실패 시 `5 · 10 · 20 · 30초` 간격으로 재시도하며 화면에서 사라지면 20초 뒤 요청을 멈춥니다. 오류 상태는 `미응답`, `항목 없음`, `형식 오류`, 열쇠 아이콘과 `인증`(HTTP 401 · 403), `확인 필요`로 구분합니다.
- 가져온 설정의 LHM · 직접 입력 타일은 `확인 필요` 상태로 시작합니다. LHM 웹 서버는 GET 요청으로 팬 제어 값 변경과 최소 · 최대 초기화도 받으므로, 다른 사람이 준 설정의 주소는 반드시 확인한 뒤 허용하세요(센서 목록에서 고른 항목은 읽기 주소만 생성).
- 웹 서버 인증 정보는 별도 파일(`data_secrets.dat`)에 현재 Windows 사용자 계정(DPAPI)으로 암호화해 저장하므로 다른 PC나 계정에서는 다시 입력해야 합니다.

</details>

<details>
<summary><strong>타일 폴더 (하위 페이지)</strong></summary>

| 항목 | 동작 |
|---|---|
| 만들기 | 편집 모드에서 빈 칸을 누르고 **동작** 탭에서 **타일 폴더** 카드 선택(**탐색기 폴더 열기**와 별개) |
| 들어가기 | 폴더 타일 누름. 편집 모드에서는 편집 창의 **저장하고 폴더 안으로** 또는 우클릭 **폴더 안으로** |
| 돌아오기 | 하단 바의 **뒤로** 버튼, 경로(`페이지 › 폴더 › …`)의 이름, 폴더 안에서 오른쪽으로 쓸기(폴더 안에서는 페이지 미전환) |
| 옮기기 | 편집 창 **관리** 탭의 복제 · 이동 목록, 또는 타일을 하단 바 뒤로 버튼 · 경로 이름 위로 드래그(보관함 경유 가능) |
| 함께 움직이는 범위 | 복제 · 이동 · 보관 · 삭제 시 안의 타일 전부(타일이 든 폴더는 삭제 전 확인) |
| 깊이 | 여러 단 중첩 가능. 허용 단수 끝에서는 새 폴더 만들기와 이동이 꺼지며 카드와 보관함에 사유 표시 |
| 칸 수 | 페이지와 같은 가로×세로. 폴더 내 페이지 넘김 없음(칸이 모자라면 하위 폴더로 분할) |
| 정보 타일 | 닫힌 폴더 안의 타일은 조회하지 않고 폴더를 열면 즉시 조회 |

- 허용 단수보다 깊은 폴더가 든 설정을 불러오면 넘치는 폴더는 안의 타일과 함께 보관함으로 이동합니다.
- 타일 폴더가 든 설정을 0.3.5 이하에서 열면 읽지 못해 기본값으로 초기화되며(원본은 `config.json.corrupt-<시각>`으로 보존), 0.3.6에서는 지원하지 않는 타일로 보이지만 내용은 지워지지 않습니다. 이전 버전으로 돌아가기 전에 설정을 내보내 두세요.

</details>

<details>
<summary><strong>네이티브 CLI (<code>touchdeck-cli</code>) · 라이브 반영</strong></summary>

- **실행 파일 위치**:
  - NSIS 설치본: `%LOCALAPPDATA%\TouchDeck\touchdeck-cli.exe`
  - 포터블판: `<포터블 폴더>\touchdeck-cli.exe`
  - 단독 CLI / 소스 빌드: 릴리스의 `TouchDeckCLI-<버전>-windows-x64.exe` 또는 `cd src-tauri && cargo build --release --bin touchdeck-cli`
- **주요 명령**: `config path|show|validate|init|set`, `page list|add|rename|remove|move|set-active`, `tile list|get|add|update|remove|move|swap`(폴더 내부 `--folder` 지원), `icon set|clear`, `backup list|create|restore`
- **안전 장치**: 전역 `--json` 구조화 출력과 종료 코드(`0`~`5`), `--config <path>` 격리, 변경 명령 `--dry-run`, 원자적 임시 파일 교체, `backups/` 자동 회전 백업(최근 30개), Discord DPAPI 비밀값 보존
- **라이브 반영**: 실행 중인 TouchDeck 창이 `config.json` 변경을 150 ms 디바운스로 감지해 자동 반영하며, 자체 저장 · 동일 내용 · 잘못된 JSON을 무시해 무한 루프와 상태 손상을 막습니다.
- **에이전트 가이드**: [`skills/touchdeck-cli/SKILL.md`](skills/touchdeck-cli/SKILL.md)

</details>

<details>
<summary><strong>기술 스택 · 폴더 구조</strong></summary>

| 영역 | 기술 |
|---|---|
| 데스크톱 런타임 | [Tauri v2](https://v2.tauri.app/) (Windows WebView2) |
| 백엔드 / Win32 | Rust (`windows` crate, `image`, `serde`) |
| 프론트엔드 | React 19, TypeScript, Vite, `lucide-react` |

```text
TouchDeck/
├── src/                        # React + TypeScript UI
│   ├── App.tsx                 # 패널, 드래그 앤 드롭, 페이지 전환, 창 크기 동기화
│   ├── editorTabs.ts           # 편집 창 탭 구성과 동작 카드 목록
│   ├── deckFolder.ts           # 타일 폴더 경로 · 이동 · 깊이 계산
│   └── components/
│       ├── ButtonTile.tsx      # 타일 렌더링 및 터치/포인터 드래그
│       ├── ButtonEditorModal.tsx  # 버튼 편집 창(미리보기, 탭, 동작 카드)
│       └── SettingsDrawer.tsx
├── skills/
│   └── touchdeck-cli/
│       └── SKILL.md            # 에이전트용 touchdeck-cli 사용 지침
└── src-tauri/src/              # Rust Win32 네이티브 백엔드
    ├── bin/
    │   └── touchdeck_cli.rs    # touchdeck-cli 콘솔 바이너리 진입점
    ├── cli/                    # CLI 파서, CRUD, 백업 회전, 검증, 테스트
    ├── config.rs               # 설정 저장/로드 및 포터블 경로 관리
    ├── watcher.rs              # config.json 외부 변경 감시(라이브 반영)
    ├── win_shell.rs            # .lnk/.url 해석 및 256px Jumbo 아이콘 추출
    ├── win_focus.rs            # 창 복원 및 포그라운드 활성화, 탐색기 중복 방지
    ├── win_media.rs            # Core Audio 볼륨 제어, 미디어 키, 단축키
    ├── win_window.rs           # 시작 프로그램 바로가기 관리
    ├── net.rs                  # WinHTTP GET(시간 제한, 응답 크기 제한, 리다이렉트 · 프록시 설정)
    ├── data.rs                 # 데이터 타일 조회 · 캐시 · 재시도와 데이터 소스(sources/) 해석
    ├── stock.rs                # 주식 · 지수 · 환율 · 코인 시세 조회(네이버 증권, Yahoo Finance, 업비트)와 종목 검색 및 조회 일정
    └── lib.rs                  # Tauri 커맨드 및 시스템 트레이
```

</details>

## 소스에서 빌드

Windows에서 Node.js 18+, Rust(`rustup`), Visual Studio Build Tools(C++를 사용한 데스크톱 개발), Microsoft Edge WebView2 Runtime(Windows 10/11 기본 내장)이 필요합니다.

```powershell
# 개발 실행
npm install
npm run tauri dev

# 설치 파일 및 단일 실행 파일 빌드 (실행 파일만 빌드하려면 -- --no-bundle 추가)
npm run tauri build
# 설치 파일: src-tauri/target/release/bundle/nsis/
# 단일 실행 파일: src-tauri/target/release/touchdeck.exe

# 단독 CLI 바이너리 빌드
cd src-tauri
cargo build --release --bin touchdeck-cli
# 결과물: src-tauri/target/release/touchdeck-cli.exe
```

실행 파일 옆에 `data/` 폴더를 만들거나 설정에서 **"포터블 모드 전환"**을 누르면 설정(`config.json`)과 아이콘(`assets/`)이 로컬에 저장됩니다.

## 라이선스

[MIT License](LICENSE)
