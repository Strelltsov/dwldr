use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadMode {
    Video,
    Best,
    Audio,
    Mp3,
    Music,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    url: String,
    title: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressPayload {
    status: String,
    message: String,
    percent: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct NoticePayload {
    kind: String,
    message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MediaEntry {
    id: String,
    title: String,
    url: String,
    duration: Option<f64>,
    index: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MediaInfo {
    is_playlist: bool,
    title: String,
    url: String,
    duration: Option<f64>,
    total_duration: Option<f64>,
    count: usize,
    entries: Vec<MediaEntry>,
}

struct DownloadLock(Mutex<bool>);

fn project_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src-tauri must have a parent")
        .to_path_buf()
}

fn find_binary(name: &str) -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.push(project_root().join(name));

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
            candidates.push(dir.join("bin").join(name));
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(name));
    }

    for path in candidates {
        if path.is_file() {
            return Ok(path);
        }
    }

    Err(format!(
        "Не найден {name}. Положите файл в корень проекта рядом с package.json."
    ))
}

fn user_profile() -> Result<PathBuf, String> {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or_else(|| "Не удалось определить USERPROFILE".to_string())
}

fn downloads_dir() -> Result<PathBuf, String> {
    Ok(user_profile()?.join("Downloads"))
}

fn music_dir() -> Result<PathBuf, String> {
    Ok(user_profile()?.join("Music"))
}

fn resolve_output_dir(output_dir: Option<&str>, mode: &DownloadMode) -> Result<PathBuf, String> {
    let dir = match output_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => match mode {
            DownloadMode::Music => music_dir()?,
            _ => downloads_dir()?,
        },
    };

    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Не удалось создать папку назначения: {e}"))?;

    Ok(dir)
}

fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => out.push('_'),
            c if c.is_control() => out.push('_'),
            c => out.push(c),
        }
    }
    let trimmed = out.trim_matches([' ', '.']).to_string();
    if trimmed.is_empty() {
        "download".into()
    } else {
        trimmed
    }
}

fn expected_extensions(mode: &DownloadMode) -> &'static [&'static str] {
    match mode {
        DownloadMode::Mp3 | DownloadMode::Music => &["mp3"],
        DownloadMode::Audio => &["m4a", "opus", "ogg", "mp3", "webm", "wav", "aac"],
        DownloadMode::Video | DownloadMode::Best => &["mp4", "webm", "mkv", "mov", "m4a"],
    }
}

fn find_existing_file(dir: &Path, title: &str, mode: &DownloadMode) -> Option<PathBuf> {
    let safe = sanitize_filename(title);
    let safe_lower = safe.to_lowercase();

    for ext in expected_extensions(mode) {
        let path = dir.join(format!("{safe}.{ext}"));
        if path.is_file() {
            return Some(path);
        }
    }

    let Ok(entries) = std::fs::read_dir(dir) else {
        return None;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.eq_ignore_ascii_case(&safe) || stem.to_lowercase() == safe_lower {
            return Some(path);
        }
    }

    None
}

fn build_args(
    mode: &DownloadMode,
    url: &str,
    ffmpeg_dir: &Path,
    output_dir: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();

    args.push("--newline".into());
    args.push("--no-playlist".into());
    args.push("--ffmpeg-location".into());
    args.push(ffmpeg_dir.to_string_lossy().into_owned());

    match mode {
        DownloadMode::Video => {}
        DownloadMode::Best => {
            args.push("-f".into());
            args.push("best".into());
        }
        DownloadMode::Audio => {
            args.push("-x".into());
        }
        DownloadMode::Mp3 | DownloadMode::Music => {
            args.push("-x".into());
            args.push("--audio-format".into());
            args.push("mp3".into());
        }
    }

    let out = output_dir.join("%(title)s.%(ext)s");
    args.push("-o".into());
    args.push(out.to_string_lossy().into_owned());
    args.push(url.to_string());
    args
}

fn emit_progress(app: &AppHandle, status: &str, message: &str, percent: Option<f64>) {
    let _ = app.emit(
        "download-progress",
        ProgressPayload {
            status: status.to_string(),
            message: message.to_string(),
            percent,
        },
    );
}

fn emit_notice(app: &AppHandle, kind: &str, message: &str) {
    let _ = app.emit(
        "download-notice",
        NoticePayload {
            kind: kind.to_string(),
            message: message.to_string(),
        },
    );
}

