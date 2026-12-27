import { useEffect, useRef, useState, type ChangeEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, Download, Headphones, Loader2, Search, Upload, X } from "lucide-react";
import type {
  AppLanguage,
  AutoEqOnlineSource,
  AutoEqOnlineSources,
  EqApoStatus,
  HeadphoneAction,
  HeadphoneCorrection,
  HeadphoneModel,
} from "../types/audio";
import { t, tr, type TranslationKey } from "../lib/i18n";
import opraLogo from "../assets/opra.png";

const MAX_IMPORT_BYTES = 64 * 1024;
const OPRA_URL = "https://github.com/opra-project/OPRA";
const LICENSE_URL = "https://creativecommons.org/licenses/by-sa/4.0/";
const AUTOEQ_URL = "https://autoeq.app/";

/** Preparation and readback use the same fail-closed predicates in both the panel and App. */
export function headphoneApplyReady(deviceId: string | null, status: EqApoStatus | null, eqEnabled: boolean): boolean {
  return Boolean(deviceId && status?.output_id === deviceId && eqEnabled &&
    status.installed && status.writable && !status.error && status.active_device_apo_enabled === true);
}

export function headphoneCompareReady(
  deviceId: string | null, status: EqApoStatus | null, eqEnabled: boolean, correctionEnabled: boolean,
): boolean {
  return headphoneApplyReady(deviceId, status, eqEnabled) && correctionEnabled &&
    (status?.before ? status.correction_written === false : status?.correction_written === true);
}

export function correctionWriteConfirmed(deviceId: string | null, status: EqApoStatus | null, eqEnabled: boolean): boolean {
  return headphoneApplyReady(deviceId, status, eqEnabled) && !status?.before && status?.correction_written === true;
}

const BUTTON =
  "px-2 py-1 rounded-sm border border-studio-border bg-studio-strip text-[11px] text-studio-muted hover:text-studio-text hover:border-studio-accent disabled:opacity-50 disabled:cursor-not-allowed";
const PRIMARY =
  "px-3 py-1.5 rounded-sm border border-studio-accent bg-studio-accent/20 text-xs font-semibold text-studio-text hover:bg-studio-accent/30 disabled:opacity-50 disabled:cursor-not-allowed";

/** Stable errors from the import parser and endpoint transaction; other failures keep their details. */
export function headphoneErrorText(language: AppLanguage, error: unknown): string {
  const raw = String(error);
  const scopeErrors: Record<string, [string, string]> = {
    eq_revision_changed: ["EQ changed since this action. Review the current settings and try again.", "EQ изменился после начала действия. Проверьте текущие настройки и повторите."],
    eq_profile_changed: ["The active profile changed. Review the new profile before editing.", "Активный профиль изменился. Проверьте новый профиль перед редактированием."],
    eq_profile_pending: ["Wait for the profile change to finish.", "Дождитесь завершения смены профиля."],
    output_unavailable: ["The selected output is disconnected or unavailable.", "Выбранный выход отключён или недоступен."],
    eq_output_attachment_unconfirmed: ["Confirm Equalizer APO for the selected output first.", "Сначала подтвердите подключение Equalizer APO для выбранного выхода."],
    eq_scope_changed: ["The EQ mode changed. Review the current mode.", "Режим EQ изменился. Проверьте текущий режим."],
    independent_eq_requires_device: ["Independent EQ edits require an explicit output.", "Для отдельного EQ необходимо явно выбрать выход."],
  };
  const errorKey = raw.split(":")[0];
  const scopeMessage = Object.prototype.hasOwnProperty.call(scopeErrors, errorKey) ? scopeErrors[errorKey] : undefined;
  if (scopeMessage) return tr(language, scopeMessage[0], scopeMessage[1]);
  const match = /(?:^|:\s*)([a-z_]+):(\d+)$/.exec(raw);
  if (!match) return raw;
  const messages: Record<string, [string, string]> = {
    too_large: ["File exceeds 64 KiB.", "Файл больше 64 КиБ."],
    no_filters: ["No enabled supported filters found.", "Нет включённых поддерживаемых фильтров."],
    syntax: ["Invalid filter or preamp syntax.", "Неверная запись фильтра или предусиления."],
    duplicate_preamp: ["Only one Preamp line is allowed.", "Допускается только одна строка Preamp."],
    unsupported_command: [
      "Only static ParametricEQ filters and Preamp are supported; other APO commands are not imported.",
      "Поддерживаются только статические фильтры ParametricEQ и Preamp; другие команды APO не импортируются.",
    ],
    unsupported_filter: ["Only PK, LSC and HSC filters are supported.", "Поддерживаются только PK, LSC и HSC."],
    invalid_number: ["Expected a finite decimal value.", "Ожидается конечное десятичное число."],
    frequency_range: ["Frequency must be 10–22,000 Hz.", "Частота должна быть от 10 до 22 000 Гц."],
    gain_range: ["Gain must be −24 to +24 dB.", "Усиление должно быть от −24 до +24 дБ."],
    q_range: ["Q must be 0.1–20.", "Добротность Q должна быть от 0,1 до 20."],
    preamp_range: [
      "Preamp or required headroom is out of the −48 to 0 dB range.",
      "Предусиление или необходимый запас выходят за пределы −48…0 дБ.",
    ],
    too_many_filters: ["At most 32 enabled filters are allowed.", "Допускается не более 32 включённых фильтров."],
    output_changed: [
      "The default output changed. Review the current device and try again.",
      "Основной выход изменился. Проверьте текущее устройство и повторите действие.",
    ],
    invalid_output: ["This Windows output cannot be targeted safely.", "Этот выход Windows нельзя безопасно выбрать."],
    correction_off: ["Enable the saved correction before comparing.", "Сначала включите сохранённую коррекцию."],
    invalid_correction: ["This correction is invalid.", "Эта коррекция недействительна."],
    eq_busy: ["Wait for the current EQ operation.", "Дождитесь завершения текущей операции EQ."],
    correction_not_ready: [
      "Enable EQ and verify installation, write access and APO attachment for the current output first.",
      "Сначала включите EQ и подтвердите установку, запись и подключение APO к текущему выходу.",
    ],
    eq_superseded: ["A newer EQ status arrived. Review the current state before retrying.", "Получен более новый статус EQ. Перед повтором проверьте текущее состояние."],
  };
  const entry = Object.prototype.hasOwnProperty.call(messages, match[1]) ? messages[match[1]] : undefined;
  if (!entry) return raw;
  const message = tr(language, entry[0], entry[1]);
  return match[2] === "0" ? message : t(language, "aeLine").replace("{n}", match[2]) + ": " + message;
}

