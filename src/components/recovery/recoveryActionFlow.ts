import {parseSnapshot, parseValue, type Field, type NativeValue, type SessionLabel} from "./recoveryReviewView";
export type Freshness="ready"|"loading"|"stale";
export interface RecoveryActionApi {
  prepare(args:{rowId:string;candidateId:null;expectedRevision:string}):Promise<unknown>;
  confirm(args:{ticketId:string}):Promise<unknown>;
}
export type ReviewAction="restore"|"acknowledge_current";
export interface ReviewContext {action:ReviewAction;rowId:string;revision:string;label:SessionLabel;field:Field;current:NativeValue;baseline:NativeValue}
export interface Proposal {ticketId:string;expiresAt:number;context:ReviewContext}
export type Outcome="confirmed"|"already"|"acknowledged"|"acknowledged_verified"|"superseded"|"uncertain"|"failed"|"stale"|"expired";
export type ActionState={kind:"idle"}|{kind:"preparing";context:ReviewContext}|{kind:"proposal";proposal:Proposal}|{kind:"confirming";proposal:Proposal}|{kind:"outcome";outcome:Outcome;context:ReviewContext};
const object=(x:unknown):x is Record<string,unknown>=>!!x&&typeof x==="object"&&!Array.isArray(x);
const exactValue=(a:NativeValue,b:NativeValue)=>a.kind===b.kind&&a.value===b.value;
const exactLabel=(a:unknown,b:SessionLabel)=>object(a)&&a.application===b.application&&a.endpoint===b.endpoint&&a.discriminator===b.discriminator;
export function contextKey(c:ReviewContext):string{return JSON.stringify([c.action,c.rowId,c.revision,c.label.application,c.label.endpoint,c.label.discriminator,c.field,c.current.kind,c.current.value,c.baseline.kind,c.baseline.value]);}
export function reviewContexts(raw:unknown,freshness:Freshness,enabled:boolean):ReviewContext[]{
  if(!enabled||freshness!=="ready"||!object(raw)||raw.review_actions_enabled!==true)return [];
  const s=parseSnapshot(raw);
  if(!s||s.storage!=="healthy"||s.observation!=="ready"||s.journal_revision===null||s.unresolved_count===null)return [];
  const rows:ReviewContext[]=[];
  for(const row of s.rows){
    // Legacy app-key hints and ambiguous values never authorize writes.
    if(row.source!=="v2_exact"||!row.exact_verified||!row.current||row.terminal_committed||row.phase==="resolved"||row.phase==="superseded")continue;
    const equal=exactValue(row.current,row.baseline);
    const action:ReviewAction|null=row.assessment==="user_confirmation_required"&&!equal?"restore":
      (row.assessment==="already_desired"&&equal||row.assessment==="different_live"&&!equal)?"acknowledge_current":null;
    if(!action)continue;
    rows.push({action,rowId:row.row_id,revision:s.journal_revision,label:row.label,field:row.field,current:row.current,baseline:row.baseline});
  }
  return rows;
}
export function validateProposal(raw:unknown,c:ReviewContext,requestStartedAt:number,now:number):Proposal|null{
  if(!object(raw)||typeof raw.ticket_id!=="string"||raw.ticket_id.length<1||raw.ticket_id.length>256||/[\x00-\x1f\x7f]/.test(raw.ticket_id)||raw.source!=="v2_exact"||raw.action!==c.action||raw.field!==c.field||raw.journal_revision!==c.revision||!exactLabel(raw.label,c.label)||typeof raw.expires_in_ms!=="number"||!Number.isInteger(raw.expires_in_ms)||raw.expires_in_ms<=0||raw.expires_in_ms>20000)return null;
  const current=parseValue(raw.current,c.field,false) as NativeValue|null;
  const baseline=parseValue(raw.baseline,c.field,false) as NativeValue|null;
  if(!current||!baseline||!exactValue(current,c.current)||!exactValue(baseline,c.baseline))return null;
  // Charge the full round-trip time to the local expiry budget. Backend also
  // validates monotonic expiry; local clock can only shorten the safe window.
  const expiresAt=requestStartedAt+raw.expires_in_ms;
  return expiresAt>now?{ticketId:raw.ticket_id,expiresAt,context:c}:null;
}
export function decodeOutcome(raw:unknown,c:ReviewContext):Outcome{
  if(!object(raw))return "uncertain";
  if(raw.kind==="restored"||raw.kind==="already_desired"){
    const value=parseValue(raw.value,c.field,false) as NativeValue|null;
    if(!value||!exactValue(value,c.baseline))return "uncertain";
    if(raw.kind==="restored"&&c.action!=="restore")return "uncertain";
    return raw.kind==="restored"?"confirmed":"already";
  }
  if(raw.kind==="superseded"){
    if(c.action!=="acknowledge_current")return "superseded";
    if(raw.reason!=="durable_acknowledged_no_native_write")return "uncertain";
    const value=parseValue(raw.value,c.field,false) as NativeValue|null;
    return value&&exactValue(value,c.current)?"acknowledged_verified":"acknowledged";
  }
  // No-write does not imply the old value is still current. Never present it
  // as success. Pending means we did not get a verified terminal outcome.
  if(raw.kind==="no_write")return "failed";
  return "uncertain";
}
/** Local synchronous lock and monotonically invalidated request generation.
 * The native command is authoritative for current revision/generation/ticket.
 * No callbacks auto-confirm or retry; pending promises cannot revive a ticket. */
