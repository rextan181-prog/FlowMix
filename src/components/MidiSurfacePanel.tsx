import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { AppChannelGroup, AppLanguage } from "../types/audio";

type Port = { id: number; name: string };
type Status = { selected: boolean; phase: string; detail: string; indicators: Record<string,string> };
type Ports = { inputs: Port[]; outputs: Port[] };
type Info = { available: boolean; status?: Status; ports?: Ports | null };
const key=(p:Port)=>JSON.stringify([p.id,p.name]);

export function MidiSurfacePanel({language,groups,enabled,onExclusiveChange}:{
  language:AppLanguage;groups:AppChannelGroup[];enabled:boolean;onExclusiveChange:(v:boolean)=>void
}){
  const ru=language==="ru"; const t=(r:string,en:string)=>ru?r:en;
  const [available,setAvailable]=useState(false),[ports,setPorts]=useState<Ports>({inputs:[],outputs:[]});
  const [status,setStatus]=useState<Status>(),[err,setErr]=useState(""),[busy,setBusy]=useState(false);
  const [input,setInput]=useState(""),[output,setOutput]=useState(""),[preset,setPreset]=useState("desk");
  const [slots,setSlots]=useState<string[]>(["","","",""]);
  const generation=useRef(0),mounted=useRef(false),writing=useRef(false);
  const applyStatus=useCallback((s:Status)=>{setStatus(s);onExclusiveChange(s.selected);},[onExclusiveChange]);
  const refresh=useCallback(async(enumerate:boolean)=>{
    if(writing.current)return;
    const token=++generation.current;
    try{
      const data=await invoke<Info>("midi_surface_state",{enumerate});
      if(!mounted.current||token!==generation.current)return;
      setAvailable(data.available);if(data.status)applyStatus(data.status);if(data.ports)setPorts(data.ports);
      if(enumerate)setErr("");
    }catch(e){if(mounted.current&&token===generation.current)setErr(String(e));}
  },[applyStatus]);
  useEffect(()=>{
    mounted.current=true;void refresh(true);
    return ()=>{mounted.current=false;++generation.current;};
  },[refresh]);
  useEffect(()=>{
    if(!status?.selected)return;
    const timer=window.setInterval(()=>{void refresh(false);},800);return ()=>window.clearInterval(timer);
  },[status?.selected,refresh]);
  const configure=async(start:boolean)=>{
    if(writing.current)return;
    const i=ports.inputs.find(p=>key(p)===input),o=ports.outputs.find(p=>key(p)===output);
    if(start&&(!i||(output&&!o)))return;
    writing.current=true;++generation.current;setBusy(true);setErr("");
    try{
      const options=start?{input:i,output:o??null,template:preset,apps:preset==="strips"?slots.map(x=>x||null):[]}:null;
      const s=await invoke<Status>("midi_surface_configure",{options});
      if(mounted.current)applyStatus(s);
    }catch(e){if(mounted.current)setErr(String(e));}
    finally{writing.current=false;if(mounted.current)setBusy(false);}
  };
  if(!available)return null;
  const names:Record<string,string>=ru?{WaitingForState:"Нет данных",AwaitRelease:"Отпусти кнопку",ArmedButton:"Кнопка готова",PickUp:"Подведи ручку",Raise:"Поверни выше",Lower:"Поверни ниже",Tracking:"Подхвачено",Offline:"Нет устройства"}:{WaitingForState:"No state",AwaitRelease:"Release pad",ArmedButton:"Pad ready",PickUp:"Pick up level",Raise:"Turn up",Lower:"Turn down",Tracking:"Tracking",Offline:"Offline"};
  const portOptions=(list:Port[])=>list.map(p=><option key={key(p)} value={key(p)} disabled={list.filter(q=>q.name===p.name).length!==1}>{p.name}</option>);
  const hasInput=ports.inputs.some(p=>key(p)===input),hasOutput=!output||ports.outputs.some(p=>key(p)===output);
  const active=status?.selected??false;
  return <section aria-label="MIDI Surface" className="fp-surface space-y-2 bg-studio-strip border border-studio-border rounded p-3">
    <strong>MIDI Surface 2.5 · {t("эксперимент","experimental")}</strong>
    <p>{t("Только на этот запуск. После отключения контроллера выбери его снова. Пока поверхность включена, обычные привязки MIDI приостановлены.","Session only. Reselect after disconnect. Legacy MIDI bindings are paused while this surface is selected.")}</p>
    <fieldset disabled={busy||active} className="flex flex-wrap gap-2">
      <label>{t("Схема","Layout")} <select value={preset} onChange={e=>setPreset(e.target.value)}><option value="desk">Desk: Master + Mic</option><option value="strips">Strips: Master + Mic + 4 apps</option></select></label>
      <label>{t("MIDI-вход","MIDI input")} <select value={input} onChange={e=>setInput(e.target.value)}><option value="">{t("Выбрать вручную","Select manually")}</option>{portOptions(ports.inputs)}</select></label>
      <label>{t("Выход для индикации","Feedback output")} <select value={output} onChange={e=>setOutput(e.target.value)}><option value="">{t("Без обратной связи","No feedback")}</option>{portOptions(ports.outputs)}</select></label>
      {preset==="strips"&&slots.map((val,i)=><label key={i}>{t("Полоса","Strip")} {i+1} <select value={val} onChange={e=>setSlots(current=>current.map((x,j)=>i===j?e.target.value:x))}><option value="">{t("Не назначена","Unassigned")}</option>{groups.filter(g=>g.is_active&&!g.is_system_service&&!g.is_locked).map(g=><option key={g.group_id} value={g.app_key} disabled={slots.some((slot,n)=>n!==i&&slot===g.app_key)}>{g.app_name}</option>)}</select></label>)}
      <button type="button" onClick={()=>void refresh(true)}>{t("Обновить список","Refresh ports")}</button>
    </fieldset>
    <p>{t("Шаблоны рассчитаны на вход CH1 и индикацию CH2: Master CC7, Mic Note36, полосы CC16–19. Выбирай только порт подсветки контроллера, не синтезатор. Неизвестный контроллер используй без обратной связи.","Templates expect input CH1 / feedback CH2: master CC7, mic Note36, strips CC16–19. Choose only the controller's feedback port, not a synth. Leave feedback off for unknown controllers.")}</p>
    <button type="button" className="px-2 py-1 border border-studio-border rounded" disabled={busy||(!active&&(!enabled||!hasInput||!hasOutput))} onClick={()=>void configure(!active)}>{active?t("Отключить поверхность","Disconnect surface"):t("Применить и подключить","Apply and connect")}</button>
    <p role="status">{status?.phase==="active"?t("Подключено","Connected"):status?.phase==="opening"?t("Подключение…","Opening…"):status?.phase==="stopped"?t("Остановлено. Отключи и подключи вручную.","Stopped. Disconnect and reselect manually."):t("Выключено","Off")}{status?.detail?" · "+status.detail:""}</p>
    {status?.phase==="active"&&<div>{Object.entries(status.indicators).map(([s,v])=><span className="mr-3" key={s}>{s}: {names[v]??v}</span>)}</div>}
    {err&&<p role="alert">{err}</p>}
  </section>;
}
