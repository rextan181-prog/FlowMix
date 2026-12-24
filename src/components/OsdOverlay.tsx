import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ArrowDownWideNarrow, Layers, Mic, MicOff, ShieldCheck, Speaker, Volume2, VolumeX } from "lucide-react";
import type { OsdPayload } from "../types/audio";

export function OsdOverlay() {
  const [payload, setPayload] = useState<OsdPayload | null>(null);

  useEffect(() => {
    document.documentElement.style.background = "transparent";
    document.body.style.background = "transparent";

    const unlistenPromise = listen<OsdPayload>("osd://update", (event) => {
      setPayload(event.payload);
    });
    return () => {
      void unlistenPromise.then((u) => u());
    };
  }, []);

  if (!payload) {
    return <div className="w-[240px] h-[56px] bg-transparent" />;
  }

  const pct = Math.round(Math.max(0, Math.min(1, payload.volume)) * 100);
  const isGuard = payload.kind === "guard";
  const isInfo = payload.kind === "info";
  const isDuck = payload.kind === "duck";
  const accentColor = isInfo
    ? "rgb(var(--studio-warn))"
    : payload.muted
      ? "rgb(var(--studio-danger))"
      : isGuard
        ? "rgb(var(--studio-green))"
        : "rgb(var(--studio-accent))";

  return (
    <div className="w-[240px] h-[56px] bg-studio-strip border border-studio-border rounded flex items-center gap-2.5 px-2.5 py-1.5 relative overflow-hidden">
      <div
        className="absolute left-0 top-0 bottom-0 w-[3px]"
        style={{ backgroundColor: accentColor }}
      />

      {/* Icon */}
      <div className="w-8 h-8 ml-1 rounded-sm bg-studio-bg border border-studio-border flex items-center justify-center shrink-0 overflow-hidden">
        {payload.icon_base64 ? (
          <img
            src={payload.icon_base64}
            alt={payload.title}
            className="w-5 h-5 object-contain"
          />
        ) : isGuard ? (
          <ShieldCheck className="w-4 h-4 text-studio-green" />
        ) : isInfo ? (
          <VolumeX className="w-4 h-4 text-studio-warn" />
        ) : isDuck ? (
          <ArrowDownWideNarrow className="w-4 h-4 text-studio-accent" />
        ) : payload.kind === "mic" ? (
          payload.muted ? (
            <MicOff className="w-4 h-4 text-studio-danger" />
          ) : (
            <Mic className="w-4 h-4 text-studio-green" />
          )
        ) : payload.kind === "device" ? (
          <Speaker className="w-4 h-4 text-studio-accent" />
        ) : payload.kind === "profile" ? (
          <Layers className="w-4 h-4 text-studio-accent" />
        ) : payload.muted ? (
          <VolumeX className="w-4 h-4 text-studio-danger" />
        ) : (
          <Volume2 className="w-4 h-4 text-studio-accent" />
        )}
      </div>

      {/* Text + Bar */}
      <div className="flex-1 min-w-0 flex flex-col justify-center gap-1">
        {isGuard || isInfo || isDuck ? (
          <>
            <span className="text-[11px] font-semibold text-studio-text truncate">{payload.title}</span>
            <span
              className={`text-[10px] leading-tight line-clamp-2 ${
                isInfo ? "text-studio-warn" : isDuck ? "text-studio-accent" : "text-studio-green"
              }`}
            >
              {payload.subtitle}
            </span>
          </>
        ) : (
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-semibold text-studio-text truncate">
            {payload.title}
          </span>
          <span
            className={`text-[11px] mono-num font-semibold shrink-0 ${
              payload.muted ? "text-studio-danger" : "text-studio-accent"
            }`}
          >
            {payload.subtitle}
          </span>
        </div>
        )}

        {payload.show_bar && (
          <div className="w-full h-1.5 bg-studio-bg border border-studio-border rounded-sm overflow-hidden">
            <div
              className="h-full transition-[width] duration-75"
              style={{
                width: `${payload.muted ? 0 : pct}%`,
                backgroundColor: accentColor,
              }}
            />
          </div>
        )}
      </div>
    </div>
  );
}
