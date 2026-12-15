# FlowMix

Микшер громкости по приложениям для Windows 10/11. Музыка сама становится тише, когда говорят в Discord. Есть эквалайзер, сцены, горячие клавиши и пульт с телефона. Бесплатно, код открыт.

**[Скачать последнюю версию](https://github.com/rextan181-prog/FlowMix/releases/latest)** · **[Как пользоваться](docs/guide.ru.md)** · Новости и бета: [Telegram @FlowM1x](https://t.me/FlowM1x)

![FlowMix: каналы приложений, шины устройств и авто-приглушение](docs/screenshot.png)

## Возможности

- **Громкость каждого приложения.** У каждой программы своя громкость и mute, и её можно вывести на своё устройство (наушники, колонки).
- **Авто-приглушение.** Пока говорят в Discord или Telegram, музыка и игра звучат тише. Разговор закончился — громкость возвращается.
- **Ear Guard.** Мягкий лимитер срезает внезапные громкие звуки: скримеры, саундборды.
- **Эквалайзер.** Параметрический EQ через [Equalizer APO](https://sourceforge.net/projects/equalizerapo/).
- **Сцены.** Gaming, Focus и Media переключаются сами, по запущенным программам. Сценой можно поделиться кодом или файлом `.flowmix`.
- **Горячие клавиши и OSD.** Например, Ctrl + клавиши громкости меняют громкость активного окна.
- **Ещё:**
  - MIDI-контроллеры;
  - пульт с телефона в локальной сети;
  - прослушивание своего микрофона;
  - дублирование звука на второе устройство.

Подробно, по шагам: [как пользоваться FlowMix](docs/guide.ru.md). Та же инструкция открывается в программе кнопкой «?» или клавишей F1.

## Почему это не вирус

Программа меняет громкость других приложений и живёт в трее, поэтому вопрос честный. Проверить можно вот что.

- **Весь код открыт.** Он лежит в этом репозитории, лицензия GPL-3.0.
- **Установщик собирает GitHub, а не мой компьютер.** Каждый релиз собирается в GitHub Actions из кода с тегом версии ([workflow](.github/workflows/release.yml)). GitHub выдаёт на установщик аттестацию, и по ней видно, что он собран именно из этого репозитория:

  ```powershell
  gh attestation verify .\FlowMix_2.2.0_x64-setup.exe --repo rextan181-prog/FlowMix
  ```

  Ещё можно сверить SHA-256 с файлом `SHA256SUMS.txt` в релизе:

  ```powershell
  Get-FileHash .\FlowMix_2.2.0_x64-setup.exe -Algorithm SHA256
  ```

- **Проверка антивирусами.** [Отчёт VirusTotal для 2.1.0](https://www.virustotal.com/gui/file/139616d3bb6c02be1457afd5ed12813fa716c7938bc22c34da1743f62bd8e84d): 64 из 68 антивирусов ничего не нашли, среди них Microsoft Defender, Kaspersky, ESET, Bitdefender, Dr.Web. Четыре сработавших (Arctic Wolf, DeepInstinct, SecureAge, Trapmine) — это эвристики на машинном обучении. Они часто помечают новые установщики без подписи кода.
- **Нет телеметрии, аккаунтов и рекламы.** Программа ничего о тебе не отправляет. В сеть она ходит в трёх случаях:
  - проверка обновлений: при запуске и раз в день FlowMix запрашивает у github.com файл `latest.json` этого репозитория. Отключается в «Настройки → Обновления». Новая версия скачивается только по кнопке «Обновить»; FlowMix проверяет подпись установщика и берёт его только из релизов этого репозитория;
  - кнопка «Установить» в разделе эквалайзера скачивает официальный установщик Equalizer APO с SourceForge и запускает его;
  - пульт с телефона открывает порт 7420 в локальной сети. По умолчанию он выключен, вход только по PIN.
- **Что программа меняет в системе:**
  - настройки и логи хранит в `%APPDATA%\com.flowmix.desktop`;
  - автозапуск, если его включить, добавляет запись в `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`;
  - кнопка «Выключить в Windows» (встроенное приглушение звука во время звонков) меняет ту же настройку, что вкладка «Связь» в панели «Звук»;
  - эквалайзер пишет свой блок в `config.txt` Equalizer APO между метками `FLOWMIX MANAGED EQ`;
  - установщик регистрирует расширение `.flowmix`.

При первом запуске Windows SmartScreen может показать предупреждение: у установщика пока нет платной подписи кода. Чтобы запустить, нажми «Подробнее», затем «Выполнить в любом случае».

Нашёл проблему с безопасностью? Смотри [SECURITY.md](SECURITY.md).

## Сборка из исходников

Понадобятся:
- Windows 10/11;
- [Node.js](https://nodejs.org/) (LTS);
- [Rust](https://rustup.rs/) (stable, MSVC);
- Visual Studio Build Tools с компонентом «Разработка классических приложений на C++».

```powershell
npm ci
npm run tauri build
```

Установщик появится в `src-tauri\target\release\bundle\nsis\`. Для разработки: `npm run tauri dev`.

**Стек:** Tauri 2, Rust (WASAPI через крейт [`windows`](https://crates.io/crates/windows)), React, TypeScript, Tailwind CSS.

## English

FlowMix is a free, open-source per-app volume mixer for Windows 10/11. Its features:
- **Auto-ducking:** music gets quieter while someone talks on Discord.
- **Ear Guard:** a peak limiter for sudden loud sounds.
- **EQ:** a parametric equalizer through Equalizer APO.
- **Scenes:** scenes that switch themselves, plus scene sharing.
- **Controls:** hotkeys with OSD, MIDI, and a phone remote.

How to use it: [user guide](docs/guide.en.md). The same guide opens inside the app with the "?" button or F1.

Release installers are built by GitHub Actions from this repository and carry a build-provenance attestation (`gh attestation verify`). There is no telemetry. FlowMix checks github.com for a new release at startup and once a day (turn it off in Settings → Updates); an update is downloaded only when you press "Update", and its installer signature is verified first. [VirusTotal report for 2.1.0](https://www.virustotal.com/gui/file/139616d3bb6c02be1457afd5ed12813fa716c7938bc22c34da1743f62bd8e84d): 64 of 68 engines are clean, including Microsoft Defender, Kaspersky, ESET and Bitdefender. The 4 hits are machine-learning heuristics that often flag new unsigned installers. Security issues: see [SECURITY.md](SECURITY.md).

## Лицензия

GPL-3.0-or-later, см. [LICENSE](LICENSE).
