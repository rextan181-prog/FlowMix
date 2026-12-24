<p align="center">
  <img src="src-tauri/icons/128x128.png" alt="FlowMix" width="88" height="88">
</p>

<h1 align="center">FlowMix</h1>

<p align="center"><b>Ваш звук. Ваши правила.</b><br>
Your audio. Your rules.</p>

<p align="center">
  Бесплатный микшер громкости по приложениям для Windows 10/11.<br>
  Free, open-source per-app audio mixer for Windows 10/11.
</p>

<p align="center">
  <a href="https://github.com/rextan181-prog/FlowMix/releases/latest"><b>Скачать / Download</b></a>
  · <a href="docs/guide.ru.md">Инструкция</a>
  · <a href="docs/guide.en.md">User guide</a>
  · <a href="https://github.com/rextan181-prog/FlowMix/releases">Releases</a>
  · <a href="https://t.me/FlowM1x">Telegram</a>
</p>

<p align="center">
  <a href="#русский">Русский</a> · <a href="#english">English</a> ·
  <a href="#build-from-source--сборка-из-исходников">Build / Сборка</a>
</p>

---

## Русский

FlowMix объединяет звук приложений и устройств в одном микшере. Можно слушать игру и голосовой чат в наушниках, управлять музыкой отдельно, быстро менять выход и автоматически приглушать выбранные приложения, когда срабатывает триггер.

### Возможности

