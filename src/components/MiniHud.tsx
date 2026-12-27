import { useCallback, useEffect, useRef, useState, type SetStateAction } from "react";
import { AudioSnapshotRevisionGate } from "../lib/audioSnapshotRevision";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ConfigRevisionGate } from "../lib/configRevision";
import { MomentaryDuckHoldWriter } from "../lib/momentaryDuckHold";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  GripVertical,
  Layers,
  Maximize2,
  Mic,
  MicOff,
  MousePointerClick,
  Volume2,
  VolumeX,
} from "lucide-react";
import type { AppConfig, AudioSnapshot, MeterFrame } from "../types/audio";
import { meterStore } from "../lib/meterStore";
import { normalizeLang, t, tr } from "../lib/i18n";
import { PeakMeterCanvas } from "./PeakMeterCanvas";

export function MiniHud() {
  const [snapshot, setRawSnapshot] = useState<AudioSnapshot | null>(null);
  const audioSnapshotRevision = useRef(new AudioSnapshotRevisionGate());
  const setSnapshot = useCallback((next: SetStateAction<AudioSnapshot | null>) => {
    if (typeof next !== "function" && next && !audioSnapshotRevision.current.accept(next.runtime_audio_revision)) return;
    setRawSnapshot(next);
  }, []);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const configRevision=useRef(new ConfigRevisionGate());
  const acceptConfig=useCallback((cfg:AppConfig)=>{
    if(configRevision.current.accept(cfg.runtime_config_revision)) setConfig(cfg);
  },[]);
  const [holdingDuck, setHoldingDuck] = useState(false);
  const holdingRef = useRef(false);
  const holdPointer=useRef<number|null>(null);
  const holdWriter=useRef<MomentaryDuckHoldWriter|null>(null);
  if(!holdWriter.current) holdWriter.current=new MomentaryDuckHoldWriter(hold=>invoke("set_manual_duck_hold",{hold}));
  const mountedRef = useRef(true);
  // Click-through HUD made clickable while Ctrl is held (see spawn_hud_ctrl_watcher).
  const [ctrlUnlocked, setCtrlUnlocked] = useState(false);

  const loadInitial = useCallback(async (attempt = 0) => {
    try {
      const [snap, cfg] = await Promise.all([
        invoke<AudioSnapshot>("get_audio_snapshot"),
        invoke<AppConfig>("get_app_config"),
      ]);
      if (!mountedRef.current) return;
      setSnapshot(snap);
      acceptConfig(cfg);
    } catch {
      if (mountedRef.current && attempt < 6) {
        window.setTimeout(() => void loadInitial(attempt + 1), 150);
      }
    }
  }, [acceptConfig]);

  useEffect(() => {
    mountedRef.current = true;
    void loadInitial(0);

    const unlistenMeters = listen<MeterFrame>("audio://meters", (e) => {
      meterStore.update(e.payload);
    });
    const unlistenSessions = listen<AudioSnapshot>("audio://sessions", (e) => {
      setSnapshot(e.payload);
    });
    const unlistenConfig = listen<AppConfig>("config://updated", (e) => {
      acceptConfig(e.payload);
    });
    const unlistenDuckingParameters = listen<AppConfig>("ducking://parameters_updated", (e) => {
      acceptConfig(e.payload);
    });
    const unlistenCtrl = listen<boolean>("hud://ctrl-unlock", (e) => {
      setCtrlUnlocked(e.payload);
    });
    // Mic state is reconciled by revisioned audio://sessions snapshots.

    return () => {
      mountedRef.current = false;
      void unlistenMeters.then((u) => u());
      void unlistenSessions.then((u) => u());
      void unlistenConfig.then((u) => u());
      void unlistenDuckingParameters.then((u) => u());
      void unlistenCtrl.then((u) => u());
    };
  }, [loadInitial,acceptConfig]);

  const lang = normalizeLang(config?.language);
  useEffect(() => { document.documentElement.lang = lang; }, [lang]);
  const hudCfg = config?.hud ?? {
    enabled: true,
    x: null,
    y: null,
    opacity: 0.94,
    click_through: false,
  };
  const profiles = config?.profiles ?? [];
  const activeProfileId = config?.active_profile_id ?? snapshot?.active_profile_id ?? null;
  const activeProfile = profiles.find((p) => p.id === activeProfileId) ?? null;
  const micMuted = snapshot?.default_input_muted ?? false;
  const masterVol = snapshot?.master_volume ?? 1;
  const masterMuted = snapshot?.master_muted ?? false;
  const duckActive = snapshot?.ducking_active ?? false;

  const handleDragStart = async (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.buttons !== 1) return;
    try {
      await getCurrentWindow().startDragging();
      await invoke("save_hud_position");
    } catch {
      // ignore if window already closed/hidden
    }
  };

  const handleCycleScene = async () => {
    if (profiles.length === 0) return;
    const idx = profiles.findIndex((p) => p.id === activeProfileId);
    const next = profiles[(idx + 1) % profiles.length];
    try {
      const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("apply_profile", {
        profileId: next.id,
      });
      setSnapshot(snap);
      acceptConfig(cfg);
    } catch {
      // ignore transient error
    }
  };

  const handleToggleMic = async () => {
    const next = !micMuted;
    setSnapshot((prev) => (prev ? { ...prev, default_input_muted: next } : prev));
    try {
      const snap = await invoke<AudioSnapshot>("set_input_mute", { muted: next });
      setSnapshot(snap);
    } catch {
      // ignore
    }
  };

  const handleToggleMasterMute = () => {
    const next = !masterMuted;
    setSnapshot((prev) => (prev ? { ...prev, master_muted: next } : prev));
    void invoke("set_master_mute", { muted: next });
  };

  const handleMasterWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    e.preventDefault();
    const step = e.deltaY < 0 ? 0.04 : -0.04;
    const nextVol = Math.max(0, Math.min(1, Math.round((masterVol + step) * 100) / 100));
    setSnapshot((prev) => (prev ? { ...prev, master_volume: nextVol } : prev));
    void invoke("set_master_volume", { volume: nextVol });
  };

  const setHold = useCallback((hold: boolean) => {
    if (holdingRef.current === hold) return;
    holdingRef.current = hold;
    setHoldingDuck(hold);
    holdWriter.current?.set(hold);
  }, []);

  // A hold must never outlive the gesture: release when the HUD loses focus, is hidden or
  // unmounts (otherwise every target app would stay ducked until the next click).
  useEffect(() => {
    const release = () => {
      holdPointer.current=null;
      if (holdingRef.current) setHold(false);
    };
    const onVisibility = () => {
      if (document.visibilityState !== "visible") release();
    };
    window.addEventListener("blur", release);
    window.addEventListener("pagehide", release);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("blur", release);
      window.removeEventListener("pagehide", release);
      document.removeEventListener("visibilitychange", onVisibility);
      release();
    };
  }, [setHold]);

  const handleToggleClickThrough = () => {
    const nextHud = { ...hudCfg, click_through: !hudCfg.click_through };
    void invoke("set_hud_config", { hud: nextHud });
  };

  return (
    <div
      style={{ opacity: Math.max(0.45, Math.min(1, hudCfg.opacity ?? 0.94)) }}
      className={`w-[360px] h-[42px] bg-studio-bg border ${
        ctrlUnlocked && hudCfg.click_through ? "border-studio-accent" : "border-studio-border"
      } rounded flex items-center gap-1 px-1.5 select-none overflow-hidden`}
    >
      {/* Drag Grip */}
      <div
        onMouseDown={(e) => void handleDragStart(e)}
        title={tr(lang, "Drag Mini-HUD", "Перетащить мини-HUD")}
        className="w-3.5 h-7 flex items-center justify-center text-studio-muted hover:text-studio-text cursor-grab active:cursor-grabbing shrink-0"
      >
        <GripVertical className="w-3.5 h-3.5" />
      </div>

      {/* Scene Cycle Pill */}
      <button
        type="button"
        onClick={() => void handleCycleScene()}
        title={tr(lang, "Next scene", "Следующая сцена")}
        className="h-7 px-1.5 rounded-sm bg-studio-strip border border-studio-border hover:border-studio-accent flex items-center gap-1 min-w-[68px] max-w-[82px] shrink-0 transition-colors"
      >
        <Layers className="w-3 h-3 text-studio-accent shrink-0" />
        <span className="text-[10px] font-semibold text-studio-text truncate">
          {activeProfile?.name ?? "Manual"}
        </span>
      </button>

      {/* Mic Mute + Meter */}
      <button
        type="button"
        onClick={() => void handleToggleMic()}
        title={micMuted ? t(lang, "micOff") : t(lang, "mic")}
        className={`h-7 px-1.5 rounded-sm border flex items-center gap-1 shrink-0 transition-colors ${
          micMuted
            ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
            : "bg-studio-strip border-studio-border text-studio-green hover:border-studio-green"
        }`}
      >
        {micMuted ? <MicOff className="w-3 h-3" /> : <Mic className="w-3 h-3" />}
        <PeakMeterCanvas
          source="mic"
          orientation="horizontal"
          muted={micMuted}
          clipTooltip={t(lang, "clipTip")}
          className="w-4 h-2 rounded-sm border border-studio-border/60"
        />
      </button>

      {/* Press & Hold Momentary Duck */}
      <button
        type="button"
        onPointerDown={(e) => {
          if (e.button !== 0||holdPointer.current!==null) return;
          holdPointer.current=e.pointerId;
          try {
            e.currentTarget.setPointerCapture(e.pointerId);
          } catch {
            // capture is best-effort; blur/visibility handlers still release the hold
          }
          setHold(true);
        }}
        onPointerUp={(e) => {if(holdPointer.current===e.pointerId){holdPointer.current=null;setHold(false);}}}
        onPointerCancel={(e) => {if(holdPointer.current===e.pointerId){holdPointer.current=null;setHold(false);}}}
        onLostPointerCapture={(e) => {if(holdPointer.current===e.pointerId){holdPointer.current=null;setHold(false);}}}
        onPointerLeave={(e) => {if(holdPointer.current===e.pointerId&&!e.currentTarget.hasPointerCapture(e.pointerId)){holdPointer.current=null;setHold(false);}}}
        title={t(lang, "holdDuckTestBtn")}
        className={`h-7 px-1.5 rounded-sm border text-[9px] mono-num font-bold tracking-wider shrink-0 transition-colors ${
          duckActive || holdingDuck
            ? "bg-studio-warn/10 border-studio-warn text-studio-warn"
            : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-warn/60"
        }`}
      >
        {t(lang, "hudHoldDuck")}
      </button>

      {/* Master % + Wheel + Mute + Meter */}
      <div
        onWheel={handleMasterWheel}
        title={tr(lang, "Click: mute master · Wheel: volume", "Клик: мут мастера · Колесо: громкость")}
        className="flex-1 min-w-0 h-7 px-1.5 rounded-sm bg-studio-strip border border-studio-border flex items-center gap-1 overflow-hidden"
      >
        <button
          type="button"
          onClick={handleToggleMasterMute}
          className={`shrink-0 ${
            masterMuted ? "text-studio-danger" : "text-studio-accent hover:text-studio-text"
          }`}
        >
          {masterMuted ? <VolumeX className="w-3.5 h-3.5" /> : <Volume2 className="w-3.5 h-3.5" />}
        </button>
        <PeakMeterCanvas
          source="master"
          orientation="horizontal"
          muted={masterMuted}
          clipTooltip={t(lang, "clipTip")}
          className="flex-1 min-w-[20px] h-2 rounded-sm border border-studio-border/60"
        />
        <span
          className={`text-[10px] mono-num font-semibold w-8 text-right shrink-0 ${
            masterMuted ? "text-studio-danger" : "text-studio-text"
          }`}
        >
          {Math.round(masterVol * 100)}%
        </span>
      </div>

      {/* Click-Through Lock & Expand Main */}
      <button
        type="button"
        onClick={handleToggleClickThrough}
        title={t(lang, "hudClickThroughTip")}
        className={`w-6 h-7 flex items-center justify-center rounded-sm border shrink-0 transition-colors ${
          hudCfg.click_through
            ? "bg-studio-accent/10 border-studio-accent text-studio-accent"
            : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text"
        }`}
      >
        <MousePointerClick className="w-3 h-3" />
      </button>

      <button
        type="button"
        onClick={() => void invoke("show_full_view")}
        title={t(lang, "hudOpenMainTip")}
        className="w-6 h-7 flex items-center justify-center rounded-sm bg-studio-strip border border-studio-border text-studio-muted hover:text-studio-accent hover:border-studio-accent shrink-0"
      >
        <Maximize2 className="w-3 h-3" />
      </button>
    </div>
  );
}
