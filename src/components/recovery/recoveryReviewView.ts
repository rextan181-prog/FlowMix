/** Standalone read-only Recovery Journal view model. This is intentionally not an
 * IPC adapter or restore implementation. Feature activation requires a verified
 * native adapter + durable worker and explicit one-shot review ticket. */
export type Language = "ru" | "en";
export type Field = "volume" | "mute";
export type NativeValue = { kind: "volume_bits"; value: number } | { kind: "mute"; value: boolean };
export type LegacyValue = { kind: "ui_volume_bits"; value: number } | { kind: "mute"; value: boolean };
export type Assessment = "terminal" | "unknown_or_absent" | "already_desired" | "different_live" | "user_confirmation_required";
export type Phase = "prepared" | "owned" | "restoring" | "user_restore_intent" | "blocked" | "superseded" | "resolved";
export interface SessionLabel { application: string; endpoint: string; discriminator: string }
interface ExactRow { source: "v2_exact"; row_id: string; label: SessionLabel; field: Field; phase: Phase; assessment: Assessment;
  exact_verified: boolean; current: NativeValue | null; baseline: NativeValue; terminal_committed: boolean }
interface Candidate { candidate_id: string; label: SessionLabel; current: NativeValue; exact_verified: true }
interface LegacyRow { source: "legacy_hint"; row_id: string; application: string; field: Field; historical: LegacyValue; candidates: Candidate[] }
export type RecoveryRow = ExactRow | LegacyRow;
export interface ReviewSnapshot {
  journal_revision: string | null;
  storage: "healthy" | "degraded_read_only" | "unavailable";
  observation: "ready" | "checking" | "unavailable";
  unresolved_count: number | null;
  rows: RecoveryRow[];
  archive?: { state: "preserved" | "unavailable" | "none"; source_count: number; legacy_hint_count: number; digest_prefix?: string };
  automation_paused?: boolean;
  unsupported_scope_count?:number;
}
export interface ValueText { text: string; details: string | null }
export interface ReviewCardModel {
  id: string; source: "v2_exact" | "legacy_hint"; title: string; field: string; current: ValueText | null;
  target: ValueText; targetLabel: string; note: string; canOfferReview: false;
  candidates: { id: string; title: string; current: ValueText }[];
}
export interface RecoveryViewModel {
  warning: boolean; title: string; description: string; count: number | null;
  archiveNote: string | null; rows: ReviewCardModel[]; healthy: boolean;
  /** Deliberately false in this initial read-only slice, irrespective of DTO. */
  restoreActionsEnabled: false;
}
const tr = (lang:Language, en:string, ru:string) => lang === "ru" ? ru : en;
const obj = (x:unknown): x is Record<string,unknown> => !!x && typeof x === "object" && !Array.isArray(x);
const text = (x:unknown, max=1024): x is string => typeof x === "string" && x.length > 0 && x.length <= max && !/[\x00-\x1f\x7f]/.test(x);
const count = (x:unknown): x is number => typeof x === "number" && Number.isSafeInteger(x) && x >= 0;
const u64 = (x:unknown): x is string => typeof x === "string" && /^(0|[1-9]\d{0,19})$/.test(x) && BigInt(x) <= 18446744073709551615n;
const oneOf = <T extends string>(x:unknown, choices:readonly T[]): x is T => typeof x === "string" && choices.includes(x as T);
const phases = ["prepared", "owned", "restoring", "user_restore_intent", "blocked", "superseded", "resolved"] as const;
const assessments = ["terminal", "unknown_or_absent", "already_desired", "different_live", "user_confirmation_required"] as const;
const fields = ["volume","mute"] as const;

/** Mirrors schema NativeValue validity, including canonical positive zero. No
 * formatting, approximate percentage or fabricated default is used as proof. */