interface Candidate {
  outputId: string | null;
  model: HeadphoneModel;
  index: number;
}

interface OnlinePreparation {
  query: string;
  exact: boolean;
  phase: "looking" | "options" | "downloading" | "empty" | "error";
  sources: AutoEqOnlineSource[];
  truncated: boolean;
  error?: string;
}

/** Do not search on empty or punctuation-only input; fuzzy matches are never selected automatically. */
export function canSearchAutoEqOnline(query: string): boolean {
  return (query.trim().match(/[\p{L}\p{N}]/gu) ?? []).length >= 2;
}

export function canAutoDownloadAutoEq(exact: boolean, response: AutoEqOnlineSources): boolean {
  return exact && !response.truncated && response.sources.length === 1;
}

export function onlineAutoEqErrorText(language: AppLanguage, error: unknown): string {
  const raw = String(error).replace(/^Error:\s*/, "");
  const [code, ...details] = raw.split(":");
  const messages: Record<string, TranslationKey> = {
    online_query: "aeOnlineQueryError",
    online_index_unavailable: "aeOnlineIndexUnavailable",
    online_index_invalid: "aeOnlineIndexInvalid",
    online_source_expired: "aeOnlineSourceExpired",
    online_busy: "aeOnlineBusy",
    online_preset_unavailable: "aeOnlinePresetUnavailable",
    online_preset_too_large: "aeOnlinePresetTooLarge",
    online_preset_invalid: "aeOnlinePresetInvalid",
  };
  const key = Object.prototype.hasOwnProperty.call(messages, code) ? messages[code] : "aeOnlineRequestFailed";
  const detail = details.join(":").trim();
  // Only surface translated static parser codes; never print an unknown IPC error, remote body or URL.
  const translated = key === "aeOnlinePresetInvalid" && /^[a-z_]+:\d+$/.test(detail)
    ? headphoneErrorText(language, detail) : "";
  const parserDetail = translated === detail ? "" : translated;
  return t(language, key) + (parserDetail ? " " + parserDetail : "");
}

function isOnlineCorrection(correction: HeadphoneCorrection): boolean {
  return correction.source.startsWith("AutoEq · ");
}

export interface HeadphoneCorrectionPanelProps {
  language: AppLanguage;
  independent?: boolean;
  readOnly?: boolean;
  deviceId: string | null;
  deviceName: string | null;
  correction: HeadphoneCorrection | null;
  suggestion: HeadphoneModel | null;
  status: EqApoStatus | null;
  eqApoEnabled: boolean;
  /** True while an EQ mutation is in flight, or the parent has not reconciled this endpoint. */
  mutationPending: boolean;
  onAction: (deviceId: string, action: HeadphoneAction) => Promise<EqApoStatus>;
  /** A local selection only; no audio/settings side effect. Keep this callback stable. */
  onPreviewChange: (preview: HeadphoneCorrection | null) => void;
}

