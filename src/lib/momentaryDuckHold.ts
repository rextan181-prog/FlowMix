/** A serial, renewing gesture lease. A release always follows the in-flight
 * start/renewal, never races it. The backend expires UI holds if the WebView
 * crashes or a command/release is lost. No timer runs while not holding. */
export class MomentaryDuckHoldWriter {
  private desired=false;
  private pending=false;
  private flight=false;
  private timer:ReturnType<typeof setInterval>|null=null;
  constructor(private send:(hold:boolean)=>Promise<unknown>, private renewMs=500){}
  set(hold:boolean){
    if(hold===this.desired)return;
    this.desired=hold;
    this.pending=true;
    if(this.timer!==null){clearInterval(this.timer);this.timer=null;}
    if(hold){this.timer=setInterval(()=>{
      if(this.desired&&!this.flight){this.pending=true;this.pump();}
    },this.renewMs);}
    this.pump();
  }
  private pump(){
    if(this.flight||!this.pending)return;
    this.pending=false;this.flight=true;
    const hold=this.desired;
    void Promise.resolve().then(()=>this.send(hold)).catch(()=>undefined).finally(()=>{
      this.flight=false;this.pump();
    });
  }
}
