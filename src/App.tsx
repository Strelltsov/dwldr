import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import "./App.css";

type DownloadMode = "video" | "best" | "audio" | "mp3" | "music";

type ProgressPayload = {
  status: "idle" | "preparing" | "downloading" | "done" | "error" | string;
  message: string;
  percent: number | null;
};

type NoticePayload = {
  kind: string;
  message: string;
};

type AppPaths = {
  downloads: string;
  music: string;
};

type MediaEntry = {
  id: string;
  title: string;
  url: string;
  duration: number | null;
  index: number;
};

type MediaInfo = {
  isPlaylist: boolean;
  title: string;
  url: string;
  duration: number | null;
  totalDuration: number | null;
  count: number;
  entries: MediaEntry[];
};

const MODES: { id: DownloadMode; title: string; hint: string }[] = [
  {
    id: "video",
    title: "Видео",
    hint: "yt-dlp «ссылка»",
  },
  {
    id: "best",
    title: "Лучшее качество",
    hint: "yt-dlp -f best",
  },
  {
    id: "audio",
    title: "Только аудио",
    hint: "yt-dlp -x",
  },
  {
    id: "mp3",
    title: "В MP3",
    hint: "yt-dlp -x --audio-format mp3",
  },
  {
    id: "music",
    title: "В папку «Музыка»",
    hint: "MP3 → папка Музыка",
  },
];

function formatDuration(totalSeconds: number | null | undefined): string {
  if (totalSeconds == null || !Number.isFinite(totalSeconds) || totalSeconds <= 0) {
    return "—";
  }
  const sec = Math.round(totalSeconds);
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }
  return `${m}:${String(s).padStart(2, "0")}`;
}