export function HeadphoneCorrectionPanel({
  language,
  independent = false,
  readOnly = false,
  deviceId,
  deviceName,
  correction,
  suggestion,
  status,
  eqApoEnabled,
  mutationPending,
  onAction,
  onPreviewChange,
}: HeadphoneCorrectionPanelProps) {
  const [query, setQuery] = useState("");
  const [browsing, setBrowsing] = useState(false);
  const [results, setResults] = useState<HeadphoneModel[]>([]);
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [candidate, setCandidate] = useState<Candidate | null>(null);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [online, setOnline] = useState<OnlinePreparation | null>(null);
  const onlineContextRef = useRef<OnlinePreparation | null>(null);
  const updateOnline = (next: OnlinePreparation | null) => {
    onlineContextRef.current = next;
    setOnline(next);
  };
  const [actionError, setActionError] = useState<string | null>(null);
  const [localBusy, setLocalBusy] = useState(false);
  const fileInput = useRef<HTMLInputElement | null>(null);
  const searchToken = useRef(0);
  const importToken = useRef(0);
  const onlineToken = useRef(0);
  const onlinePendingRef = useRef(false);
  const selectionToken = useRef(0);
  const mounted = useRef(true);
  const busyRef = useRef(false);
  const outputRef = useRef(deviceId);
  outputRef.current = deviceId;

  // Never reuse a candidate belonging to the former default output.
  const selected = candidate?.outputId === deviceId ? candidate : null;
  const preview = selected?.model.presets[selected.index] ?? null;
  const onlinePending = online?.phase === "looking" || online?.phase === "downloading";
  const statusMatchesOutput = Boolean(deviceId) && status?.output_id === deviceId;
  const currentStatus = statusMatchesOutput ? status : null;
  const busy = localBusy || mutationPending;
  const canAct = statusMatchesOutput && !busy && !readOnly;
  const applyBlocked = readOnly ? tr(language, "Selected output not ready for changes", "Выбранный выход пока недоступен для изменений") : !deviceId ? t(language, "aeNoOutput") :
    !currentStatus ? t(language, "aeChecking") :
    !currentStatus.installed ? t(language, "eqErrNotInstalled") :
    currentStatus.error ? t(language, "eqErrWrite") + ": " + currentStatus.error :
    !currentStatus.writable ? t(language, "eqErrReadOnly") :
    !eqApoEnabled ? t(language, "eqErrDisabled") :
    currentStatus.active_device_apo_enabled == null ? t(language, "aeUnknown") :
    currentStatus.active_device_apo_enabled === false ? t(language, "eqWarnDevice") : null;
  const canApply = canAct && headphoneApplyReady(deviceId, currentStatus, eqApoEnabled);
  const compareReady = canApply && headphoneCompareReady(deviceId, currentStatus, eqApoEnabled, Boolean(correction?.enabled));

  useEffect(() => {
    importToken.current++;
    onlineToken.current++;
    onlinePendingRef.current = false;
    selectionToken.current++;
    setCandidate(null);
    updateOnline(null);
    setImporting(false);
    setImportError(null);
    setActionError(null);
  }, [deviceId]);

  useEffect(() => {
    onPreviewChange(preview);
  }, [preview, onPreviewChange]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      // The parent keys the card on the endpoint generation. An old A→B→A action
      // cannot clear the new card or selection after unmount.
      mounted.current = false;
      searchToken.current++;
      importToken.current++;
      onlineToken.current++;
      onlinePendingRef.current = false;
      selectionToken.current++;
      onPreviewChange(null);
    };
  }, [onPreviewChange]);

  useEffect(() => {
    const token = ++searchToken.current;
    if (!browsing) {
      setSearching(false);
      return;
    }
    setSearching(true);
    setSearchError(null);
    setResults([]);
    const timeout = window.setTimeout(async () => {
      try {
        const models = await invoke<HeadphoneModel[]>("autoeq_search", { query });
        if (searchToken.current === token) setResults(models);
      } catch (error) {
        if (searchToken.current === token) setSearchError(String(error));
      } finally {
        if (searchToken.current === token) setSearching(false);
      }
    }, 170);
    return () => {
      window.clearTimeout(timeout);
      if (searchToken.current === token) searchToken.current++;
    };
  }, [query, browsing]);

  const cancelOnline = () => {
    // Tauri may finish its bounded HTTP request after cancellation. A canceled or
    // superseded response can never become this endpoint's preview.
    onlineToken.current++;
    onlinePendingRef.current = false;
    updateOnline(null);
  };

  const currentOnline = (token: number, output: string | null) =>
    mounted.current && onlineToken.current === token && outputRef.current === output;

  const downloadOnline = async (
    context: OnlinePreparation, source: AutoEqOnlineSource, token: number, output: string,
  ) => {
    if (!currentOnline(token, output)) return;
    selectionToken.current++;
    if (!context.exact) setCandidate(null);
    setImportError(null);
    setActionError(null);
    updateOnline({ ...context, phase: "downloading", error: undefined });
    try {
      const prepared = await invoke<HeadphoneCorrection>("autoeq_fetch_preset", { sourceId: source.source_id });
      if (!currentOnline(token, output)) return;
      if (prepared.model !== source.model || !isOnlineCorrection(prepared)) throw "online_preset_invalid";
      // Like manual import, this only prepares an in-memory preview. The existing
      // explicit Apply transaction is the sole path to writing correction settings.
      setCandidate({ outputId: output, model: { name: prepared.model, presets: [prepared] }, index: 0 });
      updateOnline(null);
      setBrowsing(false);
    } catch (error) {
      if (currentOnline(token, output)) updateOnline({ ...context, phase: "error", error: onlineAutoEqErrorText(language, error) });
    }
  };

  const lookupOnline = async (name: string, exact: boolean) => {
    if (!deviceId || importing || onlinePendingRef.current || !canSearchAutoEqOnline(name)) return;
    const token = ++onlineToken.current;
    const output = deviceId;
    onlinePendingRef.current = true;
    selectionToken.current++;
    const pending: OnlinePreparation = { query: name, exact, phase: "looking", sources: [], truncated: false };
    // A new fuzzy model search must not keep an unrelated, unapplied preview visible.
    // Saved/applied correction is separate and is never changed by online search.
    if (!exact) setCandidate(null);
    updateOnline(pending);
    setImportError(null);
    setActionError(null);
    try {
      const response = await invoke<AutoEqOnlineSources>("autoeq_online_sources", { query: name, exact });
      if (!currentOnline(token, output)) return;
      if (exact && response.sources.some((source) => source.model.trim().toLowerCase() !== name.trim().toLowerCase())) {
        throw "online_index_invalid";
      }
      const context: OnlinePreparation = { ...pending, ...response, phase: response.sources.length ? "options" : "empty" };
      // Only a unique, complete, exact model lookup can be installed with a single
      // click. Fuzzy online search always asks the person to choose a variant.
      if (canAutoDownloadAutoEq(exact, response)) await downloadOnline(context, response.sources[0], token, output);
      else updateOnline(context);
    } catch (error) {
      if (currentOnline(token, output)) updateOnline({ ...pending, phase: "error", error: onlineAutoEqErrorText(language, error) });
    } finally {
      if (currentOnline(token, output)) onlinePendingRef.current = false;
    }
  };

  const chooseOnlineSource = async (context: OnlinePreparation, source: AutoEqOnlineSource) => {
    if (!deviceId || importing || onlinePendingRef.current || onlineContextRef.current !== context ||
        !context.sources.some((item) => item.source_id === source.source_id)) return;
    const token = ++onlineToken.current;
    const output = deviceId;
    onlinePendingRef.current = true;
    try {
      await downloadOnline(context, source, token, output);
    } finally {
      if (currentOnline(token, output)) onlinePendingRef.current = false;
    }
  };

  const chooseModel = (model: HeadphoneModel) => {
    cancelOnline();
    importToken.current++;
    selectionToken.current++;
    setImporting(false);
    setImportError(null);
    setActionError(null);
    setCandidate({ outputId: deviceId, model, index: 0 });
    setBrowsing(false);
  };

  const clearPreview = () => {
    cancelOnline();
    importToken.current++;
    selectionToken.current++;
    setCandidate(null);
    setImporting(false);
    setImportError(null);
  };

  const handleFile = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    cancelOnline();
    const token = ++importToken.current;
    selectionToken.current++;
    const expectedOutput = deviceId;
    const current = () => mounted.current && importToken.current === token && outputRef.current === expectedOutput;
    setCandidate(null);
    setImportError(null);
    setActionError(null);
    setImporting(true);
    try {
      if (!/\.txt$/i.test(file.name)) {
        throw new Error(tr(language, "Choose a .txt file.", "Выберите файл .txt."));
      }
      if (file.size > MAX_IMPORT_BYTES) throw "too_large:0";
      let text: string;
      try {
        text = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
      } catch {
        throw new Error(t(language, "aeReadError"));
      }
      if (!current()) return;
      // Only chosen text and its display name cross IPC. Never pass a path or process an Include.
      const imported = await invoke<HeadphoneCorrection>("import_parametric_eq_file", { text, name: file.name });
      if (!current()) return;
      setCandidate({
        outputId: expectedOutput,
        model: { name: imported.model, presets: [imported] },
        index: 0,
      });
      setBrowsing(false);
    } catch (error) {
      if (current()) setImportError(headphoneErrorText(language, error instanceof Error ? error.message : error));
    } finally {
      if (current()) setImporting(false);
    }
  };

  const runAction = async (action: HeadphoneAction) => {
    if (!deviceId || !canAct || busyRef.current || outputRef.current !== deviceId) return;
    if ((action.kind === "apply" || action.kind === "compare" ||
        (action.kind === "enable" && action.enabled)) && !canApply) return;
    if (action.kind === "apply" && (importing || onlinePendingRef.current)) return;
    const expectedOutput = deviceId;
    const expectedSelection = selectionToken.current;
    const stillCurrent = () => mounted.current && outputRef.current === expectedOutput;
    busyRef.current = true;
    setLocalBusy(true);
    setActionError(null);
    try {
      const confirmed = await onAction(expectedOutput, action);
      if (!stillCurrent()) return;
      if (confirmed.output_id !== expectedOutput) throw "output_changed:0";
      if (action.kind === "apply") {
        if (correctionWriteConfirmed(expectedOutput, confirmed, eqApoEnabled)) {
          if (selectionToken.current === expectedSelection) clearPreview();
        } else if (!confirmed.error) {
          setActionError(t(language, "aeNotWritten"));
        }
      } else if (action.kind === "compare" &&
          (confirmed.before !== action.before || confirmed.correction_written !== !action.before)) {
        setActionError(t(language, "aeWriteUnverified"));
      }
      // Settings may persist even when APO cannot write. Status, not this response alone,
      // determines whether correction is audibly active; never show an optimistic success.
      if (confirmed.error) setActionError(confirmed.error);
    } catch (error) {
      if (stillCurrent()) setActionError(headphoneErrorText(language, error));
    } finally {
      busyRef.current = false;
      if (stillCurrent()) setLocalBusy(false);
    }
  };

  const openLink = async (url: string) => {
    try {
      await invoke("open_help_link", { url });
    } catch (error) {
      setActionError(String(error));
    }
  };

  const renderOnline = (context: OnlinePreparation) => (
    <div className="rounded border border-studio-border bg-studio-strip p-2 flex flex-col gap-1.5" aria-busy={onlinePending}>
      <div className="flex items-center justify-between flex-wrap gap-1.5">
        <p className="text-[11px] text-studio-muted break-words min-w-0 flex-1" role="status">
          {context.phase === "looking" ? t(language, "aeOnlineLooking") :
            context.phase === "downloading" ? t(language, "aeOnlineDownloading") :
            context.phase === "empty" ? t(language, "aeOnlineEmpty") :
            context.phase === "options" || context.sources.length ? t(language, "aeOnlineVariants") : ""}
        </p>
        {onlinePending && <Loader2 className="w-3.5 h-3.5 animate-spin text-studio-accent shrink-0" aria-hidden="true" />}
        {!onlinePending && (
          <button type="button" className={BUTTON} disabled={!deviceId || importing}
            onClick={() => void lookupOnline(context.query, context.exact)}>{t(language, "aeOnlineRetry")}</button>
        )}
        <button type="button" className={BUTTON} onClick={cancelOnline}>{t(language, "aeOnlineCancel")}</button>
      </div>
      {context.error && <p role="alert" className="text-[11px] text-studio-warn break-words">{context.error}</p>}
      {context.truncated && <p className="text-[11px] text-studio-warn">{t(language, "aeOnlineTruncated")}</p>}
      {context.sources.length > 0 && (
        <ul className="max-h-44 overflow-y-auto divide-y divide-studio-border rounded border border-studio-border bg-studio-bg">
          {context.sources.map((source) => (
            <li key={source.source_id} className="flex flex-wrap gap-1.5 items-center justify-between px-2 py-1.5">
              <div className="min-w-0 flex-1">
                <div className="font-semibold text-studio-text break-words">{source.model}</div>
                <div className="text-[10px] text-studio-muted break-words">{source.source}
                  {source.recommended && <span className="ml-1.5 text-studio-accent">· {t(language, "aeOnlineRecommended")}</span>}
                </div>
              </div>
              <button type="button" className={BUTTON + " inline-flex items-center gap-1"} disabled={!deviceId || importing || onlinePending}
                aria-label={t(language, "aeInstallFile") + ": " + source.model + " · " + source.source}
                onClick={() => void chooseOnlineSource(context, source)}>
                <Download className="w-3.5 h-3.5" aria-hidden="true" />{t(language, "aeInstallFile")}
              </button>
            </li>
          ))}
        </ul>
      )}
      <p className="text-[10px] text-studio-muted break-words">{t(language, "aeOnlineRights")}</p>
    </div>
  );

  const savedNotice = !correction
    ? null
    : !currentStatus
      ? tr(language, "Checking the current output…", "Проверка текущего выхода…")
      : !currentStatus.installed
        ? tr(language, "Saved · Equalizer APO unavailable", "Сохранено · Equalizer APO недоступен")
        : currentStatus.error
          ? t(language, "aeWriteUnverified")
          : !currentStatus.writable
            ? t(language, "aeReadOnly")
        : (!eqApoEnabled || !correction.enabled) && currentStatus.correction_written
          ? tr(language, "Saved as disabled, but a correction is still written. Recheck Equalizer APO.", "Отключение сохранено, но коррекция ещё записана. Проверьте Equalizer APO.")
          : !correction.enabled
            ? tr(language, "Saved · correction disabled", "Сохранено · коррекция отключена")
            : !eqApoEnabled
              ? tr(language, "Saved · overall EQ is off", "Сохранено · общий EQ выключен")
              : currentStatus.active_device_apo_enabled == null
                ? t(language, "aeUnknown")
                : currentStatus.active_device_apo_enabled === false
                  ? t(language, "eqWarnDevice")
                  : currentStatus.before && currentStatus.correction_written === false
                    ? t(language, "aeBeforeTip")
                    : currentStatus.correction_written && !currentStatus.before
                      ? tr(language, "Correction written for this output", "Коррекция записана для этого выхода")
                      : t(language, "aeNotWritten");

  const savedActive = Boolean(correction?.enabled && correctionWriteConfirmed(deviceId, currentStatus, eqApoEnabled));

  return (
    <section className="fp-correction rounded border border-studio-border bg-studio-strip/50 p-2.5 flex flex-col gap-2 text-xs">
      <div className="fp-correction-head flex items-start justify-between gap-2 flex-wrap">
        <div className="min-w-0 flex-1">
          <h3 className="flex items-center gap-1.5 font-semibold text-studio-text">
            <Headphones className="w-4 h-4 text-studio-accent shrink-0" aria-hidden="true" />
            {t(language, "aeTitle")}
          </h3>
          <div className="mt-1 text-[11px] text-studio-muted break-words">
            {deviceName || t(language, "aeNoOutput")}
          </div>
          <p className="text-[10px] text-studio-dim mt-0.5">{independent ? tr(language, "Correction is saved for this device across profiles. Manual EQ is stored separately per output and profile.", "Коррекция хранится для этого устройства во всех профилях. Ручной EQ хранится отдельно для выхода и профиля.") : t(language, "aeOnlyHere")}</p>
        </div>
        <div className="fp-opra flex gap-2 items-center flex-wrap">
          <button type="button" className="rounded bg-white px-1 py-0.5" onClick={() => void openLink(OPRA_URL)}
            aria-label={tr(language, "Open OPRA project website", "Открыть сайт проекта OPRA")}>
            <img src={opraLogo} alt="OPRA by Roon" className="h-[18px] w-auto max-w-[108px] object-contain" />
          </button>
          <div className="text-[10px] text-studio-muted">
            <div>{t(language, "aeSource")}</div>
            <button type="button" className="underline hover:text-studio-accent" onClick={() => void openLink(OPRA_URL)}>OPRA</button>
            {" · "}
            <button type="button" className="underline hover:text-studio-accent" onClick={() => void openLink(LICENSE_URL)}>CC BY-SA 4.0</button>
          </div>
        </div>
      </div>

      <div className="flex flex-wrap gap-2 items-end">
        <label className="flex flex-col gap-1 min-w-[180px] flex-1 text-[11px] text-studio-muted">
          {t(language, "aeSearch")}
          <span className="relative block">
            <Search className="absolute left-2 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-studio-muted pointer-events-none" aria-hidden="true" />
            <input
              type="search" value={query} maxLength={100} spellCheck={false}
              onFocus={() => setBrowsing(true)}
              onChange={(event) => {
                searchToken.current++;
                cancelOnline();
                setResults([]);
                setQuery(event.target.value);
                setBrowsing(true);
              }}
              onKeyDown={(event) => {
                if (event.key === "Escape") {
                  if (online && !online.exact) cancelOnline();
                  setBrowsing(false);
                }
              }}
              placeholder={t(language, "aeSearch")}
              className="w-full bg-studio-bg border border-studio-border focus:border-studio-accent outline-none rounded-sm pl-7 pr-2 py-1.5 text-xs text-studio-text"
            />
          </span>
        </label>
        <button type="button" onClick={() => {
          if (browsing && online && !online.exact) cancelOnline();
          setBrowsing(!browsing);
        }} aria-expanded={browsing} className={BUTTON}>
          {browsing ? tr(language, "Hide results", "Скрыть результаты") : tr(language, "Browse models", "Список моделей")}
        </button>
        <button type="button" className={BUTTON + " inline-flex items-center gap-1.5"}
          disabled={importing} onClick={() => fileInput.current?.click()} title={t(language, "aeImportTip")}>
          {importing ? <Loader2 className="w-3.5 h-3.5 animate-spin" aria-hidden="true" /> : <Upload className="w-3.5 h-3.5" aria-hidden="true" />}
          {t(language, "aeImport")}
        </button>
        <input ref={fileInput} type="file" accept=".txt,text/plain" className="hidden"
          aria-label={t(language, "aeImport")} onChange={(event) => void handleFile(event)} />
        <button type="button" className="underline text-[11px] text-studio-muted hover:text-studio-accent py-1"
          onClick={() => void openLink(AUTOEQ_URL)}>{t(language, "aeGetFile")}</button>
      </div>
      <p className="text-[10px] text-studio-dim">{t(language, "aeImportTip")}</p>
      {applyBlocked && <p className="text-[11px] text-studio-warn break-words" role="status">{applyBlocked}</p>}

      {browsing && (
        <div className="rounded border border-studio-border bg-studio-bg max-h-36 overflow-y-auto" aria-busy={searching}>
          {searching ? (
            <p className="p-2 text-[11px] text-studio-muted" role="status">{tr(language, "Searching…", "Поиск…")}</p>
          ) : searchError ? (
            <p className="p-2 text-[11px] text-studio-warn break-words" role="alert">{searchError}</p>
          ) : results.length === 0 ? (
            <p className="p-2 text-[11px] text-studio-muted" role="status">{t(language, "aeNoResults")}</p>
          ) : (
            <ul className="divide-y divide-studio-border">
              {results.map((model) => (
                <li key={model.name}>
                  <button type="button" onClick={() => chooseModel(model)}
                    className="flex gap-2 items-center justify-between w-full text-left px-2 py-1.5 hover:bg-studio-active">
                    <span className="text-studio-text min-w-0 break-words">{model.name}</span>
                    <span className="text-[10px] text-studio-muted shrink-0">
                      {model.presets.length ? model.presets.length + " " + tr(language, "presets", "пресетов") : t(language, "aeImportOnly")}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {browsing && canSearchAutoEqOnline(query) && (
        <button type="button" className={BUTTON + " self-start inline-flex items-center gap-1.5"}
          disabled={!deviceId || importing || onlinePending || searching}
          onClick={() => void lookupOnline(query.trim(), false)}>
          <Search className="w-3.5 h-3.5" aria-hidden="true" />{t(language, "aeOnlineSearch")}
        </button>
      )}
      {online && !online.exact && renderOnline(online)}

      {suggestion && !correction && (
        <div className="rounded border border-studio-accent/50 bg-studio-accent/10 p-2 flex items-center justify-between gap-2 flex-wrap">
          <span className="min-w-0 text-[11px] text-studio-text break-words">
            {t(language, "aeSuggestion")}: {suggestion.name}
          </span>
          <div className="flex gap-1.5 flex-wrap">
            <button type="button" className={BUTTON} onClick={() => chooseModel(suggestion)}>
              {tr(language, "Preview", "Предпросмотр")}
            </button>
            <button type="button" className={BUTTON} disabled={!canAct}
              onClick={() => void runAction({ kind: "dismiss" })}>{t(language, "aeDismiss")}</button>
          </div>
        </div>
      )}

      {selected && (
        <div className="flex flex-col gap-1.5 rounded border border-studio-accent/40 bg-studio-bg p-2">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <h4 className="font-semibold text-studio-text break-words">{selected.model.name}</h4>
              <p className="text-[10px] text-studio-muted">{t(language, "aePreviewOnly")}</p>
            </div>
            <button type="button" className={BUTTON} onClick={clearPreview}
              aria-label={tr(language, "Close preview", "Закрыть предпросмотр")}>
              <X className="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          </div>
          {selected.model.presets.length === 0 ? (
            <>
              <p className="text-[11px] text-studio-warn">{t(language, "aeNoPreset")}</p>
              {online && online.exact && online.query === selected.model.name ? renderOnline(online) : (
                <>
                  <button type="button" className={PRIMARY + " self-start inline-flex items-center gap-1.5"}
                    disabled={!deviceId || importing || onlinePending || !canSearchAutoEqOnline(selected.model.name)}
                    onClick={() => void lookupOnline(selected.model.name, true)}>
                    <Download className="w-3.5 h-3.5" aria-hidden="true" />{t(language, "aeInstallFile")}
                  </button>
                  <p className="text-[10px] text-studio-muted break-words">{t(language, "aeOnlineRights")}</p>
                </>
              )}
            </>
          ) : preview && (
            <>
              <label className="min-w-0 flex flex-col gap-1 text-[11px] text-studio-muted">
                {t(language, "aePickPreset")}
                <select value={selected.index}
                  onChange={(event) => {
                    selectionToken.current++;
                    setCandidate({ ...selected, index: Number(event.target.value) });
                  }}
                  className="w-full rounded-sm bg-studio-strip border border-studio-border text-studio-text px-2 py-1">
                  {selected.model.presets.map((preset, index) => (
                    <option key={index} value={index}>{preset.source} · {preset.bands.length} {t(language, "aeFilters").toLowerCase()}</option>
                  ))}
                </select>
              </label>
              <div className="flex items-center justify-between gap-2 flex-wrap">
                <div className="min-w-0 text-[11px] text-studio-muted break-words">
                  {preview.source} · {t(language, "aeFilters")}: {preview.bands.length} · Preamp: {preview.preamp_db.toFixed(2)} dB
                </div>
                <button type="button" className={PRIMARY} disabled={!canApply || importing || onlinePending}
                  onClick={() => void runAction({ kind: "apply", correction: preview })}>
                  {busy ? tr(language, "Working…", "Выполняется…") : t(language, "aeApply")}
                </button>
              </div>
              {isOnlineCorrection(preview) && (
                <div className="text-[10px] text-studio-muted break-words">
                  <p role="status">{t(language, "aeOnlinePreview")}</p>
                  <p>{t(language, "aeOnlineRights")}</p>
                  <button type="button" className="underline hover:text-studio-accent" onClick={() => void openLink(AUTOEQ_URL)}>AutoEq</button>
                </div>
              )}
            </>
          )}
        </div>
      )}

      {correction && (
        <div className="rounded border border-studio-border bg-studio-bg p-2 flex flex-col gap-1.5">
          <div className="flex gap-2 items-start justify-between flex-wrap">
            <div className="min-w-0 flex-1">
              <h4 className="text-studio-text font-semibold break-words">{correction.model}</h4>
              <p className="text-[10px] text-studio-muted break-words">
                {correction.source} · {correction.bands.length} {t(language, "aeFilters").toLowerCase()}
              </p>
              {isOnlineCorrection(correction) && <p className="text-[10px] text-studio-muted break-words">
                {t(language, "aeOnlineRights")}{" "}
                <button type="button" className="underline hover:text-studio-accent" onClick={() => void openLink(AUTOEQ_URL)}>AutoEq</button>
              </p>}
              <p className={"text-[11px] mt-1 break-words " + (savedActive && !busy ? "text-studio-green" : "text-studio-muted")}
                role="status">
                {busy ? tr(language, "Updating correction…", "Обновление коррекции…") : savedNotice}
              </p>
            </div>
            <div className="flex flex-wrap gap-1 items-center">
              <button type="button" className={BUTTON} disabled={!canAct || (!correction.enabled && !canApply)}
                onClick={() => void runAction({ kind: "enable", enabled: !correction.enabled })}>
                {correction.enabled ? t(language, "aeDisable") : t(language, "aeEnable")}
              </button>
              {!independent && <button type="button" className={BUTTON} disabled={!canAct}
                onClick={() => void runAction({ kind: "forget" })}>
                {tr(language, "Forget", "Удалить коррекцию")}
              </button>}
            </div>
          </div>
          <div className="flex items-center gap-2 flex-wrap">
            <div className="inline-flex p-0.5 rounded border border-studio-border bg-studio-strip">
              {[true, false].map((before) => {
                const pressed = compareReady && currentStatus?.before === before;
                return (
                  <button type="button" key={String(before)}
                    className={"px-3 py-1 text-xs font-semibold rounded-sm border transition-colors disabled:opacity-50 " +
                      (pressed ? "border-studio-accent bg-studio-accent/20 text-studio-text" : "border-transparent text-studio-muted hover:text-studio-text")}
                    aria-pressed={pressed} disabled={!compareReady || pressed}
                    title={t(language, before ? "aeBeforeTip" : "aeAfterTip")}
                    onClick={() => void runAction({ kind: "compare", before })}>
                    {t(language, before ? "aeBefore" : "aeAfter")}
                  </button>
                );
              })}
            </div>
            <span className="text-[10px] text-studio-muted">
              {tr(language, "Compare with manual EQ unchanged.", "Сравнение без изменения ручного EQ.")}
            </span>
          </div>
        </div>
      )}

      {(importError || actionError) && (
        <div role="alert" className="flex gap-1.5 items-start text-[11px] border border-studio-warn/50 bg-studio-warn/10 text-studio-warn p-1.5 rounded-sm">
          <AlertTriangle className="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
          <span className="min-w-0 break-words">{importError || actionError}</span>
        </div>
      )}
    </section>
  );
}