export class ReviewActionFlow {
  private state:ActionState={kind:"idle"};
  private contexts:ReviewContext[]=[];
  private sequence=0;
  private disposed=false;
  private blockedContexts=new Map<string,number>();
  private busy=false;
  private prepareDeadline=0;
  constructor(private api:RecoveryActionApi,private now:()=>number,private changed:(state:ActionState)=>void){}
  get snapshot(){return this.state;}
  private publish(state:ActionState){if(!this.disposed){this.state=state;this.changed(state);}}
  private has(context:ReviewContext){return this.contexts.some(c=>contextKey(c)===contextKey(context));}
  setContexts(contexts:ReviewContext[],prepareDeadline:number){this.contexts=contexts;const oldDeadline=this.prepareDeadline;this.prepareDeadline=prepareDeadline;
    if(this.state.kind==="proposal"&&(oldDeadline!==prepareDeadline||!this.has(this.state.proposal.context))){
      this.sequence++;const context=this.state.proposal.context;this.blockedContexts.set(contextKey(context),oldDeadline);this.publish({kind:"outcome",outcome:"stale",context});
    }else if(this.state.kind==="preparing"&&(oldDeadline!==prepareDeadline||!this.has(this.state.context))){
      this.sequence++;const context=this.state.context;this.blockedContexts.set(contextKey(context),oldDeadline);this.publish({kind:"outcome",outcome:"stale",context});
    }
  }
  canPrepare(c:ReviewContext){return !this.disposed&&!this.busy&&this.now()<this.prepareDeadline&&this.has(c)&&(this.blockedContexts.get(contextKey(c))??-1)<this.prepareDeadline&&(this.state.kind==="idle"||this.state.kind==="outcome");}
  async prepare(context:ReviewContext){
    if(!this.canPrepare(context))return;
    const seq=++this.sequence;const started=this.now();this.busy=true;this.publish({kind:"preparing",context});
    try{
      const raw=await this.api.prepare({rowId:context.rowId,candidateId:null,expectedRevision:context.revision});
      if(this.disposed||seq!==this.sequence)return;
      const proposal=this.has(context)?validateProposal(raw,context,started,this.now()):null;
      if(proposal)this.publish({kind:"proposal",proposal});
      else{this.blockedContexts.set(contextKey(context),this.prepareDeadline);this.publish({kind:"outcome",outcome:"stale",context});}
    }catch{if(!this.disposed&&seq===this.sequence){this.blockedContexts.set(contextKey(context),this.prepareDeadline);this.publish({kind:"outcome",outcome:"failed",context});}}
    finally{this.busy=false;if(!this.disposed)this.changed(this.state);}
  }
  expire(){if(this.state.kind==="proposal"&&this.now()>=this.state.proposal.expiresAt){this.sequence++;const context=this.state.proposal.context;this.blockedContexts.set(contextKey(context),this.prepareDeadline);this.publish({kind:"outcome",outcome:"expired",context});}}
  cancel(){if(this.state.kind==="preparing"||this.state.kind==="proposal"){this.sequence++;this.publish({kind:"idle"});}}
  async confirm(){
    this.expire();
    if(this.disposed||this.state.kind!=="proposal")return;
    const proposal=this.state.proposal;const context=proposal.context;
    if(!this.has(context)){this.blockedContexts.set(contextKey(context),this.prepareDeadline);this.publish({kind:"outcome",outcome:"stale",context});return;}
    const seq=++this.sequence;this.busy=true;this.blockedContexts.set(contextKey(context),Infinity);this.publish({kind:"confirming",proposal});
    try{const raw=await this.api.confirm({ticketId:proposal.ticketId});if(!this.disposed&&seq===this.sequence)this.publish({kind:"outcome",outcome:decodeOutcome(raw,context),context});}
    catch{if(!this.disposed&&seq===this.sequence)this.publish({kind:"outcome",outcome:"uncertain",context});}
    finally{this.busy=false;if(!this.disposed)this.changed(this.state);}
  }
  dispose(){this.disposed=true;this.sequence++;this.contexts=[];}
}