function App() {
  const [url, setUrl] = useState("");
  const [mode, setMode] = useState<DownloadMode>("mp3");
  const [outputDir, setOutputDir] = useState("");
  const [busy, setBusy] = useState(false);
  const [inspecting, setInspecting] = useState(false);
  const [media, setMedia] = useState<MediaInfo | null>(null);
  const [inspectedUrl, setInspectedUrl] = useState("");
  const [selected, setSelected] = useState<Record<string, boolean>>({});
  const [progress, setProgress] = useState<ProgressPayload>({
    status: "idle",
    message: "Вставьте ссылку — приложение сначала получит информацию о видео/плейлисте.",
    percent: null,
  });
  const [toast, setToast] = useState<{
    type: "ok" | "err" | "info";
    text: string;
  } | null>(null);
  const [paths, setPaths] = useState<AppPaths | null>(null);

  useEffect(() => {
    invoke<AppPaths>("get_paths")
      .then((result) => {
        setPaths(result);
        setOutputDir((current) => current || result.downloads);
      })
      .catch(() => setPaths(null));
  }, []);

  useEffect(() => {
    let unlistenProgress: (() => void) | undefined;
    let unlistenNotice: (() => void) | undefined;

    listen<ProgressPayload>("download-progress", (event) => {
      const payload = event.payload;
      setProgress(payload);

      if (payload.status === "done") {
        setBusy(false);
        setToast({ type: "ok", text: "Скачивание завершено" });
      } else if (payload.status === "error") {
        setBusy(false);
        setToast({ type: "err", text: "Ошибка скачивания" });
      } else {
        setBusy(true);
      }
    }).then((fn) => {
      unlistenProgress = fn;
    });

    listen<NoticePayload>("download-notice", (event) => {
      const { kind, message } = event.payload;
      if (kind === "skipped") {
        setToast({ type: "info", text: message.split("\n")[0] || message });
      } else if (kind === "error") {
        setToast({ type: "err", text: message });
      } else {
        setToast({ type: "info", text: message });
      }
    }).then((fn) => {
      unlistenNotice = fn;
    });

    return () => {
      unlistenProgress?.();
      unlistenNotice?.();
    };
  }, []);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 5000);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const selectMode = useCallback(
    (next: DownloadMode) => {
      setMode(next);
      if (next === "music" && paths?.music) {
        setOutputDir(paths.music);
      }
    },
    [paths],
  );

  const selectedEntries = useMemo(() => {
    if (!media) return [];
    return media.entries.filter((entry) => selected[entry.id]);
  }, [media, selected]);

  const selectedDuration = useMemo(() => {
    let total = 0;
    let has = false;
    for (const entry of selectedEntries) {
      if (entry.duration != null) {
        total += entry.duration;
        has = true;
      }
    }
    return has ? total : null;
  }, [selectedEntries]);

  const applyMedia = useCallback((info: MediaInfo, sourceUrl: string) => {
    setMedia(info);
    setInspectedUrl(sourceUrl.trim());
    const nextSelected: Record<string, boolean> = {};
    for (const entry of info.entries) {
      nextSelected[entry.id] = true;
    }
    setSelected(nextSelected);
  }, []);

  const inspectLink = useCallback(
    async (nextUrl: string): Promise<MediaInfo | null> => {
      const trimmed = nextUrl.trim();
      if (!trimmed) {
        setProgress({
          status: "error",
          message: "Введите ссылку",
          percent: null,
        });
        setToast({ type: "err", text: "Нет ссылки" });
        return null;
      }

      setInspecting(true);
      setProgress({
        status: "preparing",
        message: "Получение информации через yt-dlp -J…",
        percent: null,
      });

      try {
        const info = await invoke<MediaInfo>("inspect_url", { url: trimmed });
        applyMedia(info, trimmed);
        setProgress({
          status: "idle",
          message: info.isPlaylist
            ? `Плейлист «${info.title}»: ${info.count} видео. Отметьте нужные и нажмите «Скачать».`
            : `Найдено: «${info.title}». Можно скачивать.`,
          percent: null,
        });
        return info;
      } catch (err) {
        const message = typeof err === "string" ? err : String(err);
        setMedia(null);
        setInspectedUrl("");
        setSelected({});
        setProgress({ status: "error", message, percent: null });
        setToast({ type: "err", text: "Не удалось получить информацию" });
        return null;
      } finally {
        setInspecting(false);
      }
    },
    [applyMedia],
  );

  const startDownloadItems = useCallback(
    async (items: { url: string; title: string }[]) => {
      if (busy || inspecting) return;
      if (items.length === 0) {
        setToast({ type: "err", text: "Ничего не выбрано" });
        return;
      }

      setToast(null);
      setBusy(true);
      setProgress({
        status: "preparing",
        message: "Подготовка скачивания…",
        percent: null,
      });

      try {
        await invoke("start_download", {
          items,
          mode,
          outputDir: outputDir.trim() || null,
        });
      } catch (err) {
        const message = typeof err === "string" ? err : String(err);
        setBusy(false);
        setProgress({ status: "error", message, percent: null });
        setToast({ type: "err", text: "Не удалось начать скачивание" });
      }
    },
    [busy, inspecting, mode, outputDir],
  );

  const onInspectAndMaybeDownload = useCallback(
    async (nextUrl: string, autoDownloadSingle: boolean) => {
      if (busy || inspecting) return;

      const info = await inspectLink(nextUrl);
      if (!info) return;

      if (info.isPlaylist) {
        setToast({
          type: "info",
          text: `Плейлист: ${info.count} видео. Выберите нужные.`,
        });
        return;
      }

      if (autoDownloadSingle) {
        await startDownloadItems([
          {
            url: info.entries[0]?.url || info.url,
            title: info.entries[0]?.title || info.title,
          },
        ]);
      }
    },
    [busy, inspecting, inspectLink, startDownloadItems],
  );

  const onDownload = useCallback(async () => {
    if (busy || inspecting) return;

    if (media && inspectedUrl === url.trim()) {
      await startDownloadItems(
        selectedEntries.map((entry) => ({
          url: entry.url,
          title: entry.title,
        })),
      );
      return;
    }

    await onInspectAndMaybeDownload(url, true);
  }, [
    busy,
    inspecting,
    media,
    inspectedUrl,
    url,
    selectedEntries,
    startDownloadItems,
    onInspectAndMaybeDownload,
  ]);

  const onPasteAndDownload = useCallback(async () => {
    if (busy || inspecting) return;

    try {
      const text = await invoke<string>("read_clipboard");
      setUrl(text);
      setMedia(null);
      setInspectedUrl("");
      setSelected({});
      await onInspectAndMaybeDownload(text, true);
    } catch (err) {
      const message = typeof err === "string" ? err : String(err);
      setProgress({ status: "error", message, percent: null });
      setToast({ type: "err", text: "Не удалось вставить из буфера" });
    }
  }, [busy, inspecting, onInspectAndMaybeDownload]);

  const onPickFolder = useCallback(async () => {
    if (busy || inspecting) return;

    try {
      const selectedPath = await open({
        directory: true,
        multiple: false,
        defaultPath: outputDir || paths?.downloads || undefined,
        title: "Выберите папку для скачивания",
      });

      if (typeof selectedPath === "string" && selectedPath) {
        setOutputDir(selectedPath);
      }
    } catch (err) {
      const message = typeof err === "string" ? err : String(err);
      setToast({ type: "err", text: message });
    }
  }, [busy, inspecting, outputDir, paths]);

  const toggleEntry = useCallback((id: string) => {
    setSelected((prev) => ({ ...prev, [id]: !prev[id] }));
  }, []);

  const setAllSelected = useCallback(
    (value: boolean) => {
      if (!media) return;
      const next: Record<string, boolean> = {};
      for (const entry of media.entries) {
        next[entry.id] = value;
      }
      setSelected(next);
    },
    [media],
  );

  const locked = busy || inspecting;
  const percent = progress.percent ?? (busy ? undefined : 0);
  const showBar = busy || progress.status === "done";
  const primaryLabel = busy
    ? "Скачивание…"
    : inspecting
      ? "Анализ…"
      : media?.isPlaylist
        ? `Скачать выбранные (${selectedEntries.length})`
        : "Скачать";

  return (
    <main className="app">
      <header className="header">
        <h1>Dwldr</h1>
        <p>Скачивание через yt-dlp</p>
      </header>

      <section className="panel">
        <label className="field-label" htmlFor="url">
          Ссылка
        </label>
        <div className="url-row">
          <input
            id="url"
            type="url"
            value={url}
            disabled={locked}
            placeholder="https://www.youtube.com/watch?v=… или плейлист"
            onChange={(e) => {
              setUrl(e.currentTarget.value);
              setMedia(null);
              setInspectedUrl("");
              setSelected({});
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void onDownload();
              }
            }}
          />
        </div>

        <div className="actions">
          <button
            type="button"
            className="primary"
            disabled={
              locked ||
              !url.trim() ||
              (media?.isPlaylist === true && selectedEntries.length === 0)
            }
            onClick={() => void onDownload()}
          >
            {primaryLabel}
          </button>
          <button
            type="button"
            className="secondary"
            disabled={locked}
            onClick={() => void onPasteAndDownload()}
          >
            Вставить и скачать
          </button>
        </div>

        <label className="field-label" htmlFor="output-dir">
          Папка сохранения
        </label>
        <div className="path-row">
          <input
            id="output-dir"
            type="text"
            value={outputDir}
            disabled={locked}
            placeholder="C:\Users\…\Downloads"
            onChange={(e) => setOutputDir(e.currentTarget.value)}
          />
          <button
            type="button"
            className="secondary"
            disabled={locked}
            onClick={() => void onPickFolder()}
          >
            Обзор…
          </button>
        </div>

        <fieldset className="modes" disabled={locked}>
          <legend>Режим</legend>
          <div className="mode-grid">
            {MODES.map((item) => (
              <label
                key={item.id}
                className={`mode ${mode === item.id ? "active" : ""}`}
              >
                <input
                  type="radio"
                  name="mode"
                  value={item.id}
                  checked={mode === item.id}
                  onChange={() => selectMode(item.id)}
                />
                <span className="mode-title">{item.title}</span>
                <span className="mode-hint">{item.hint}</span>
              </label>
            ))}
          </div>
        </fieldset>
      </section>

      {media ? (
        <section className="panel media">
          <div className="media-head">
            <div>
              <p className="media-kind">
                {media.isPlaylist ? "Плейлист" : "Видео"}
              </p>
              <h2>{media.title}</h2>
              <p className="media-meta">
                {media.isPlaylist ? (
                  <>
                    Видео: {media.count}
                    {" · "}
                    Длительность: {formatDuration(media.totalDuration)}
                    {selectedEntries.length !== media.count ? (
                      <>
                        {" · "}
                        Выбрано: {selectedEntries.length}
                        {" · "}
                        {formatDuration(selectedDuration)}
                      </>
                    ) : null}
                  </>
                ) : (
                  <>Длительность: {formatDuration(media.duration)}</>
                )}
              </p>
            </div>
            {media.isPlaylist ? (
              <div className="media-actions">
                <button
                  type="button"
                  className="secondary tiny"
                  disabled={locked}
                  onClick={() => setAllSelected(true)}
                >
                  Выбрать все
                </button>
                <button
                  type="button"
                  className="secondary tiny"
                  disabled={locked}
                  onClick={() => setAllSelected(false)}
                >
                  Снять все
                </button>
              </div>
            ) : null}
          </div>

          {media.isPlaylist ? (
            <ul className="entry-list">
              {media.entries.map((entry) => (
                <li key={entry.id}>
                  <label className="entry">
                    <input
                      type="checkbox"
                      checked={!!selected[entry.id]}
                      disabled={locked}
                      onChange={() => toggleEntry(entry.id)}
                    />
                    <span className="entry-index">{entry.index}.</span>
                    <span className="entry-title">{entry.title}</span>
                    <span className="entry-duration">
                      {formatDuration(entry.duration)}
                    </span>
                  </label>
                </li>
              ))}
            </ul>
          ) : null}
        </section>
      ) : null}

      <section className={`status ${progress.status}`}>
        <div className="status-top">
          {locked ? <span className="spinner" aria-hidden /> : null}
          <strong>
            {progress.status === "done"
              ? "Готово"
              : progress.status === "error"
                ? "Ошибка"
                : inspecting
                  ? "Анализ ссылки"
                  : busy
                    ? "Идёт работа"
                    : "Ожидание"}
          </strong>
          {typeof percent === "number" ? (
            <span className="percent">{Math.round(percent)}%</span>
          ) : null}
        </div>

        {showBar ? (
          <div
            className="bar"
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={typeof percent === "number" ? Math.round(percent) : 0}
          >
            <div
              className={`bar-fill ${busy && percent == null ? "indeterminate" : ""}`}
              style={
                typeof percent === "number"
                  ? { width: `${Math.min(100, Math.max(0, percent))}%` }
                  : undefined
              }
            />
          </div>
        ) : null}

        <pre className="log">{progress.message}</pre>
      </section>

      {toast ? (
        <div className={`toast ${toast.type}`} role="status">
          {toast.text}
        </div>
      ) : null}
    </main>
  );
}

export default App;
