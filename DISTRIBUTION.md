# Сборка YouMP3 для Windows

Для настольной версии нужны Rust MSVC x64, Visual Studio Build Tools с C++, WebView2, Node.js 22+ и npm. Выполните `npm ci`. Положите Windows-сборки yt-dlp.exe и ffmpeg.exe в `tools/`, а их лицензии с именами `yt-dlp*.txt` и `FFmpeg*.txt` в `tools/licenses/`. Пример подготовки есть в [.github/workflows/release.yml](.github/workflows/release.yml).

```powershell
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm test
npm run tauri:bundle
```

Установщик NSIS появится в `src-tauri/target/release/bundle/nsis/`. Для запуска теста `npm run test:listener:desktop` нужен Playwright Core.

## Выпуск

Синхронизируйте версии в package.json, package-lock.json, src-tauri/Cargo.toml, src-tauri/Cargo.lock, src-tauri/tauri.conf.json и public/index.html. Зафиксируйте изменения перед упаковкой. Архив исходников формируется из HEAD.

При локальной публикации укажите путь к существующему закрытому ключу в `TAURI_SIGNING_PRIVATE_KEY_PATH`. Используйте ключ, соответствующий открытому ключу в конфигурации установленной версии. Храните резервную копию отдельно от Git.

```powershell
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
npm exec --yes --package=@tauri-apps/cli@2.13.1 -- tauri signer sign --app-version $version "src-tauri/target/release/bundle/nsis/YouMP3_${version}_x64-setup.exe"
if ($LASTEXITCODE) { throw 'Signing failed' }
node scripts/release-assets.mjs
if ($LASTEXITCODE) { throw 'Packaging failed' }
$assets = (Get-ChildItem "release/v$version" -File).FullName
gh release create "v$version" --target (git rev-parse HEAD) --latest --title "YouMP3 $version" --generate-notes @assets
```

Для автоматической публикации из main в GitHub Actions нужен секрет TAURI_SIGNING_PRIVATE_KEY и, при наличии пароля, TAURI_SIGNING_PRIVATE_KEY_PASSWORD. Без ключа публикация выполняется локально. Подпись пакета обновления Tauri и подпись издателя Windows независимы. Сертификат Authenticode в этой сборке не используется.

Tauri читает latest.json. Старые клиенты Electron читают yoump3-v1.yml или latest.yml. Только эти два файла показывают переходную версию 1.9.1, чтобы клиенты до 1.9.0 включительно могли перейти на новую нумерацию. Все три файла указывают на один установщик.

## Данные

Сервер слушает случайный порт на 127.0.0.1. Обе настольные версии используют `%APPDATA%\yoump3-local\audio`. Установщик Tauri по умолчанию использует собственную папку в локальном профиле Windows. При переходе с Electron прежняя установка может остаться отдельно.