fn parse_percent(line: &str) -> Option<f64> {
    let trimmed = line.trim();
    if !trimmed.contains('%') {
        return None;
    }
    for part in trimmed.split_whitespace() {
        if let Some(num) = part.strip_suffix('%') {
            if let Ok(value) = num.parse::<f64>() {
                return Some(value);
            }
        }
    }
    None
}

fn describe_line(line: &str) -> Option<(String, Option<f64>)> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }

    let percent = parse_percent(line);

    if line.contains("[download]") {
        if line.contains("Destination:") {
            return Some(("Скачивание файла…".into(), percent));
        }
        if percent.is_some() {
            return Some((format!("Скачивание: {line}"), percent));
        }
        return Some((line.to_string(), percent));
    }

    if line.contains("[ExtractAudio]") || line.contains("Extracting audio") {
        return Some(("Извлечение аудио…".into(), percent));
    }

    if line.contains("[ffmpeg]") || line.to_lowercase().contains("converting") {
        return Some(("Конвертация через ffmpeg…".into(), percent));
    }

    if line.starts_with("[info]") || line.starts_with("[youtube]") {
        return Some((line.to_string(), percent));
    }

    if line.starts_with("ERROR:") || line.contains("ERROR:") {
        return Some((line.to_string(), percent));
    }

    Some((line.to_string(), percent))
}

fn clear_busy(app: &AppHandle) {
    if let Some(lock) = app.try_state::<DownloadLock>() {
        if let Ok(mut busy) = lock.0.lock() {
            *busy = false;
        }
    }
}

fn spawn_ytdlp(ytdlp: &Path, args: &[String]) -> Result<std::process::Child, String> {
    let mut cmd = Command::new(ytdlp);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    cmd.spawn()
        .map_err(|e| format!("Не удалось запустить yt-dlp: {e}"))
}

fn run_ytdlp_capture(ytdlp: &Path, args: &[String]) -> Result<String, String> {
    let mut child = spawn_ytdlp(ytdlp, args)?;
    let mut stdout = String::new();
    let mut stderr = String::new();

    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut stderr);
    }

    let status = child
        .wait()
        .map_err(|e| format!("Ошибка ожидания yt-dlp: {e}"))?;

    if status.success() {
        Ok(stdout)
    } else {
        let err = stderr
            .lines()
            .rev()
            .find(|l| l.contains("ERROR:") || !l.trim().is_empty())
            .unwrap_or("yt-dlp вернул ошибку")
            .to_string();
        Err(err)
    }
}

fn value_duration(value: &Value) -> Option<f64> {
    value
        .get("duration")
        .and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|n| n as f64)))
        .filter(|d| *d > 0.0)
}

fn entry_url(entry: &Value) -> Option<String> {
    if let Some(url) = entry
        .get("webpage_url")
        .and_then(|v| v.as_str())
        .filter(|u| u.starts_with("http"))
    {
        return Some(url.to_string());
    }

    if let Some(id) = entry.get("id").and_then(|v| v.as_str()).filter(|id| !id.is_empty()) {
        let extractor = entry
            .get("ie_key")
            .or_else(|| entry.get("extractor_key"))
            .or_else(|| entry.get("extractor"))
            .and_then(|v| v.as_str())
            .unwrap_or("youtube")
            .to_lowercase();

        if extractor.contains("youtube") || id.len() == 11 {
            return Some(format!("https://www.youtube.com/watch?v={id}"));
        }
    }

    entry
        .get("url")
        .and_then(|v| v.as_str())
        .filter(|u| u.starts_with("http"))
        .map(str::to_string)
}

