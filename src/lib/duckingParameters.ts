import type { AppConfig, DuckingConfig } from "../types/audio";

export type DuckingParameters = Pick<DuckingConfig,"threshold"|"duck_level"|"release_hold_ms"|"fade_ms">;
export type DuckingParameterPatch = Partial<DuckingParameters>;
export interface DuckingParameterContext {
  active_profile_id: string | null;
  meter_generation: string | null;
  enabled: boolean;
  trigger_app_key: string;
  isolated_app_meter: boolean;
  duck_mode: string;
  target_app_keys: string[];
  whitelist_app_keys: string[];
}
export function parameterContext(config: AppConfig): DuckingParameterContext {
  const d=config.ducking;
  return {active_profile_id:config.active_profile_id??null,meter_generation:config.app_meter_config_generation??null,
    enabled:d.enabled,trigger_app_key:d.trigger_app_key,isolated_app_meter:d.isolated_app_meter===true,
    duck_mode:d.duck_mode??"targets",target_app_keys:[...d.target_app_keys],whitelist_app_keys:[...(d.whitelist_app_keys??[])]};
}
export function parameterContextKey(config: AppConfig): string {return JSON.stringify(parameterContext(config));}
export function numericDucking(d: DuckingConfig): DuckingParameters {
  return {threshold:d.threshold,duck_level:d.duck_level,release_hold_ms:d.release_hold_ms,fade_ms:d.fade_ms};
}
export interface ParameterDraft {key:string; values:DuckingParameterPatch}
type Send=(context:DuckingParameterContext,patch:DuckingParameterPatch)=>Promise<AppConfig>;
const nonempty=(x:DuckingParameterPatch)=>Object.keys(x).length!==0;

/** Single-flight, leading+trailing latest-value queue. The UI draft is separate
 * from authoritative config, so old backend events cannot drag the thumb back.
 * Numeric changes merge per field; no full source/consent config crosses IPC. */
export class DuckingParameterWriter {
  private expected: DuckingParameterContext|null=null;
  private key="";
  private queued:DuckingParameterPatch={};
  private transition=0;
  private active:{transition:number;patch:DuckingParameterPatch}|null=null;
  private flight:Promise<void>|null=null;
  private timer:ReturnType<typeof setTimeout>|null=null;
  private lastStart=-Infinity;
  private snapshot:ParameterDraft|null=null;
  private listeners=new Set<()=>void>();
  constructor(private send:Send,private onReply:(cfg:AppConfig)=>void,private onError:(error:unknown)=>void,private cadenceMs=50){}
  subscribe=(cb:()=>void)=>{this.listeners.add(cb);return()=>{this.listeners.delete(cb)}};
  getSnapshot=()=>this.snapshot;
  private publish(){
    const values={...(this.active?.transition===this.transition?this.active.patch:{}),...this.queued};
    this.snapshot=this.key&&nonempty(values)?{key:this.key,values}:null;
    for(const cb of this.listeners)cb();
  }
  observe(config:AppConfig|null){
    const expected=config?parameterContext(config):null;
    const key=expected?JSON.stringify(expected):"";
    if(key===this.key)return;
    ++this.transition;
    this.key=key;this.expected=expected;this.queued={};
    if(this.timer!==null){clearTimeout(this.timer);this.timer=null;}
    this.publish();
  }
  edit(config:AppConfig,patch:DuckingParameterPatch){
    this.observe(config);
    const effective={...numericDucking(config.ducking),...(this.snapshot?.key===this.key?this.snapshot.values:{})};
    const delta:DuckingParameterPatch={};
    for(const key of Object.keys(patch) as (keyof DuckingParameters)[]){
      const value=patch[key];
      if(value!==undefined&&value!==effective[key]) delta[key]=value;
    }
    if(!nonempty(delta))return;
    this.queued={...this.queued,...delta};
    this.publish();
    this.pump();
  }
  private pump(force=false){
    if(this.flight||!this.expected||!nonempty(this.queued))return;
    if(this.timer!==null){clearTimeout(this.timer);this.timer=null;}
    const delay=this.cadenceMs-(performance.now()-this.lastStart);
    if(!force&&delay>0){this.timer=setTimeout(()=>{this.timer=null;this.pump()},delay);return;}
    const key=this.key, transition=this.transition, expected=this.expected, patch=this.queued;
    this.queued={};this.active={transition,patch};this.lastStart=performance.now();this.publish();
    // Always install flight before the promise resolves (including an injected
    // synchronous test function). The reply can never erase a newer queued edit.
    this.flight=Promise.resolve().then(()=>this.send(expected,patch)).then(cfg=>{
      if(this.transition===transition&&parameterContextKey(cfg)===key)this.onReply(cfg);
    }).catch(error=>{if(this.transition===transition)this.onError(error);}).finally(()=>{
      this.active=null;this.flight=null;this.publish();this.pump();
    });
  }
  async flush(){
    while(this.flight||nonempty(this.queued)){
      this.pump(true);
      const flight=this.flight;
      if(!flight)break;
      await flight;
    }
  }
}