export function canonicalScalar(bits:unknown): number | null {
  if (typeof bits !== "number" || !Number.isInteger(bits) || bits < 0 || bits > 0xffffffff) return null;
  const view = new DataView(new ArrayBuffer(4));
  view.setUint32(0, bits, false);
  const n = view.getFloat32(0, false);
  return Number.isFinite(n) && n >= 0 && n <= 1 && !Object.is(n,-0) ? n : null;
}
export function parseValue(x:unknown, field:Field, legacy=false): NativeValue | LegacyValue | null {
  if (!obj(x)) return null;
  if (field === "mute") return x.kind === "mute" && typeof x.value === "boolean" ? {kind:"mute",value:x.value} : null;
  const kind = legacy ? "ui_volume_bits" : "volume_bits";
  return x.kind === kind && canonicalScalar(x.value) !== null ? {kind,value:x.value as number} : null;
}
export function formatValue(x:NativeValue | LegacyValue | null, lang:Language): ValueText {
  if (!x) return {text:tr(lang,"Unknown","Неизвестно"),details:null};
  if (x.kind === "mute") return {text:x.value ? tr(lang,"Muted","Звук выключен") : tr(lang,"Sound enabled","Звук включён"),details:null};
  const n = canonicalScalar(x.value);
  if (n === null) return {text:tr(lang,"Unknown","Неизвестно"),details:null};
  const pct = (x.kind === "ui_volume_bits" ? n : Math.sqrt(n)) * 100;
  const number = new Intl.NumberFormat(lang === "ru" ? "ru-RU" : "en-US", {minimumFractionDigits:1,maximumFractionDigits:1}).format(pct);
  return {text:`${number}%`, details:x.kind === "ui_volume_bits" ? tr(lang,"Historical FlowMix percentage","Исторический процент FlowMix") :
    `${tr(lang,"Native linear scalar","Линейное значение Windows")}: ${n.toPrecision(9)}`};
}
function label(x:unknown): SessionLabel | null {
  return obj(x) && text(x.application) && text(x.endpoint) && text(x.discriminator,128) ?
    {application:x.application,endpoint:x.endpoint,discriminator:x.discriminator} : null;
}
function displayLabel(x:SessionLabel): string {return `${x.application} · ${x.endpoint} · ${x.discriminator}`;}
function parseRow(x:unknown): RecoveryRow | null {
  if (!obj(x) || !text(x.row_id,256) || !oneOf(x.field,fields)) return null;
  const field = x.field, row_id=x.row_id;
  if (x.source === "v2_exact") {
    const l=label(x.label),baseline=parseValue(x.baseline,field,false) as NativeValue|null;
    if (!l || !baseline || !oneOf(x.phase,phases) || !oneOf(x.assessment,assessments) || typeof x.exact_verified !== "boolean" || typeof x.terminal_committed !== "boolean") return null;
    const current=x.current===null ? null : parseValue(x.current,field,false) as NativeValue|null;
    // Contradictory/invalid observation cannot turn into a verified value.
    const proof=x.exact_verified && !!current && x.assessment!=="unknown_or_absent";
    return {source:"v2_exact",row_id,label:l,field,phase:x.phase,assessment:x.assessment,exact_verified:proof,current:proof?current:null,baseline,terminal_committed:x.terminal_committed && (x.phase==="resolved"||x.phase==="superseded")};
  }
  if (x.source === "legacy_hint") {
    const historical=parseValue(x.historical,field,true) as LegacyValue|null;
    if (!historical || !text(x.application) || !Array.isArray(x.candidates) || x.candidates.length>8192) return null;
    const candidates:Candidate[]=[]; const ids=new Set<string>();
    for (const raw of x.candidates) {
      if (!obj(raw) || !text(raw.candidate_id,256) || ids.has(raw.candidate_id)) return null;
      ids.add(raw.candidate_id);
      const l=label(raw.label), current=parseValue(raw.current,field,false) as NativeValue|null;
      // Do not list ambiguous candidates as verified choices. No default.
      if (l && current && raw.exact_verified===true) candidates.push({candidate_id:raw.candidate_id,label:l,current,exact_verified:true});
    }
    return {source:"legacy_hint",row_id,application:x.application,field,historical,candidates};
  }
  return null;
}
export function parseSnapshot(raw:unknown): ReviewSnapshot | null {
  if (!obj(raw) || !oneOf(raw.storage,["healthy","degraded_read_only","unavailable"] as const) ||
      !oneOf(raw.observation,["ready","checking","unavailable"] as const) ||
      !(raw.journal_revision===null || u64(raw.journal_revision)) ||
      !(raw.unresolved_count===null || count(raw.unresolved_count)) || !Array.isArray(raw.rows) || raw.rows.length>8192) return null;
  if (raw.storage === "healthy" && raw.journal_revision===null) return null;
  const rows:RecoveryRow[]=[]; const ids=new Set<string>();
  for(const item of raw.rows){const row=parseRow(item);if(!row||ids.has(row.row_id))return null;ids.add(row.row_id);rows.push(row);}
  // Partial-page counts can exceed rows, but a visible unresolved record cannot
  // coexist with a claim of zero unresolved entries. Don't clear the warning.
  const visibleUnresolved=rows.filter(row=>row.source==="v2_exact" && !row.terminal_committed).length;
  if(raw.unresolved_count!==null && raw.unresolved_count<visibleUnresolved)return null;
  let archive:ReviewSnapshot["archive"];
  if(raw.archive!==undefined){const a=raw.archive;if(!obj(a)||!oneOf(a.state,["preserved","unavailable","none"] as const)||!count(a.source_count)||!count(a.legacy_hint_count))return null;
    archive={state:a.state,source_count:a.source_count,legacy_hint_count:a.legacy_hint_count,...(text(a.digest_prefix,128)?{digest_prefix:a.digest_prefix}:{})};}
  return {journal_revision:raw.journal_revision,storage:raw.storage,observation:raw.observation,unresolved_count:raw.unresolved_count,rows,archive,automation_paused:raw.automation_paused===true,unsupported_scope_count:count(raw.unsupported_scope_count)?raw.unsupported_scope_count:0};
}
export function buildReadOnlyRecoveryView(raw:unknown, lang:Language, freshness:"ready"|"loading"|"stale"="ready"): RecoveryViewModel {
  const snap=parseSnapshot(raw);
  const verified=!!snap&&freshness==="ready"&&snap.observation==="ready"&&snap.storage!=="unavailable";
  const healthy=!!snap&&freshness==="ready"&&snap.storage==="healthy";
  const unknown=!snap||freshness!=="ready"||snap.storage==="unavailable"||snap.unresolved_count===null;
  const n=unknown?null:snap!.unresolved_count;
  let title:string,description:string;
  if(unknown){title=tr(lang,"Recovery journal status unavailable","Статус журнала восстановления недоступен");description=tr(lang,"The current state is unknown. Refresh for review; no automatic recovery is enabled here.","Текущее состояние неизвестно. Обновите журнал для проверки; автоматическое восстановление здесь не выполняется.");}
  else if(!healthy){title=tr(lang,"Recovery journal is read-only","Журнал восстановления доступен только для чтения");description=tr(lang,"The journal could not be fully verified. No changes are available.","Не удалось полностью проверить журнал. Изменения недоступны.");}
  else if(n!==null&&n>0){title=tr(lang,`Recovery journal: ${n} settings need review.`,`Журнал восстановления: требуется проверить ${n} настроек.`);description=verified?tr(lang,"Review the recorded values. No settings are changed automatically.","Сверьте записанные значения. Автоматически настройки не изменяются."):tr(lang,"Current audio values cannot be verified yet. Keep the records for review.","Текущие значения звука пока нельзя проверить. Записи остаются для проверки.");}
  else{title=tr(lang,"Recovery journal","Журнал восстановления");description=tr(lang,"No unresolved exact records reported.","Незавершённых точных записей не обнаружено.");}
  if(snap?.automation_paused===true&&freshness==="ready")description+=` ${tr(lang,"Some automatic audio adjustments are paused until verified.","Часть автоматических изменений звука приостановлена до подтверждения.")}`;
  if((snap?.unsupported_scope_count??0)>0&&freshness==="ready") description+=` ${tr(lang,`Unverified temporary targets: ${snap!.unsupported_scope_count}; FlowMix did not start new automatic writes for them.`,`Неподтверждённых временных целей: ${snap!.unsupported_scope_count}; FlowMix не начал для них новые автоматические изменения.`)}`;
  const archiveNote=freshness!=="ready"?null:snap?.archive?.state==="preserved"?tr(lang,`Historical archive preserved (${snap.archive.source_count} files, ${snap.archive.legacy_hint_count} hints).`,`Исторический архив сохранён (файлов: ${snap.archive.source_count}, подсказок: ${snap.archive.legacy_hint_count}).`):snap?.archive?.state==="unavailable"?tr(lang,"Historical archive could not be verified.","Не удалось проверить исторический архив."):null;
  const rows:ReviewCardModel[]=(snap?.rows??[]).map(row=>{
    const field=tr(lang,row.field==="volume"?"Volume":"Mute",row.field==="volume"?"Громкость":"Состояние звука");
    if(row.source==="legacy_hint")return {id:row.row_id,source:row.source,title:row.application,field,current:null,target:formatValue(row.historical,lang),targetLabel:tr(lang,"Historical hint","Историческая подсказка"),note:tr(lang,"This historical record does not identify a current session. No change is available in this read-only view.","Историческая запись не определяет текущую аудиосессию. Изменения в режиме чтения недоступны."),canOfferReview:false,candidates:verified?row.candidates.map(c=>({id:c.candidate_id,title:displayLabel(c.label),current:formatValue(c.current,lang)})):[]};
    const current=verified&&row.exact_verified&&row.current?formatValue(row.current,lang):null;
    let note:string;
    if(!current)note=tr(lang,"Exact current value is unavailable. No changes are available.","Точное текущее значение недоступно. Изменения невозможны.");
    else if(row.assessment==="already_desired")note=row.terminal_committed?tr(lang,"Current value already matches the recorded value.","Текущее значение уже совпадает с записанным."):tr(lang,"Current value matches, but journal completion is not confirmed.","Текущее значение совпадает, но завершение записи журнала не подтверждено.");
    else if(row.assessment==="different_live")note=tr(lang,"Current value differs from known journal values. It will not be overwritten.","Текущее значение отличается от известных значений журнала. Оно не будет перезаписано.");
    else if(row.assessment==="terminal"||row.terminal_committed)note=tr(lang,"Terminal journal record; this is not a new restoration.","Завершённая запись журнала; это не новое восстановление.");
    else note=tr(lang,"Review required. Restore actions are not enabled in this read-only view.","Требуется проверка. В режиме чтения восстановление не выполняется.");
    return {id:row.row_id,source:row.source,title:displayLabel(row.label),field,current,target:formatValue(row.baseline,lang),targetLabel:tr(lang,"Recorded value","Записанное значение"),note,canOfferReview:false,candidates:[]};
  });
  return {warning:unknown||!healthy||(n!==null&&n>0)||snap?.archive?.state==="unavailable"||snap?.automation_paused===true||(snap?.archive?.source_count??0)>0,title,description,count:n,archiveNote,rows,healthy,restoreActionsEnabled:false};
}
