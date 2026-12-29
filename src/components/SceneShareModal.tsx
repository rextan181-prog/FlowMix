import { installDialogFocus } from "../lib/appearance";
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, Copy, FileDown, FolderOpen, Share2, X } from "lucide-react";
import type { AppLanguage } from "../types/audio";
import { t } from "../lib/i18n";
import { decodeSceneText, encodeSceneCode, previewScene, type ScenePreview } from "../lib/sceneCode";

export type SceneShareTab = "share" | "import";

interface SceneShareModalProps {
  open: boolean;
  language: AppLanguage;
  initialTab: SceneShareTab;
  /** Text to import right away (a .flowmix file opened from Explorer). */
  initialImportText: string | null;
  activeSceneName: string | null;
  onExport: () => Promise<string>;
  onImport: (sceneJson: string) => Promise<void>;
  onClose: () => void;
}

function fileNameFor(name: string): string {
  const safe = name.replace(/[\\/:*?"<>|]+/g, " ").trim() || "scene";
  return `${safe}.flowmix`;
}

export function SceneShareModal(props: SceneShareModalProps) {
  // A new dialog session must decode even byte-identical incoming files.
  // Unmounting on close also retires the previous session's async work.
  if (!props.open) return null;
  return <SceneShareDialog key={JSON.stringify([props.initialTab, props.initialImportText])} {...props} />;
}

function SceneShareDialog({
  open,
  language,
  initialTab,
  initialImportText,
  activeSceneName,
  onExport,
  onImport,
  onClose,
}: SceneShareModalProps) {
  const [tab, setTab] = useState<SceneShareTab>(initialTab);
  const [code, setCode] = useState<string | null>(null);
  const [shareError, setShareError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [savedPath, setSavedPath] = useState<string | null>(null);
  const [importText, setImportText] = useState(initialImportText ?? "");
  const [decoded, setPreview] = useState<{ text: string; json: string; info: ScenePreview } | null>(null);
  const preview = decoded?.text === importText.trim() ? decoded : null;
  const [importError, setImportError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);

  const fileRequest = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      fileRequest.current++;
    };
  }, []);

  // The code for the active scene, made fresh each time the dialog opens.
  useEffect(() => {
    if (!open || !activeSceneName) {
      setCode(null);
      return;
    }
    let alive = true;
    setShareError(null);
    setSavedPath(null);
    onExport()
      .then(encodeSceneCode)
      .then((c) => alive && setCode(c))
      .catch((err) => alive && setShareError(String(err)));
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, activeSceneName]);

  // Re-read the pasted text as the user types.
  useEffect(() => {
    const text = importText.trim();
    if (!text) {
      setPreview(null);
      setImportError(null);
      return;
    }
    let alive = true;
    setPreview(null);
    setImportError(null);
    decodeSceneText(text)
      .then((json) => {
        const info = previewScene(json);
        if (alive) {
          setPreview({ text, json, info });
          setImportError(null);
        }
      })
      .catch((err: unknown) => {
        if (alive) {
          setPreview(null);
          const tooLarge = err instanceof Error && err.message.includes("too large");
          setImportError(t(language, tooLarge ? "importTooLarge" : "importBadCode"));
        }
      });
    return () => {
      alive = false;
    };
  }, [importText, language]);

  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (!open || !dialogRef.current) return;
    return installDialogFocus(dialogRef.current, () => closeRef.current());
  }, [open]);

  if (!open) return null;

  const copyCode = async () => {
    if (!code) return;
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch (err) {
      setShareError(String(err));
    }
  };

  const saveFile = async () => {
    if (!code || !activeSceneName) return;
    const body = `FlowMix scene: ${activeSceneName}\r\n${code}\r\n`;
    setShareError(null);
    setSavedPath(null);
    try {
      // WebView2 blocks <a download>, so the native "Save as" dialog writes the file.
      const path = await invoke<string | null>("save_text_file", {
        suggestedName: fileNameFor(activeSceneName),
        contents: body,
        kind: "flowmix",
      });
      if (path) setSavedPath(path);
    } catch (err) {
      setShareError(String(err));
    }
  };

  const doImport = async () => {
    if (!preview) return;
    setBusy(true);
    try {
      await onImport(preview.json);
      if (mounted.current) onClose();
    } catch (err) {
      if (mounted.current) setImportError(String(err));
    } finally {
      if (mounted.current) setBusy(false);
    }
  };

  const tabBtn = (id: SceneShareTab, label: string) => (
    <button
      type="button"
      onClick={() => setTab(id)}
      className={`px-3 py-1.5 text-xs font-semibold border-b-2 ${
        tab === id
          ? "border-studio-accent text-studio-text"
          : "border-transparent text-studio-muted hover:text-studio-text"
      }`}
    >
      {label}
    </button>
  );

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-studio-scrim/60 p-4" onClick={onClose}>
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={t(language, "shareTitle")}
        className="w-full max-w-[520px] max-h-full overflow-y-auto bg-studio-strip border border-studio-border rounded-lg shadow-2xl flex flex-col"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between px-4 pt-3">
          <div className="flex items-center gap-2">
            <Share2 className="w-4 h-4 text-studio-accent" />
            <span className="text-sm font-semibold text-studio-text">{t(language, "shareTitle")}</span>
          </div>
          <button type="button" onClick={onClose} className="p-1 text-studio-muted hover:text-studio-text" aria-label={language === "ru" ? "Закрыть" : "Close"}>
            <X className="w-4 h-4" />
          </button>
        </div>
        <div className="flex gap-1 px-4 border-b border-studio-border mt-2">
          {tabBtn("share", t(language, "shareTabShare"))}
          {tabBtn("import", t(language, "shareTabImport"))}
        </div>

        {tab === "share" ? (
          <div className="p-4 flex flex-col gap-3 text-xs">
            {!activeSceneName ? (
              <p className="text-studio-muted">{t(language, "shareNoScene")}</p>
            ) : (
              <>
                <p className="text-studio-muted break-words">
                  {t(language, "shareIntro")} <span className="text-studio-text font-semibold">{activeSceneName}</span>
                </p>
                <textarea
                  readOnly
                  value={code ?? "…"}
                  onFocus={(e) => e.currentTarget.select()}
                  rows={4}
                  className="w-full resize-none bg-studio-bg border border-studio-border rounded p-2 mono-num text-[11px] text-studio-text break-all"
                />
                <div className="flex flex-wrap gap-2">
                  <button
                    type="button"
                    disabled={!code}
                    onClick={() => void copyCode()}
                    className="flex items-center gap-1.5 px-3 py-1.5 rounded bg-studio-accent text-on-accent font-semibold disabled:opacity-50"
                  >
                    {copied ? <Check className="w-3.5 h-3.5" /> : <Copy className="w-3.5 h-3.5" />}
                    {copied ? t(language, "shareCopied") : t(language, "shareCopy")}
                  </button>
                  <button
                    type="button"
                    disabled={!code}
                    onClick={() => void saveFile()}
                    className="flex items-center gap-1.5 px-3 py-1.5 rounded border border-studio-border text-studio-text hover:border-studio-accent disabled:opacity-50"
                  >
                    <FileDown className="w-3.5 h-3.5" />
                    {t(language, "shareSaveFile")}
                  </button>
                </div>
                {shareError && <p className="text-studio-danger break-words">{shareError}</p>}
                {savedPath && (
                  <p className="text-studio-green break-all">
                    {t(language, "shareSaved")} {savedPath}
                  </p>
                )}
                <div className="rounded border border-studio-border/70 bg-studio-bg/60 p-2 text-[11px] leading-relaxed">
                  <div className="text-studio-text">{t(language, "shareIncluded")}</div>
                  <div className="text-studio-dim">{t(language, "shareExcluded")}</div>
                </div>
              </>
            )}
          </div>
        ) : (
          <div className="p-4 flex flex-col gap-3 text-xs">
            <p className="text-studio-muted">{t(language, "importIntro")}</p>
            <textarea
              value={importText}
              onChange={(e) => {
                fileRequest.current++;
                setImportText(e.target.value);
              }}
              placeholder="FMX1-…"
              rows={4}
              className="w-full resize-none bg-studio-bg border border-studio-border rounded p-2 mono-num text-[11px] text-studio-text break-all focus:border-studio-accent outline-none"
            />
            <div>
              <button
                type="button"
                onClick={() => fileRef.current?.click()}
                className="flex items-center gap-1.5 px-3 py-1.5 rounded border border-studio-border text-studio-text hover:border-studio-accent"
              >
                <FolderOpen className="w-3.5 h-3.5" />
                {t(language, "importOpenFile")}
              </button>
              <input
                ref={fileRef}
                type="file"
                accept=".flowmix,.json,application/json,text/plain"
                className="hidden"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  e.target.value = "";
                  if (!file) return;
                  const request = ++fileRequest.current;
                  if (file.size > 256 * 1024) {
                    setImportError(t(language, "importTooLarge"));
                    return;
                  }
                  void file.text().then((text) => {
                    if (mounted.current && fileRequest.current === request) setImportText(text);
                  }).catch(() => {
                    if (mounted.current && fileRequest.current === request) {
                      setImportError(t(language, "importBadCode"));
                    }
                  });
                }}
              />
            </div>

            {preview && (
              <div className="rounded border border-studio-green/40 bg-studio-green/5 p-2.5 flex flex-col gap-1">
                <div className="text-sm font-semibold text-studio-text break-words">{preview.info.name}</div>
                <div className="text-[11px] text-studio-muted break-words">
                  {preview.info.apps.length > 0
                    ? `${t(language, "importApps")}: ${preview.info.apps.slice(0, 8).join(", ")}${
                        preview.info.apps.length > 8 ? ` +${preview.info.apps.length - 8}` : ""
                      }`
                    : t(language, "importNoApps")}
                </div>
                <div className="text-[11px] text-studio-muted">
                  {t(language, "importBands")}: {preview.info.eqBands > 0 ? preview.info.eqBands : "—"}
                  {" · "}
                  Auto-Ducking: {preview.info.ducking ? t(language, "importOn") : t(language, "importOff")}
                </div>
              </div>
            )}
            {importError && <p className="text-studio-danger break-words">{importError}</p>}

            <div className="flex justify-end">
              <button
                type="button"
                disabled={!preview || busy}
                onClick={() => void doImport()}
                className="px-3 py-1.5 rounded bg-studio-green text-studio-bg font-semibold disabled:opacity-40"
              >
                {t(language, "importApply")}
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
