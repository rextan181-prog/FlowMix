# Безопасность FlowMix / Security

## Поддерживаемые версии

Исправления безопасности выходят только для последнего релиза из [Releases](https://github.com/rextan181-prog/FlowMix/releases/latest).

## Как сообщить о проблеме

Если нашёл уязвимость (например, в пульте с телефона по локальной сети) или подозреваешь, что установщик подменён:

1. Открой [issue](https://github.com/rextan181-prog/FlowMix/issues/new) с заголовком «Security».
2. Опиши, что и где происходит. Рабочий эксплойт и подробные шаги для атаки в открытом issue не публикуй: напиши, что они есть, и я договорюсь с тобой о закрытом канале.

Отвечаю в течение нескольких дней. Если проблема подтвердится, исправление выйдет отдельным релизом, а в его описании будет сказано, что было исправлено.

## Как проверить, что установщик настоящий

Все установщики собирает GitHub Actions из кода в этом репозитории ([release.yml](.github/workflows/release.yml)). С моего компьютера в Releases ничего не загружается.

```powershell
# 1. Аттестация GitHub: файл собран из этого репозитория
gh attestation verify .\FlowMix_<версия>_x64-setup.exe --repo rextan181-prog/FlowMix

# 2. Хэш совпадает с SHA256SUMS.txt из того же релиза
Get-FileHash .\FlowMix_<версия>_x64-setup.exe -Algorithm SHA256
```

FlowMix можно скачивать только со страницы [Releases](https://github.com/rextan181-prog/FlowMix/releases) этого репозитория. Копии на других сайтах, в архивах с паролем или в «сборках» из Telegram и YouTube — не мои.

## Что программа делает с сетью и системой

Список есть в README, раздел [«Почему это не вирус»](README.md#почему-это-не-вирус).

---

**English.** Report security issues by opening an [issue](https://github.com/rextan181-prog/FlowMix/issues/new) titled "Security"; leave out working exploit details and ask for a private channel. Only the latest release gets fixes. Verify installers with `gh attestation verify <file> --repo rextan181-prog/FlowMix` and the `SHA256SUMS.txt` in each release. Official downloads come only from this repository's Releases page.