| | Что умеет FlowMix |
|---|---|
| Микшер | Индивидуальная громкость, mute, блокировка, панорама, группировка и solo; каналы приложений и шины устройств. |
| Маршрутизация | Направляйте приложения на отдельные доступные аудиоустройства; переключайте наушники и колонки A↔B. |
| Auto-Ducking | Приглушение выбранных приложений по активности микрофона, устройства или приложения; настройте порог, уровень, удержание и плавность возврата. Есть ручной Hold-to-Duck. |
| Эквалайзер | Параметрический EQ через отдельно устанавливаемый [Equalizer APO](https://sourceforge.net/projects/equalizerapo/), график фильтров, пресеты и Auto-Preamp. |
| Профили | Сохраняйте громкости, устройства и параметры звука; связывайте профиль с конкретным приложением или расписанием. Делитесь переносимыми сценами через код или файл `.flowmix`. |
| Управление | Горячие клавиши и OSD, быстрый микшер в трее, мини-HUD, таймер сна и базовые привязки MIDI. |
| Audio Doctor | Диагностика распространённых проблем со звуком Windows; исправления только по выбранному пользователем действию. |
| Дополнительно | Peak Guard для внезапных пиков, прослушивание микрофона, дублирование звука на второй выход и отдельно включаемый пульт в локальной сети. |

### Что нового в FlowMix 2.3.0

> Эти возможности относятся к версии 2.3.0. Если в Latest пока указана более ранняя версия, её установщик ещё не содержит этих изменений. Проверяйте [историю выпусков](https://github.com/rextan181-prog/FlowMix/releases), чтобы узнать, что входит в скачанную версию.

- **Два вида микшера.** Simple — удобные горизонтальные строки для основных настроек. Studio — вертикальные фейдеры, шины и расширенные инструменты. При первом запуске доступны мини-превью; выбор можно изменить в настройках.
- **Четыре темы:** Midnight Violet, Graphite, Daylight (светлая) и Amber. Тема и вид — локальные предпочтения, отдельно от аудиопрофилей.
- **Коррекция наушников.** Поиск модели, встроенные данные OPRA, выбор официального файла AutoEq по запросу или ручной импорт личного `ParametricEQ.txt`. Есть предпросмотр, сравнение Before/After и запоминание коррекции для выбранного выхода. Ручной EQ остаётся независимым.
- **Профили и игры.** Опциональный игровой режим с обнаружением полноэкранных игр, приоритетом явных правил и ручного выбора; запоминаемые маршруты приложений и резервный выход. Сохранённое предпочтение и подтверждённое состояние Windows показываются раздельно.
- **Изолированное измерение триггера.** Для выбранного приложения и поддерживаемой Windows — по отдельному согласию, локально в памяти. Звук не записывается, не сохраняется и не передаётся. Если безопасно выделить источник нельзя, автоопределение и калибровка приостанавливаются; остаются микрофон, устройство и ручное приглушение.

Некоторые функции требуют совместимых устройств, возможностей Windows и/или настройки Equalizer APO. Их наличие в интерфейсе не гарантирует работу на каждом оборудовании.

### Установка и первый запуск

1. Откройте **[последний стабильный релиз](https://github.com/rextan181-prog/FlowMix/releases/latest)** и скачайте Windows x64 установщик `FlowMix_<версия>_x64-setup.exe`.
2. Проверьте происхождение и SHA-256 файла по [инструкции проверки](#verify-a-release--проверка-релиза). Если файл не соответствует опубликованному или Windows показывает неожиданное предупреждение о безопасности, не запускайте его.
3. Установите FlowMix, выберите нужные устройства и настройте приложение. Подробнее — [пошаговая инструкция](docs/guide.ru.md); встроенная справка открывается кнопкой «?» или F1.
4. Обновления: **Настройки → Обновления**. Автоматическую проверку метаданных можно отключить. Установка новой версии начинается по вашей команде, после проверки Tauri-подписи обновления.

Equalizer APO нужен только для EQ; это отдельный сторонний проект, устанавливаемый по вашему выбору. Удаление FlowMix и восстановление изменённых системных настроек описаны в [политике конфиденциальности](PRIVACY.md).

### Прозрачность и безопасность

- Исходный код открыт под GPL-3.0-or-later. Официальные установщики собираются GitHub Actions из тегов релизов. Аттестация подтверждает происхождение, но не гарантирует отсутствие ошибок или угроз.
- Tauri-подпись обновления, SHA-256 и GitHub-аттестация не заменяют Windows Authenticode. Легитимное подписывание Windows готовится; одобрение и сертификат SignPath Foundation не получены. Не отключайте защитные механизмы Windows. [Политика подписания кода / Code signing policy](CODE_SIGNING.md).
- В проверенном коде нет облачной учётной записи FlowMix, рекламы или сервиса телеметрии. Описанные сетевые функции — GitHub Releases, запрашиваемые пользователем загрузки EQ/AutoEq и сторонние ссылки, а также опциональный локальный HTTP-пульт с PIN. HTTP-пульт не шифруется: используйте только доверенную локальную сеть, не открывайте его в интернет.
- Настройки, логи и резервные копии хранятся локально. FlowMix может менять громкость и маршруты Windows, выбранные настройки связи, автозапуск и управляемую конфигурацию Equalizer APO. Как управлять этими данными и изменениями: [PRIVACY.md](PRIVACY.md).
- [Исторический VirusTotal-отчёт для 2.1.0](https://www.virustotal.com/gui/file/139616d3bb6c02be1457afd5ed12813fa716c7938bc22c34da1743f62bd8e84d): 64 из 68 движков не нашли угроз, четыре сообщили срабатывания. Отчёт относится только к этому файлу, не к другим версиям.

Есть ошибка или пожелание? [GitHub Issues](https://github.com/rextan181-prog/FlowMix/issues) · [Telegram @FlowM1x](https://t.me/FlowM1x). Перед публикацией диагностики проверьте, нет ли в ней личных данных. О проблемах безопасности сообщайте согласно [SECURITY.md](SECURITY.md).

---

## English

FlowMix puts application and device audio controls into one mixer. Listen to a game and voice chat through your headset, adjust music independently, switch outputs quickly, and automatically duck selected applications when a trigger becomes active.

### Features

| | What FlowMix does |
|---|---|
| Mixer | Individual volume, mute, lock, pan, grouping and solo; app channels and device buses. |
| Routing | Send applications to separate available audio devices and switch between headphones and speakers with A↔B. |
| Auto-Ducking | Duck selected applications based on microphone, device or application activity. Adjust the threshold, level, release hold and fade. Manual Hold-to-Duck is available. |
| Equalizer | Parametric EQ via the separately installed [Equalizer APO](https://sourceforge.net/projects/equalizerapo/), filter graph, presets and Auto-Preamp. |
| Profiles | Save volume, devices and sound settings; bind profiles to a specific application or schedule. Share portable scenes as a code or `.flowmix` file. |
| Controls | Hotkeys and OSD, a quick tray mixer, Mini-HUD, sleep timer and basic MIDI bindings. |
| Audio Doctor | Diagnose common Windows audio problems; fixes require a selected user action. |
| More | Peak Guard for sudden peaks, microphone sidetone, dual-output mirroring and an optional local-network remote. |

### What's new in FlowMix 2.3.0

> These features belong to version 2.3.0. If Latest still points to an earlier version, that installer does not yet include these changes. Check the [release history](https://github.com/rextan181-prog/FlowMix/releases) to see what your downloadable version includes.

- **Two mixer layouts.** Simple provides horizontal rows for everyday controls. Studio provides vertical faders, buses and advanced controls. Preview the layouts on first launch and change your choice later in Settings.
- **Four themes:** Midnight Violet, Graphite, Daylight (light) and Amber. Theme and layout are local interface preferences, separate from audio profiles.
- **Headphone correction.** Model search, bundled OPRA data, on-demand official AutoEq file selection or manual import of a personal `ParametricEQ.txt`. Preview, compare Before/After and remember correction for the selected output. Manual EQ stays independent.
- **Profiles and games.** Opt-in fullscreen game detection with explicit rules and manual choices taking priority; remembered per-app routes and a fallback output. A saved preference is distinguished from a verified Windows policy state.
- **Isolated trigger measurement.** On supported Windows versions, a selected app may be measured in memory with separate, explicit consent. Audio is not recorded, saved or transmitted. If the source cannot be isolated safely, automatic detection and calibration pause rather than claim an independent reading. Microphone, device and manual triggers remain available.

Some features require compatible devices, Windows capabilities and/or Equalizer APO configuration. A visible control is not a guarantee of functionality on every hardware setup.

### Install and get started

1. Open the **[latest stable release](https://github.com/rextan181-prog/FlowMix/releases/latest)** and download the Windows x64 installer, `FlowMix_<version>_x64-setup.exe`.
2. Verify the installer origin and SHA-256 using the [release verification instructions](#verify-a-release--проверка-релиза). Do not run a file that differs from the published release or shows an unexpected Windows security warning.
3. Install FlowMix, choose your devices and set up the mixer. Follow the [step-by-step guide](docs/guide.en.md); the same help is available in the app via ? or F1.
4. Updates: **Settings → Updates**. Automatic metadata checks can be disabled. The installer is downloaded and installed only on your explicit Update command, with the Tauri updater signature verified.

Equalizer APO is required only for EQ and is a separate, optional upstream installation. See the [privacy policy](PRIVACY.md) for removal and restoring changed system settings.

### Transparency and security

- Source code is GPL-3.0-or-later. Official installers are built by GitHub Actions from release tags. Provenance establishes origin, not the absence of bugs or threats.
- The Tauri updater signature, SHA-256 and GitHub attestation are distinct from Windows Authenticode. Legitimate Windows code signing is in preparation; no SignPath Foundation approval or certificate is claimed. Do not disable Windows security protections. [Code signing policy](CODE_SIGNING.md).
- The reviewed code has no FlowMix cloud account, advertising or telemetry service. Network features are GitHub Releases, user-requested EQ/AutoEq downloads and external links, and an optional PIN-protected local HTTP remote. HTTP is not encrypted: use it only on a trusted local network and never expose it to the internet.
- Settings, logs and backups are kept locally. FlowMix can change Windows audio levels and routes, selected communications settings, startup settings and managed Equalizer APO configuration. See [PRIVACY.md](PRIVACY.md) for controls, data and removal.
- A [historical VirusTotal report for 2.1.0](https://www.virustotal.com/gui/file/139616d3bb6c02be1457afd5ed12813fa716c7938bc22c34da1743f62bd8e84d) recorded no detections from 64 of 68 engines and four detections. This concerns that precise file, not any other version.

Bugs and ideas: [GitHub Issues](https://github.com/rextan181-prog/FlowMix/issues) · [Telegram @FlowM1x](https://t.me/FlowM1x). Review diagnostic details before sharing them publicly. For security reports follow [SECURITY.md](SECURITY.md).

---

## Verify a release / Проверка релиза

Use the [GitHub release page](https://github.com/rextan181-prog/FlowMix/releases) for the exact version you downloaded. Replace `X.Y.Z` with that version and run these commands from the folder containing the installer. The first requires the [GitHub CLI](https://cli.github.com/).

Замените `X.Y.Z` на версию скачанного установщика, откройте PowerShell в папке с ним. Сверяйте результат именно со страницей этого релиза. Для аттестации нужен GitHub CLI.

```powershell
$version = "X.Y.Z"
$installer = ".\FlowMix_${version}_x64-setup.exe"
gh attestation verify $installer --repo rextan181-prog/FlowMix
Get-FileHash -LiteralPath $installer -Algorithm SHA256
```

Compare the hash against the release's published SHA-256 / `SHA256SUMS.txt`. A successful attestation or matching hash is evidence about the exact file; it is not Authenticode publisher signing or a guarantee of safety.

Сравните хэш с SHA-256, опубликованным в релизе / `SHA256SUMS.txt`. Совпадение и аттестация подтверждают конкретный файл и его происхождение, но не заменяют подпись издателя или проверку безопасности.

See the [release workflow](.github/workflows/release.yml) and [code signing policy](CODE_SIGNING.md) for details.

## Build from source / Сборка из исходников

Requirements / Понадобятся:

- Windows 10/11;
- [Node.js LTS](https://nodejs.org/);
- [Rust stable](https://rustup.rs/) (MSVC);
- Visual Studio Build Tools with **Desktop development with C++** / «Разработка классических приложений на C++».

From the repository root / В корне репозитория:

```powershell
npm ci
npm run tauri build
```

The default NSIS output location / Папка установщика по умолчанию: `src-tauri\target\release\bundle\nsis\`.

Development / Режим разработки: `npm run tauri dev`.

**Stack / Стек:** Tauri 2 · Rust · Windows WASAPI via the [windows crate](https://crates.io/crates/windows) · React · TypeScript · Tailwind CSS.

## License and attribution / Лицензия и атрибуция

- **FlowMix:** GPL-3.0-or-later — [LICENSE](LICENSE).
- **OPRA headphone data / Данные коррекции OPRA:** adapted from [OPRA by Roon](https://github.com/opra-project/OPRA), [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The [source and licensing notes](docs/autoeq-sources.md) document the pinned sources, authors, selection and adaptations. Personal imports and individually requested official AutoEq files are separate; they do not inherit the OPRA license. Third-party data rights may differ, and these on-demand files are not included in the FlowMix distribution.
- **Policies / Политики:** [Privacy policy / Конфиденциальность](PRIVACY.md) · [Code signing policy / Подписание кода](CODE_SIGNING.md) · [Security / Безопасность](SECURITY.md).