fn parse_media_info(json: &Value, fallback_url: &str) -> Result<MediaInfo, String> {
    let entries_raw = json.get("entries").and_then(|v| v.as_array());

    if let Some(raw_entries) = entries_raw {
        let mut entries = Vec::new();
        let mut total_duration = 0.0;
        let mut has_duration = false;

        for (idx, entry) in raw_entries.iter().enumerate() {
            if entry.is_null() {
                continue;
            }

            let title = entry
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|t| !t.is_empty() && *t != "[Deleted video]" && *t != "[Private video]")
                .unwrap_or("Без названия")
                .to_string();

            let Some(url) = entry_url(entry) else {
                continue;
            };

            let id = entry
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let duration = value_duration(entry);
            if let Some(d) = duration {
                total_duration += d;
                has_duration = true;
            }

            entries.push(MediaEntry {
                id: if id.is_empty() {
                    format!("item-{idx}")
                } else {
                    id
                },
                title,
                url,
                duration,
                index: idx + 1,
            });
        }

        if entries.is_empty() {
            return Err("В плейлисте не найдено доступных видео".into());
        }

        let title = json
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Плейлист")
            .to_string();

        let url = json
            .get("webpage_url")
            .or_else(|| json.get("original_url"))
            .and_then(|v| v.as_str())
            .unwrap_or(fallback_url)
            .to_string();

        return Ok(MediaInfo {
            is_playlist: true,
            title,
            url,
            duration: None,
            total_duration: if has_duration {
                Some(total_duration)
            } else {
                None
            },
            count: entries.len(),
            entries,
        });
    }

    let title = json
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Без названия")
        .to_string();
    let url = json
        .get("webpage_url")
        .or_else(|| json.get("original_url"))
        .and_then(|v| v.as_str())
        .unwrap_or(fallback_url)
        .to_string();
    let id = json
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("single")
        .to_string();
    let duration = value_duration(json);

    let entry = MediaEntry {
        id: id.clone(),
        title: title.clone(),
        url: url.clone(),
        duration,
        index: 1,
    };

    Ok(MediaInfo {
        is_playlist: false,
        title,
        url,
        duration,
        total_duration: duration,
        count: 1,
        entries: vec![entry],
    })
}

#[tauri::command]
fn read_clipboard() -> Result<String, String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("Буфер обмена недоступен: {e}"))?;
    let text = clipboard
        .get_text()
        .map_err(|e| format!("Не удалось прочитать буфер обмена: {e}"))?;
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("Буфер обмена пуст".into());
    }
    Ok(text)
}

#[tauri::command]
fn inspect_url(url: String) -> Result<MediaInfo, String> {
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err("Введите ссылку".into());
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Ссылка должна начинаться с http:// или https://".into());
    }

    let ytdlp = find_binary("yt-dlp.exe")?;
    let args = vec![
        "-J".to_string(),
        "--flat-playlist".to_string(),
        "--no-download".to_string(),
        url.clone(),
    ];

    let stdout = run_ytdlp_capture(&ytdlp, &args)?;
    let json: Value = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("Не удалось разобрать ответ yt-dlp: {e}"))?;

    parse_media_info(&json, &url)
}

#[tauri::command]
fn start_download(
    app: AppHandle,
    lock: State<'_, DownloadLock>,
    items: Vec<DownloadItem>,
    mode: DownloadMode,
    output_dir: Option<String>,
) -> Result<(), String> {
    if items.is_empty() {
        return Err("Не выбрано ни одного видео".into());
    }

    for item in &items {
        let url = item.url.trim();
        if url.is_empty() {
            return Err("Пустая ссылка в списке".into());
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(format!("Некорректная ссылка: {url}"));
        }
    }

    {
        let mut busy = lock.0.lock().map_err(|_| "Внутренняя ошибка блокировки")?;
        if *busy {
            return Err("Уже идёт скачивание".into());
        }
        *busy = true;
    }

    let ytdlp = match find_binary("yt-dlp.exe") {
        Ok(p) => p,
        Err(e) => {
            clear_busy(&app);
            return Err(e);
        }
    };

    let ffmpeg = match find_binary("ffmpeg.exe") {
        Ok(p) => p,
        Err(e) => {
            clear_busy(&app);
            return Err(e);
        }
    };

    let ffmpeg_dir = match ffmpeg.parent() {
        Some(dir) => dir.to_path_buf(),
        None => {
            clear_busy(&app);
            return Err("Некорректный путь к ffmpeg.exe".into());
        }
    };

    let destination = match resolve_output_dir(output_dir.as_deref(), &mode) {
        Ok(dir) => dir,
        Err(e) => {
            clear_busy(&app);
            return Err(e);
        }
    };

    let destination_display = destination.to_string_lossy().into_owned();
    let total = items.len();

    emit_progress(
        &app,
        "preparing",
        &format!("Подготовка {total} файл(ов)…\nПапка: {destination_display}"),
        None,
    );

    let app_clone = app.clone();
    std::thread::spawn(move || {
        let mut downloaded = 0usize;
        let mut skipped = 0usize;
        let mut failed: Vec<String> = Vec::new();

        for (idx, item) in items.into_iter().enumerate() {
            let current = idx + 1;
            let title = item
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .unwrap_or("Без названия")
                .to_string();
            let url = item.url.trim().to_string();

            emit_progress(
                &app_clone,
                "downloading",
                &format!("[{current}/{total}] {title}"),
                Some(((current - 1) as f64 / total as f64) * 100.0),
            );

            if let Some(existing) = find_existing_file(&destination, &title, &mode) {
                skipped += 1;
                let msg = format!(
                    "Уже скачано, пропуск:\n{}\n{}",
                    title,
                    existing.to_string_lossy()
                );
                emit_notice(&app_clone, "skipped", &msg);
                emit_progress(
                    &app_clone,
                    "downloading",
                    &format!("[{current}/{total}] Пропуск (уже есть): {title}"),
                    Some((current as f64 / total as f64) * 100.0),
                );
                continue;
            }

            let args = build_args(&mode, &url, &ffmpeg_dir, &destination);
            match run_download(&app_clone, &ytdlp, &args, current, total, &title) {
                Ok(()) => {
                    downloaded += 1;
                }
                Err(err) => {
                    failed.push(format!("{title}: {err}"));
                    emit_notice(
                        &app_clone,
                        "error",
                        &format!("Ошибка «{title}»: {err}"),
                    );
                }
            }
        }

        let summary = format!(
            "Готово.\nСкачано: {downloaded}\nПропущено (уже есть): {skipped}\nОшибок: {}\nПапка: {destination_display}",
            failed.len()
        );

        if failed.is_empty() {
            emit_progress(&app_clone, "done", &summary, Some(100.0));
        } else if downloaded > 0 || skipped > 0 {
            emit_progress(
                &app_clone,
                "done",
                &format!("{summary}\n\n{}", failed.join("\n")),
                Some(100.0),
            );
        } else {
            emit_progress(
                &app_clone,
                "error",
                &format!("{summary}\n\n{}", failed.join("\n")),
                None,
            );
        }

        clear_busy(&app_clone);
    });

    Ok(())
}

