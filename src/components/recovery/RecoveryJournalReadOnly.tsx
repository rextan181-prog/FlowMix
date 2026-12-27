import { useEffect, useRef, useState } from "react";
import { ReviewActionFlow, reviewContexts, contextKey, type RecoveryActionApi, type ActionState, type Outcome, type ReviewAction } from "./recoveryActionFlow";
import { buildReadOnlyRecoveryView, formatValue, type Language, type ReviewCardModel } from "./recoveryReviewView";
const tr=(lang:Language,en:string,ru:string)=>lang==="ru"?ru:en;
const pageSize=50;

/** Read-only by default; exact one-shot actions require fresh native proof and a provided command adapter. No default selection. */
export function RecoveryJournalReadOnly({ raw, lang, freshness="ready", onRefresh, actions, proofExpiresAt=0, active=true }: {
  raw: unknown; lang: Language; freshness?: "ready"|"loading"|"stale";
  onRefresh: () => void; // caller supplies ONLY read-only refresh
  actions?: RecoveryActionApi; proofExpiresAt?:number; active?:boolean;
}) {
  const [actionState,setActionState]=useState<ActionState>({kind:"idle"});
  const [now,setNow]=useState(()=>performance.now());
  const view=buildReadOnlyRecoveryView(raw,lang,proofExpiresAt>0&&now>=proofExpiresAt?"stale":freshness);
  const flow=useRef<ReviewActionFlow|null>(null);
  const contexts=reviewContexts(raw,freshness,!!actions&&active);
  useEffect(()=>{
    if(!actions)return;
    const machine=new ReviewActionFlow(actions,()=>performance.now(),state=>setActionState({...state}));
    flow.current=machine;setActionState({kind:"idle"});
    return()=>{machine.dispose();if(flow.current===machine)flow.current=null;};
  },[actions]);
  useEffect(()=>{flow.current?.setContexts(contexts,proofExpiresAt);},[raw,freshness,actions,active,proofExpiresAt]);
  useEffect(()=>{
    if(!actions||!active)return;
    setNow(performance.now());
    const timer=setInterval(()=>{setNow(performance.now());flow.current?.expire();},250);
    return()=>clearInterval(timer);
  },[actions,active]);
  const sync=()=>{const machine=flow.current;machine?.setContexts(contexts,proofExpiresAt);return machine;};
  const eligible=(id:string)=>contexts.find(c=>c.rowId===id);
  const actionFor=(id:string):ReviewAction|undefined=>eligible(id)?.action;
  const canPrepare=(id:string)=>{const context=eligible(id);return !!context&&now<proofExpiresAt&&!!flow.current?.canPrepare(context);};
  const onPrepare=(id:string)=>{const context=eligible(id);if(context)void sync()?.prepare(context);};
  const onConfirm=()=>{void sync()?.confirm();};
  const onCancel=()=>flow.current?.cancel();
  return <section aria-label={tr(lang,"Recovery journal","Журнал восстановления")} className="w-full min-w-0 flex flex-col gap-3">
    <div role={view.warning?"alert":"status"} className={`rounded border p-3 break-words ${view.warning?"border-studio-warn bg-studio-warn/10 text-studio-text":"border-studio-border bg-studio-strip text-studio-text"}`}>
      <div className="flex flex-wrap gap-2 items-start justify-between">
        <h2 className="font-semibold min-w-0 flex-1">{view.title}</h2>
        <button type="button" className="shrink-0 rounded border border-studio-control px-2 py-1 text-xs"
          disabled={freshness==="loading"||actionState.kind==="confirming"} onClick={onRefresh}>{tr(lang,"Refresh read-only","Обновить журнал")}</button>
      </div>
      <p className="text-xs mt-1">{view.description}</p>
      {actions&&contexts.length>0&&now>=proofExpiresAt&&<p className="text-xs mt-1">{tr(lang,"The sample expired. Refresh before reviewing a new setting.","Проверенные данные устарели. Обновите журнал перед новой проверкой.")}</p>}
      {view.archiveNote && <p className="text-xs mt-1">{view.archiveNote}</p>}
    </div>
    {actions&&<ActionReviewCard state={actionState} lang={lang} now={now} active={active} onConfirm={onConfirm} onCancel={onCancel} canConfirm={active&&freshness==="ready"&&actionState.kind==="proposal"&&contexts.some(c=>contextKey(c)===contextKey(actionState.proposal.context))&&now<actionState.proposal.expiresAt}/>}
    <ReviewRows key="exact" rows={view.rows.filter(r=>r.source==="v2_exact")} lang={lang} title={tr(lang,"Exact journal records","Точные записи журнала")} actionFor={actions?actionFor:undefined} canPrepare={actions?canPrepare:undefined} onPrepare={actions?onPrepare:undefined} />
    <ReviewRows key="legacy" rows={view.rows.filter(r=>r.source==="legacy_hint")} lang={lang} title={tr(lang,"Historical archive hints","Исторические подсказки архива")} />
    <p className="text-xs text-studio-muted break-words">{actions?tr(lang,"Only one exact setting can be reviewed and explicitly restored or marked reviewed without changing audio. Historical hints and unknown sessions remain read-only.","Можно проверить одну точную настройку и отдельно подтвердить восстановление или отметку о проверке без изменения звука. Исторические подсказки и неизвестные сессии доступны только для чтения."):tr(lang,"Read-only review. Restore actions are not enabled.","Проверка только для чтения. Восстановление отключено.")}</p>
  </section>;
}
function ReviewRows({ rows, lang, title, actionFor, canPrepare, onPrepare }: { rows: ReviewCardModel[]; lang:Language; title:string; actionFor?:(id:string)=>ReviewAction|undefined; canPrepare?:(id:string)=>boolean; onPrepare?:(id:string)=>void }) {
  const [page,setPage]=useState(0);const last=Math.max(0,Math.ceil(rows.length/pageSize)-1);const current=Math.min(page,last);
  if(!rows.length)return null;
  return <section className="min-w-0 flex flex-col gap-2">
    <h3 className="font-semibold text-sm">{title} ({rows.length})</h3>
    <ul className="flex flex-col gap-2 min-w-0">
      {rows.slice(current*pageSize,(current+1)*pageSize).map(row=><li key={row.id} className="border border-studio-border rounded p-2 min-w-0 bg-studio-strip text-studio-text break-words">
        <h4 className="font-semibold text-xs break-all">{row.title}</h4>
        <p className="text-xs">{row.field}</p>
        {row.source==="v2_exact" && <p className="text-xs mt-1"><span className="text-studio-muted">{row.current?tr(lang,"Current verified","Проверено сейчас"):tr(lang,"Current value","Текущее значение")}: </span>{row.current?.text??tr(lang,"Unknown","Неизвестно")}</p>}
        <p className="text-xs mt-1"><span className="text-studio-muted">{row.targetLabel}: </span>{row.target.text}</p>
        {row.target.details && <p className="text-[11px] text-studio-muted break-all">{row.target.details}</p>}
        {row.current?.details && <p className="text-[11px] text-studio-muted break-all">{row.current.details}</p>}
        <p className="mt-1 text-xs">{canPrepare?.(row.id)?tr(lang,"Exact current value was observed. Review before changing anything.","Текущее значение точной сессии проверено. Перед изменением нужна проверка."):row.note}</p>
        {canPrepare?.(row.id)&&<button type="button" className="mt-2 border border-studio-control rounded px-2 py-1 text-xs focus-visible:outline focus-visible:outline-2 focus-visible:outline-studio-accent" onClick={()=>onPrepare?.(row.id)}>{actionFor?.(row.id)==="acknowledge_current"?tr(lang,"Keep current and mark reviewed","Сохранить текущее и отметить проверенным"):tr(lang,"Review this exact setting","Проверить эту точную настройку")}</button>}
        {row.candidates.length>0&&<div className="mt-2 border-t border-studio-border pt-1"><p className="text-xs font-semibold">{tr(lang,"Current verified sessions (read-only)","Текущие проверенные сессии (только чтение)")}</p>
          <ul className="flex flex-col gap-1 mt-1">{row.candidates.slice(0,pageSize).map(c=><li key={c.id} className="text-xs break-all">{c.title}: {c.current.text}</li>)}</ul>
          {row.candidates.length>pageSize&&<p className="text-xs text-studio-muted">{tr(lang,`+${row.candidates.length-pageSize} more sessions; no selection is available.`,`Ещё сессий: ${row.candidates.length-pageSize}; выбор недоступен.`)}</p>}
        </div>}
      </li>)}
    </ul>
    {last>0&&<nav aria-label={title} className="flex flex-wrap items-center gap-2 text-xs">
      <button type="button" className="border border-studio-control rounded px-2 py-1" disabled={current===0} onClick={()=>setPage(current-1)}>{tr(lang,"Previous","Назад")}</button>
      <span>{current+1}/{last+1}</span>
      <button type="button" className="border border-studio-control rounded px-2 py-1" disabled={current===last} onClick={()=>setPage(current+1)}>{tr(lang,"Next","Далее")}</button>
    </nav>}
  </section>;
}
function outcomeText(outcome:Outcome,lang:Language):string {
  switch(outcome){
    case "confirmed":return tr(lang,"Recorded value restored and verified; the journal confirmed completion.","Записанное значение восстановлено и проверено; завершение подтверждено журналом.");
    case "already":return tr(lang,"The recorded value was already present. No new write was needed.","Записанное значение уже совпадало с текущим. Новое изменение не понадобилось.");
    case "acknowledged":return tr(lang,"Record marked reviewed. FlowMix made no audio write; the live value after acknowledgment is not verified.","Запись отмечена проверенной. FlowMix не изменял звук; текущее значение после отметки не перепроверено.");
    case "acknowledged_verified":return tr(lang,"Record marked reviewed. FlowMix made no audio write; the reviewed current value was verified again.","Запись отмечена проверенной. FlowMix не изменял звук; проверенное текущее значение подтверждено повторно.");
    case "superseded":return tr(lang,"The review was superseded by another change. No successful restoration is reported.","Проверка потеряла актуальность из-за другого изменения. Успешное восстановление не подтверждено.");
    case "expired":return tr(lang,"Confirmation expired. Refresh and review again if the record is still present.","Время подтверждения истекло. Обновите журнал и проверьте запись заново, если она осталась.");
    case "stale":return tr(lang,"The exact session or recorded values could not be revalidated. No confirmation was sent.","Точную сессию или записанные значения не удалось перепроверить. Подтверждение не отправлено.");
    case "failed":return tr(lang,"The request was not completed. No successful restoration is reported. Refresh the journal; do not retry blindly.","Запрос не завершён. Успешное восстановление не подтверждено. Обновите журнал; не повторяйте действие вслепую.");
    case "uncertain":return tr(lang,"The result is unknown or still pending. Do not retry. Refresh the journal to check the actual state.","Результат неизвестен или ещё обрабатывается. Не повторяйте действие. Обновите журнал для проверки фактического состояния.");
  }
}
function ActionReviewCard({state,lang,now,onConfirm,onCancel,canConfirm,active=true}:{state:ActionState;lang:Language;now:number;onConfirm:()=>void;onCancel:()=>void;canConfirm:boolean;active?:boolean}){
  const heading=useRef<HTMLHeadingElement>(null);
  useEffect(()=>{if(active&&state.kind!=="idle"){heading.current?.focus({preventScroll:true});heading.current?.scrollIntoView({block:"nearest"});}},[state.kind,active]);
  if(state.kind==="idle")return null;
  if(state.kind==="outcome")return <div role={state.outcome==="confirmed"||state.outcome==="already"||state.outcome==="acknowledged"||state.outcome==="acknowledged_verified"?"status":"alert"} className="border border-studio-border p-3 rounded break-words text-studio-text text-xs">
    <h3 tabIndex={-1} ref={heading} className="font-semibold">{tr(lang,"Recovery review result","Результат проверки восстановления")}</h3>
    <p>{state.context.label.application} · {state.context.label.endpoint} · {state.context.label.discriminator}</p>
    <p>{outcomeText(state.outcome,lang)}</p>
  </div>;
  const context=state.kind==="preparing"?state.context:state.proposal.context;
  const current=formatValue(context.current,lang),baseline=formatValue(context.baseline,lang);
  return <section aria-label={tr(lang,"Exact setting review","Проверка точной настройки")} onKeyDown={e=>{if(e.key==="Escape"&&!e.nativeEvent.isComposing&&state.kind!=="confirming"){e.preventDefault();e.stopPropagation();onCancel();}}} className="border border-studio-warn p-3 rounded min-w-0 break-words text-studio-text text-xs">
    <h3 tabIndex={-1} ref={heading} className="font-semibold">{tr(lang,"One exact audio setting","Одна точная настройка звука")}</h3>
    <p>{context.label.application} · {context.label.endpoint} · {context.label.discriminator}</p>
    <p>{context.field==="volume"?tr(lang,"Volume","Громкость"):tr(lang,"Mute","Состояние звука")}</p>
    <p>{tr(lang,"Current at review","Текущее при проверке")}: {current.text}</p>
    {current.details&&<p className="text-studio-muted">{current.details}</p>}
    <p>{context.action==="acknowledge_current"?tr(lang,"Recorded value (will not be applied)","Записанное значение (не будет применено)"):tr(lang,"Recorded target","Записанное целевое значение")}: {baseline.text}</p>
    {baseline.details&&<p className="text-studio-muted">{baseline.details}</p>}
    {state.kind==="preparing"&&<p role="status">{tr(lang,"Checking the exact session. No change has been requested yet.","Проверяется точная сессия. Изменение ещё не запрошено.")}</p>}
    {state.kind==="confirming"&&<p role="status">{context.action==="acknowledge_current"?tr(lang,"Waiting for durable journal acknowledgment without an audio write. Do not repeat.","Ожидается подтверждение записи журнала без изменения звука. Не повторяйте действие."):tr(lang,"Confirmation sent. Waiting for verified completion; do not repeat.","Подтверждение отправлено. Ожидается проверенный результат; не повторяйте действие.")}</p>}
    {state.kind==="proposal"&&<><p>{context.action==="acknowledge_current"?tr(lang,"Confirmation marks the record reviewed without applying the recorded value or making an audio write. The exact session and current value must still match.","Подтверждение отметит запись проверенной, не применяя записанное значение и не изменяя звук. Точная сессия и текущее значение должны по-прежнему совпадать."):tr(lang,"Confirmation changes this field only if the exact session and value still match.","Подтверждение изменит только эту настройку и только при совпадении точной сессии и значения.")}</p>
      <p>{tr(lang,"Time left to confirm","Время до истечения подтверждения")}: {Math.max(0,Math.ceil((state.proposal.expiresAt-now)/1000))}s</p>
      <button type="button" className="border border-studio-warn rounded px-2 py-1 mt-2 mr-2 disabled:opacity-50" disabled={!canConfirm} onClick={onConfirm}>{context.action==="acknowledge_current"?tr(lang,"Confirm: keep current and mark reviewed","Подтвердить: сохранить текущее и отметить проверенным"):tr(lang,"Confirm this one change","Подтвердить только это изменение")}</button></>}
    {state.kind!=="confirming"&&<button type="button" className="border border-studio-control rounded px-2 py-1 mt-2" onClick={onCancel}>{tr(lang,"Cancel without changing audio","Отмена без изменения звука")}</button>}
  </section>;
}
