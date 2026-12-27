import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import type { AppConfig, AppLanguage, AudioDevice, EqApoActionResult, HeadphoneAction, OutputEq, OutputEqMigration } from "../types/audio";
import { getDeviceDisplayName, t, tr } from "../lib/i18n";
import { canDisableOrphanCorrection, canonicalRenderId, endpointValue, eqOutputIdentityHint, eqTargetReadiness, offlineEqBypass, selectedApoStatus, type OutputEqController } from "../lib/outputEq";
import { ParametricEqPanel } from "./ParametricEqPanel";
import { headphoneErrorText } from "./HeadphoneCorrectionPanel";

const emptyMigration = (): OutputEqMigration => ({ copy_manual: [], activate_corrections: [] });
const button = "px-2.5 py-1.5 rounded border border-studio-border bg-studio-strip text-studio-text hover:border-studio-accent disabled:opacity-40 disabled:cursor-not-allowed";
const primary = button + " border-studio-accent bg-studio-accent/15";

interface Props {
  language: AppLanguage;
  config: AppConfig;
  activeProfileId: string | null;
  outputs: AudioDevice[];
  defaultOutputId: string | null;
  selectedOutputId: string | null;
  setSelectedOutputId: (id: string) => void;
  aliases: Record<string, string>;
  controller: OutputEqController;
  otherPending: boolean;
  onInstallEqApo: () => Promise<EqApoActionResult>;
  onOpenEqApoConfigurator: () => Promise<EqApoActionResult>;
  legacyPanel: ReactNode;
}