fn run_download(
    app: &AppHandle,
    ytdlp: &Path,
    args: &[String],
    current: usize,
    total: usize,
    title: &str,
) -> Result<(), String> {
    let mut child = spawn_ytdlp(ytdlp, args)?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let app_out = app.clone();
    let title_out = title.to_string();
    let out_handle = std::thread::spawn(move || {
        if let Some(out) = stdout {
            let reader = BufReader::new(out);
            for line in reader.lines().flatten() {
                if let Some((message, percent)) = describe_line(&line) {
                    let item_percent = percent.map(|p| {
                        let base = ((current - 1) as f64 / total as f64) * 100.0;
                        base + (p / total as f64)
                    });
                    emit_progress(
                        &app_out,
                        "downloading",
                        &format!("[{current}/{total}] {title_out}\n{message}"),
                        item_percent,
                    );
                }
            }
        }
    });

    let app_err = app.clone();
    let title_err = title.to_string();
    let err_handle = std::thread::spawn(move || {
        let mut last_error = String::new();
        if let Some(err) = stderr {
            let reader = BufReader::new(err);
            for line in reader.lines().flatten() {
                if line.contains("ERROR:") {
                    last_error = line.clone();
                }
                if let Some((message, percent)) = describe_line(&line) {
                    let item_percent = percent.map(|p| {
                        let base = ((current - 1) as f64 / total as f64) * 100.0;
                        base + (p / total as f64)
                    });
                    emit_progress(
                        &app_err,
                        "downloading",
                        &format!("[{current}/{total}] {title_err}\n{message}"),
                        item_percent,
                    );
                }
            }
        }
        last_error
    });

    let status = child
        .wait()
        .map_err(|e| format!("Ошибка ожидания yt-dlp: {e}"))?;

    let _ = out_handle.join();
    let last_error = err_handle.join().unwrap_or_default();

    if status.success() {
        Ok(())
    } else if !last_error.is_empty() {
        Err(last_error)
    } else {
        Err(format!(
            "yt-dlp завершился с кодом {}",
            status.code().unwrap_or(-1)
        ))
    }
}

#[tauri::command]
fn get_paths() -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({
        "downloads": downloads_dir()?.to_string_lossy(),
        "music": music_dir()?.to_string_lossy(),
        "ytdlp": find_binary("yt-dlp.exe").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        "ffmpeg": find_binary("ffmpeg.exe").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
    }))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(DownloadLock(Mutex::new(false)))
        .invoke_handler(tauri::generate_handler![
            start_download,
            get_paths,
            read_clipboard,
            inspect_url
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
