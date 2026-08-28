# Dwldr

Десктопное приложение на **Tauri + React + TypeScript** для скачивания видео/аудио через `yt-dlp`.

## Подготовка

1. Положите в корень проекта (рядом с `package.json`):
   - `yt-dlp.exe`
   - `ffmpeg.exe`
2. Установите зависимости и запустите:

```bash
npm install
npm run tauri dev
```

Сборка релиза:

```bash
npm run tauri build
```

## Режимы

| Режим | Команда |
|---|---|
| Видео | `yt-dlp.exe "URL"` |
| Лучшее качество | `yt-dlp.exe -f best "URL"` |
| Только аудио | `yt-dlp.exe -x "URL"` |
| В MP3 | `yt-dlp.exe -x --audio-format mp3 "URL"` |
| В папку «Музыка» | `yt-dlp.exe -x --audio-format mp3 -o "%USERPROFILE%\Music\%(title)s.%(ext)s" "URL"` |

По умолчанию файлы сохраняются в `%USERPROFILE%\Downloads`, кроме режима «Музыка».