/** One pinned editing endpoint. OS default changes and per-app routing never change this selection. */
export function OutputEqWorkspace({
  language, config, activeProfileId, outputs, defaultOutputId, selectedOutputId, setSelectedOutputId,
  aliases, controller, otherPending, onInstallEqApo, onOpenEqApoConfigurator, legacyPanel,
}: Props) {
  const scope = config.eq_scope ?? "legacy_global";
  const status = controller.status;
  const profile = config.profiles.find((item) => item.id === activeProfileId) ?? null;
  const pending = controller.pending || otherPending;
  const defaultId = canonicalRenderId(defaultOutputId);
  const outputIds = new Set<string>();
  const live = new Map<string, AudioDevice>();
  for (const output of outputs) {
    const id = canonicalRenderId(output.id);
    if (id) { outputIds.add(id); live.set(id, output); }
  }
  for (const key of [...Object.keys(status?.outputs ?? {}), ...Object.keys(profile?.output_eq ?? {}),
    ...Object.keys(config.headphone_eq ?? {}), ...(config.output_eq_corrections ?? [])]) {
    const id = canonicalRenderId(key);
    if (id) outputIds.add(id);
  }
  if (selectedOutputId) outputIds.add(selectedOutputId);
  const [epoch, setEpoch] = useState(0);
  const [draftKey, setDraftKey] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [review, setReview] = useState<number | null>(null);
  const [copies, setCopies] = useState<string[]>([]);
  const [corrections, setCorrections] = useState<string[]>([]);
  const [ackInclude, setAckInclude] = useState(false);
  const [ackScope, setAckScope] = useState(false);
  const activeKey = (activeProfileId ?? "") + "|" + (selectedOutputId ?? "");
  const dirty = draftKey === activeKey;

  useEffect(() => {
    if (scope === "per_output" && selectedOutputId === null && defaultId && live.has(defaultId)) {
      setSelectedOutputId(defaultId);
    }
    // Never auto-select another endpoint after the initial default selection.
  }, [scope, selectedOutputId, defaultId, live.has(defaultId ?? ""), setSelectedOutputId]);

  useEffect(() => {
    if (draftKey !== null && draftKey !== activeKey) {
      setDraftKey(null);
      setNotice(tr(language, "Profile changed; the previous draft was not applied.", "Профиль изменился; черновик предыдущего профиля не применён."));
    }
  }, [draftKey, activeKey, language]);

  const setDirty = useCallback((next: boolean) => {
    setDraftKey((old) => next ? activeKey : old === activeKey ? null : old);
  }, [activeKey]);

  const nameOf = (id: string) => {
    const connected = live.get(id);
    return connected ? getDeviceDisplayName(connected, aliases) :
      endpointValue(status?.outputs, id)?.name || tr(language, "Saved output", "Сохранённый выход") + " " + id.slice(-9, -1);
  };
  const displayName = (id: string) => {
    const name = nameOf(id);
    const hint = eqOutputIdentityHint(id, [...outputIds].filter((other) => nameOf(other) === name));
    return name + (hint ? " · " + hint : "") +
      (id === defaultId ? " · " + tr(language, "Default", "Основной") : "") +
      (!live.has(id) ? " · " + tr(language, "Disconnected", "Отключён") : "");
  };
  const eligible = (id: string) => {
    const row = endpointValue(status?.outputs, id);
    return live.has(id) && row?.available === true && row.apo_attached === true && !row.pending && !row.error;
  };
  const canCopy = (id: string) => Boolean(profile?.eq_bands?.length && eligible(id) && !endpointValue(profile.output_eq, id));
  const canActivate = (id: string) => Boolean(eligible(id) && endpointValue(config.headphone_eq, id) &&
    !(config.output_eq_corrections ?? []).some((value) => canonicalRenderId(value) === id));
  const toggle = (id: string, set: (updater: (old: string[]) => string[]) => void) =>
    set((old) => old.includes(id) ? old.filter((value) => value !== id) : [...old, id]);

  const openReview = () => {
    if (!status || pending) return;
    setReview(status.revision);
    setCopies([]); setCorrections([]); setAckInclude(false); setAckScope(false); setError(null);
  };
  const migrationValid = !!status && !controller.error && review === status.revision && !pending && ackScope &&
    (!copies.length || (!profile?.eq_apo_preset || ackInclude)) &&
    copies.every(canCopy) && corrections.every(canActivate);

  const switchScope = async () => {
    if (!migrationValid || review === null || !status) return;
    const next = scope === "legacy_global" ? "per_output" : "legacy_global";
    const migration = next === "per_output" ? {
      copy_manual: copies.length && profile ? [{ profile_id: profile.id, output_ids: copies,
        without_legacy_preset: ackInclude }] : [],
      activate_corrections: corrections,
    } : emptyMigration();
    setError(null);
    try {
      const confirmed = await controller.setScope(next, migration, review);
      if (confirmed.error) setError(confirmed.error);
      setReview(null);
    } catch (err) {
      setError(headphoneErrorText(language, err));
    }
  };

  const currentId = selectedOutputId;
  const row = currentId && status ? endpointValue(status.outputs, currentId) : undefined;
  const saved = currentId ? endpointValue(profile?.output_eq, currentId) : undefined;
  const savedCorrection = currentId ? endpointValue(config.headphone_eq, currentId) : undefined;
  const extraBands = useMemo(() => saved?.bands.slice(6) ?? [], [saved?.bands]);
  const correctionEnabled = Boolean(row?.correction_enabled);
  const correction = useMemo(() => savedCorrection ? { ...savedCorrection, enabled: correctionEnabled } : null,
    [savedCorrection, correctionEnabled]);
  // Explicit editor's synthetic profile exposes only its selected device's saved bands.
  const scopedProfile = useMemo(() => profile ? {
    ...profile,
    eq_bands: saved?.bands,
    eq_auto_preamp: saved?.auto_preamp ?? true,
    eq_apo_preset: null,
  } : null, [profile, saved]);
  const editable = Boolean(currentId && profile && status && row && eligible(currentId) &&
    status.installed && status.writable && !status.error && !controller.error && !pending);
  const targetStatus = status && currentId ? selectedApoStatus(status, currentId) : null;
  const orphanedCorrection = canDisableOrphanCorrection(config, status, currentId);
  const disableOrphan = async () => {
    if (!orphanedCorrection || !status || !currentId || !profile || profile.id !== status.profile_id ||
        pending || dirty || controller.error) return;
    // Freeze the observed target, profile and revision for this explicit reset.
    const id = currentId;
    const profileId = profile.id;
    const revision = status.revision;
    setError(null);
    setNotice(null);
    try {
      const confirmed = await controller.setCorrection(profileId, id, { kind: "forget" }, revision);
      if (confirmed.scope !== "per_output" || confirmed.profile_id !== profileId) throw "eq_superseded:0";
      const returned = endpointValue(confirmed.outputs, id);
      if (returned && (canonicalRenderId(returned.device_id) !== id || returned.correction_enabled)) {
        throw "eq_superseded:0";
      }
      if (confirmed.error) setError(headphoneErrorText(language, confirmed.error));
      else setNotice(tr(language, "Unavailable correction deactivated for the selected output.", "Недоступная коррекция отключена для выбранного выхода."));
    } catch (err) {
      // The controller already rechecks on stale/failed writes; do not retry automatically.
      setError(headphoneErrorText(language, err));
    }
  };

  const bypass = offlineEqBypass(config, status, currentId);
  const disableOffline = async (kind: "manual" | "correction") => {
    if (!status || !currentId || !profile || profile.id !== status.profile_id ||
        pending || dirty || controller.error || (kind === "manual" ? !bypass.manual : !bypass.correction)) return;
    const id = currentId;
    const profileId = profile.id;
    const revision = status.revision;
    setError(null);
    setNotice(null);
    try {
      const confirmed = kind === "manual" && bypass.manual
        ? await controller.setManual(profileId, id, bypass.manual, revision)
        : await controller.setCorrection(profileId, id, { kind: "enable", enabled: false }, revision);
      if (confirmed.scope !== "per_output" || confirmed.profile_id !== profileId) throw "eq_superseded:0";
      const returned = endpointValue(confirmed.outputs, id);
      if (canonicalRenderId(returned?.device_id) !== id ||
          (kind === "manual" ? returned?.manual_enabled : returned?.correction_enabled) !== false) throw "eq_superseded:0";
      if (confirmed.error) setError(headphoneErrorText(language, confirmed.error));
      else setNotice(tr(language, "Disabled for this output only. Saved settings are retained.",
        "Отключено только для этого выхода. Сохранённые настройки не удалены."));
    } catch (err) {
      setError(headphoneErrorText(language, err));
    }
  };

  const refresh = async (resync = false) => {
    setError(null);
    try { await controller.refresh(resync); }
    catch (err) { setError(headphoneErrorText(language, err)); }
  };
  const validateReply = (reply: typeof status, id: string, profileId: string) => {
    if (!reply || reply.scope !== "per_output" || reply.profile_id !== profileId) throw "eq_superseded:0";
    return selectedApoStatus(reply, id);
  };

  const statusText = (() => {
    switch (eqTargetReadiness(status, currentId, currentId !== null && live.has(currentId))) {
      case "checking": return tr(language, "Checking EQ status", "Проверка EQ");
      case "choose": return tr(language, "Choose an output", "Выберите выход");
      case "offline": return tr(language, "Disconnected · saved settings retained", "Отключён · настройки сохранены");
      case "pending": return tr(language, "Waiting for device status", "Ожидаем статус устройства");
      case "error": return tr(language, "Could not verify EQ configuration", "Не удалось проверить конфигурацию EQ");
      case "missing": return tr(language, "Equalizer APO not installed", "Equalizer APO не установлен");
      case "readonly": return tr(language, "No write access to EQ configuration", "Нет доступа к записи конфигурации EQ");
      case "attachment": return tr(language, "Check the APO attachment for this output", "Проверьте привязку APO к этому выходу");
      case "off": return tr(language, "Saved · master EQ off", "Сохранено · общий EQ выключен");
      case "unverified": return tr(language, "EQ file not verified", "Файл EQ не подтверждён");
      case "written": return tr(language, "Filters written for this output", "Фильтры записаны для этого выхода");
      case "empty": return tr(language, "No active filters written for this output", "Для этого выхода нет записанных активных фильтров");
    }
  })();

  return <div className="fp-eq-workspace flex flex-col gap-2 min-w-0 text-xs">
    <section className="border rounded border-studio-border bg-studio-bg p-2.5 flex flex-col gap-2">
      <div className="flex items-center justify-between flex-wrap gap-2">
        <h3 className="font-semibold text-studio-text">{scope === "legacy_global"
          ? tr(language, "Global EQ (legacy)", "Общий EQ (прежний режим)")
          : tr(language, "Independent EQ by output", "Отдельный EQ для каждого выхода")}</h3>
        <button type="button" className={button} disabled={!status || pending || dirty || Boolean(controller.error)} onClick={openReview}>
          {scope === "legacy_global" ? tr(language, "Set up independent EQ", "Настроить EQ по выходам") :
            tr(language, "Return to legacy EQ", "Вернуться к общему EQ")}
        </button>
      </div>
      <p className="text-[11px] text-studio-muted break-words">{scope === "legacy_global"
        ? tr(language, "Existing manual EQ still affects all APO outputs. Change mode only if you want independent device settings.",
          "Прежний ручной EQ действует на все выходы с APO. Меняйте режим только для отдельных настроек устройств.")
        : tr(language, "Manual EQ follows the selected output and current profile. Headphone correction is device-wide. Selecting a device here does not route audio.",
          "Ручной EQ относится к выбранному выходу и текущему профилю. Коррекция наушников относится к устройству. Выбор здесь не меняет маршрутизацию.")}</p>
      {(!status || controller.error) && <div className="flex items-center gap-2 flex-wrap text-studio-warn">
        <span className="break-words">{controller.error ?? tr(language, "Checking independent EQ support", "Проверка отдельного EQ")}</span>
        <button type="button" className={button} disabled={pending} onClick={() => void refresh()}>{t(language, "eqRecheckBtn")}</button>
      </div>}
      {review !== null && <div className="rounded border border-studio-accent/50 bg-studio-strip p-2.5 flex flex-col gap-2">
        <h4 className="font-semibold">{scope === "legacy_global" ? tr(language, "Review migration", "Проверьте перенос EQ") : tr(language, "Restore legacy EQ", "Восстановить прежний EQ")}</h4>
        {scope === "legacy_global" ? <>
          <p className="text-studio-muted">{tr(language, "All legacy settings remain stored. Unselected outputs will not inherit global manual filters. Existing independent settings are kept.",
            "Прежние настройки останутся сохранены. Не выбранные выходы не получат общие ручные фильтры. Уже созданные отдельные настройки сохранятся.")}</p>
          <span className="font-medium">{tr(language, "Copy manual EQ of current profile", "Скопировать ручной EQ текущего профиля")}: {profile?.name ?? "—"}</span>
          {[...outputIds].filter((id) => canCopy(id)).map((id) => <label key={id} className="flex items-center gap-2 min-w-0">
            <input type="checkbox" checked={copies.includes(id)} onChange={() => toggle(id, setCopies)} className="accent-studio-accent shrink-0" />
            <span className="break-words min-w-0">{displayName(id)}</span>
          </label>)}
          {!profile?.eq_bands?.length && <span className="text-studio-muted">{tr(language, "No saved manual bands in this profile.", "В этом профиле нет сохранённых ручных полос.")}</span>}
          {profile?.eq_apo_preset && <label className="flex items-start gap-2 text-studio-warn">
            <input type="checkbox" checked={ackInclude} onChange={(e) => setAckInclude(e.target.checked)} className="accent-studio-accent mt-0.5 shrink-0" />
            {tr(language, "Copy only the manual bands; the old APO preset/Include does not migrate.", "Копировать только ручные полосы; прежний пресет/Include APO не переносится.")}
          </label>}
          <span className="font-medium">{tr(language, "Activate previously saved headphone corrections", "Включить ранее сохранённые коррекции наушников")}</span>
          {[...outputIds].filter(canActivate).map((id) => <label key={id} className="flex items-center gap-2 min-w-0">
            <input type="checkbox" checked={corrections.includes(id)} onChange={() => toggle(id, setCorrections)} className="accent-studio-accent shrink-0" />
            <span className="break-words min-w-0">{displayName(id)} · {endpointValue(config.headphone_eq, id)?.model}</span>
          </label>)}
          <p className="text-studio-muted">{tr(language, "Only connected, verified APO outputs can be selected. Other profiles and devices keep their stored legacy settings; configure their independent EQ later.",
            "Выбрать можно только подключённые выходы с подтверждённым APO. Другие профили и устройства сохранят прежние настройки; отдельный EQ можно настроить позднее.")}</p>
        </> : <p className="text-studio-muted">{tr(language, "The previous global manual filters and default-output correction will be restored. Your separate settings will remain saved.",
            "Будут восстановлены прежние общие фильтры и коррекция основного выхода. Отдельные настройки останутся сохранены.")}</p>}
        <label className="flex items-start gap-2">
          <input type="checkbox" checked={ackScope} onChange={(event) => setAckScope(event.target.checked)} className="accent-studio-accent mt-0.5 shrink-0" />
          {tr(language, "I understand which settings will apply after changing EQ mode.", "Понимаю, какие настройки будут действовать после смены режима EQ.")}
        </label>
        {review !== status?.revision && <p className="text-studio-warn">{tr(language, "EQ context changed. Review again before switching.", "Контекст EQ изменился. Проверьте перенос заново.")}</p>}
        <div className="flex flex-wrap gap-2">
          <button type="button" disabled={!migrationValid} onClick={() => void switchScope()} className={primary}>{tr(language, "Switch EQ mode", "Сменить режим EQ")}</button>
          <button type="button" disabled={pending} onClick={() => setReview(null)} className={button}>{tr(language, "Cancel", "Отмена")}</button>
          {review !== status?.revision && <button type="button" disabled={!status || pending} onClick={openReview} className={button}>{tr(language, "Review again", "Проверить заново")}</button>}
        </div>
      </div>}
      {error && <p role="alert" className="text-studio-warn break-words">{error}</p>}
      {notice && <p role="status" className="text-studio-muted break-words">{notice}</p>}
    </section>
    {scope === "legacy_global" ? legacyPanel : <>
      <section className="border border-studio-border rounded bg-studio-bg p-2.5 flex flex-col gap-2">
        <label className="flex flex-col gap-1 min-w-0 font-semibold">
          {tr(language, "EQ output", "Выход для EQ")}
          <select value={selectedOutputId ?? ""} disabled={pending || dirty}
            onChange={(event) => {
              if (!event.target.value || !outputIds.has(event.target.value)) return;
              setSelectedOutputId(event.target.value); setEpoch((value) => value + 1); setNotice(null); setError(null);
            }}
            className="w-full min-h-8 rounded px-2 py-1 bg-studio-strip border border-studio-border text-studio-text">
            {!selectedOutputId && <option value="">{tr(language, "Choose an output", "Выберите выход")}</option>}
            {[...outputIds].map((id) => <option key={id} value={id}>{displayName(id)}</option>)}
          </select>
        </label>
        {dirty && <span className="text-studio-warn text-[11px]">{tr(language, "Apply or discard the manual draft before choosing another output.", "Примените или сбросьте черновик ручного EQ перед выбором другого выхода.")}</span>}
        {currentId && <p className="text-studio-muted break-words" title={live.get(currentId)?.name ?? currentId}>{displayName(currentId)}</p>}
        <p role="status" className="font-medium break-words">{statusText}</p>
        {(status?.error || row?.error) && <p className="text-studio-warn break-words">{row?.error ?? status?.error}</p>}
        {(bypass.manual || bypass.correction) && (
          <div className="flex flex-col gap-1.5 rounded border border-studio-border p-2 text-[11px]">
            <p className="text-studio-muted">{tr(language,
              "This output is unavailable or not attached to APO. Disable its saved EQ before it reconnects; no other output changes.",
              "Выход недоступен или не подключён к APO. Его сохранённый EQ можно отключить до переподключения, не меняя другие выходы.")}</p>
            <div className="flex gap-2 flex-wrap">
              {bypass.manual && <button type="button" className={button}
                disabled={pending || dirty || Boolean(controller.error)} onClick={() => void disableOffline("manual")}>
                {tr(language, "Disable manual EQ for this output", "Отключить ручной EQ этого выхода")}
              </button>}
              {bypass.correction && <button type="button" className={button}
                disabled={pending || dirty || Boolean(controller.error)} onClick={() => void disableOffline("correction")}>
                {tr(language, "Disable correction for this output", "Отключить коррекцию этого выхода")}
              </button>}
            </div>
          </div>
        )}
        {orphanedCorrection && (
          <div className="flex flex-col gap-1.5 rounded border border-studio-warn/50 p-2 text-[11px]">
            <p className="text-studio-warn break-words">{tr(language,
              "The saved correction for this output is missing or ambiguous. You can deactivate only its retained activation, without changing other outputs or deleting saved presets.",
              "Сохранённая коррекция этого выхода недоступна или неоднозначна. Можно отключить только её активацию, не меняя другие выходы и не удаляя сохранённые пресеты.")}</p>
            <button type="button" className={button + " self-start"} disabled={pending || dirty || !profile || Boolean(controller.error)}
              onClick={() => void disableOrphan()}>
              {tr(language, "Disable unavailable correction", "Отключить недоступную коррекцию")}
            </button>
          </div>
        )}
        <p className="text-[11px] text-studio-muted">{tr(language, "File verification checks configuration, not measured audible output.", "Проверка файла подтверждает конфигурацию, а не измеренный звук.")}</p>
      </section>
      {profile && currentId && scopedProfile ? <ParametricEqPanel
        key={activeKey + "|" + epoch}
        language={language}
        activeProfile={scopedProfile}
        eqApoEnabled={Boolean(config.eq_apo_enabled)}
        eqApoStatus={targetStatus}
        eqMutationPending={pending || !status}
        outputGeneration={epoch}
        deviceId={currentId}
        deviceName={displayName(currentId)}
        correction={correction}
        suggestion={null}
        explicitManual={{
          enabled: saved?.enabled ?? false,
          extraBands,
          revision: status?.revision ?? -1,
          editable,
          onDirtyChange: setDirty,
          onSave: async (value: OutputEq, expectedRevision: number) => validateReply(
            await controller.setManual(profile.id, currentId, value, expectedRevision), currentId, profile.id),
        }}
        onHeadphoneAction={async (id: string, action: HeadphoneAction) => {
          if (!status || !editable || id !== currentId || dirty) throw "correction_not_ready:0";
          return validateReply(await controller.setCorrection(profile.id, id, action, status.revision), id, profile.id);
        }}
        onSetEqApoEnabled={async (enabled: boolean) => {
          if (!status || pending || dirty) throw "eq_busy:0";
          return validateReply(await controller.setMaster(enabled, profile.id, status.revision), currentId, profile.id);
        }}
        onSaveProfileEqBands={async () => { throw "Independent EQ requires explicit target and revision"; }}
        onRefreshEqApo={async () => validateReply(await controller.refresh(true), currentId, profile.id)}
        onInstallEqApo={onInstallEqApo}
        onOpenEqApoConfigurator={onOpenEqApoConfigurator}
      /> : <p className="text-studio-muted">{tr(language, "Choose a profile and output to edit.", "Выберите профиль и выход для настройки.")}</p>}
    </>}
  </div>;
}
