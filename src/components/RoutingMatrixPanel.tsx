import { ArrowRightLeft, Headphones, Layers, RotateCcw, Speaker } from "lucide-react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  AudioMirrorConfig,
  SidetoneConfig,
} from "../types/audio";
import { getDeviceDisplayName, getShortDeviceDisplayName, t } from "../lib/i18n";
import { PeakMeterCanvas } from "./PeakMeterCanvas";
import { useAppIcon } from "../lib/iconStore";
import type { ReactNode } from "react";

interface RoutingMatrixPanelProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  outputs: AudioDevice[];
  defaultOutputId: string | null;
  groups: AppChannelGroup[];
  perAppRoutingSupported: boolean;
  mirrorConfig?: AudioMirrorConfig;
  sidetoneConfig?: SidetoneConfig;
  onRouteAppOutput: (appKey: string, deviceId: string | null) => void;
}

export function RoutingMatrixPanel({
  language,
  deviceAliases,
  outputs,
  defaultOutputId,
  groups,
  perAppRoutingSupported,
  mirrorConfig,
  sidetoneConfig,
  onRouteAppOutput,
}: RoutingMatrixPanelProps) {
  const activeApps = groups.filter((g) => g.is_active && !g.is_system_service);

  return (
    <div className="bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-studio-text">
            {t(language, "matrixTitle")}
          </span>
          <span className="text-[10px] text-studio-muted">{t(language, "matrixHint")}</span>
        </div>
        {!perAppRoutingSupported && (
          <span className="text-[10px] mono-num text-studio-warn border border-studio-warn/50 bg-studio-warn/10 px-1.5 py-0.5 rounded-sm">
            {t(language, "matrixUnsupported")}
          </span>
        )}
      </div>

      <div className="overflow-auto max-h-[190px] border border-studio-border rounded-sm bg-[#090B0E]">
        <table className="w-full border-collapse text-left text-[11px]">
          <thead className="sticky top-0 z-10 bg-studio-strip border-b border-studio-border">
            <tr>
              <th className="py-1.5 px-2.5 text-[10px] font-semibold uppercase tracking-wider text-studio-muted border-r border-studio-border min-w-[170px]">
                {t(language, "matrixAppCol")}
              </th>
              {outputs.map((dev) => {
                const fullName = getDeviceDisplayName(dev, deviceAliases);
                const shortName = getShortDeviceDisplayName(dev.id, dev.name, deviceAliases);
                return (
                  <th
                    key={dev.id}
                    title={fullName}
                    className={`py-1.5 px-2 text-center border-r border-studio-border/60 last:border-r-0 min-w-[96px] ${
                      dev.is_default ? "bg-studio-accent/5" : ""
                    }`}
                  >
                    <div className="flex items-center justify-center gap-1">
                      <Speaker
                        className={`w-3 h-3 shrink-0 ${
                          dev.is_default ? "text-studio-accent" : "text-studio-muted"
                        }`}
                      />
                      <span className="mono-num text-[10px] font-semibold text-studio-text truncate max-w-[110px]">
                        {shortName}
                      </span>
                    </div>
                    {dev.is_default && (
                      <div className="text-[9px] mono-num uppercase tracking-wider text-studio-accent">
                        {t(language, "matrixDefaultTag")}
                      </div>
                    )}
                  </th>
                );
              })}
            </tr>
          </thead>

          <tbody className="divide-y divide-studio-border/60">
            {activeApps.map((group) => (
              <tr
                key={group.app_key}
                className="hover:bg-studio-strip/60 transition-colors"
              >
                <td className="py-1.5 px-2.5 border-r border-studio-border">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-1.5 min-w-0">
                      <AppIconImg
                        appKey={group.app_key}
                        inline={group.icon_base64}
                        alt=""
                        className="w-3.5 h-3.5 rounded-sm object-contain shrink-0"
                        fallback={
                          <div className="w-3.5 h-3.5 rounded-sm bg-studio-strip border border-studio-border shrink-0" />
                        }
                      />
                      <span
                        title={group.app_name}
                        className="text-[11px] font-medium text-studio-text truncate max-w-[110px]"
                      >
                        {group.app_name}
                      </span>
                    </div>

                    <div className="flex items-center gap-1 shrink-0">
                      <PeakMeterCanvas
                        source="group"
                        sourceKey={group.app_key}
                        orientation="horizontal"
                        muted={group.is_muted}
                        clipTooltip={t(language, "clipTip")}
                        className="w-10 h-2.5 border border-studio-border rounded-sm"
                      />
                      {perAppRoutingSupported && !group.is_default_device && (
                        <button
                          type="button"
                          onClick={() => onRouteAppOutput(group.app_key, null)}
                          title={t(language, "resetDefaultOut")}
                          className="p-0.5 text-studio-muted hover:text-studio-accent"
                        >
                          <RotateCcw className="w-2.5 h-2.5" />
                        </button>
                      )}
                    </div>
                  </div>
                </td>

                {outputs.map((dev) => {
                  const routedHere = group.device_id === dev.id;
                  return (
                    <td
                      key={dev.id}
                      className={`py-1 px-2 text-center border-r border-studio-border/40 last:border-r-0 ${
                        dev.is_default ? "bg-studio-accent/[0.03]" : ""
                      }`}
                    >
                      <button
                        type="button"
                        disabled={!perAppRoutingSupported}
                        onClick={() => {
                          if (!perAppRoutingSupported) return;
                          const target =
                            routedHere && !dev.is_default
                              ? null
                              : dev.is_default
                                ? null
                                : dev.id;
                          onRouteAppOutput(group.app_key, target);
                        }}
                        title={
                          routedHere
                            ? `${group.app_name} -> ${getDeviceDisplayName(dev, deviceAliases)}`
                            : `${group.app_name} -> ${getDeviceDisplayName(dev, deviceAliases)}`
                        }
                        className={`w-6 h-5 mx-auto inline-flex items-center justify-center rounded-sm border transition-colors ${
                          routedHere
                            ? "bg-studio-accent/20 border-studio-accent text-studio-accent"
                            : perAppRoutingSupported
                              ? "bg-studio-bg border-studio-border/70 text-transparent hover:border-studio-accent/60 hover:text-studio-dim"
                              : "bg-studio-bg border-studio-border/40 text-transparent cursor-default"
                        }`}
                      >
                        <span
                          className={`w-2 h-2 rounded-sm ${
                            routedHere ? "bg-studio-accent" : "bg-current"
                          }`}
                        />
                      </button>
                    </td>
                  );
                })}
              </tr>
            ))}

            {mirrorConfig?.enabled && (
              <tr className="bg-studio-strip/30">
                <td className="py-1.5 px-2.5 border-r border-studio-border">
                  <div className="flex items-center gap-1.5">
                    <Layers className="w-3.5 h-3.5 text-studio-green shrink-0" />
                    <span className="text-[11px] font-medium text-studio-text">
                      {t(language, "matrixMirrorRow")}
                    </span>
                  </div>
                </td>
                {outputs.map((dev) => {
                  const isSrc =
                    (mirrorConfig.source_device_id ?? defaultOutputId) === dev.id;
                  const isDst = mirrorConfig.target_device_id === dev.id;
                  return (
                    <td
                      key={dev.id}
                      className="py-1 px-2 text-center border-r border-studio-border/40 last:border-r-0"
                    >
                      {isSrc && (
                        <span className="inline-block px-1.5 py-0.5 text-[9px] mono-num font-semibold rounded-sm bg-studio-accent/15 border border-studio-accent text-studio-accent">
                          SRC
                        </span>
                      )}
                      {isDst && (
                        <span className="inline-block px-1.5 py-0.5 text-[9px] mono-num font-semibold rounded-sm bg-studio-green/15 border border-studio-green text-studio-green ml-0.5">
                          MIR
                        </span>
                      )}
                    </td>
                  );
                })}
              </tr>
            )}

            {sidetoneConfig?.enabled && (
              <tr className="bg-studio-strip/30">
                <td className="py-1.5 px-2.5 border-r border-studio-border">
                  <div className="flex items-center gap-1.5">
                    <Headphones className="w-3.5 h-3.5 text-studio-warn shrink-0" />
                    <span className="text-[11px] font-medium text-studio-text">
                      {t(language, "matrixSidetoneRow")}
                    </span>
                  </div>
                </td>
                {outputs.map((dev) => {
                  const isMon =
                    (sidetoneConfig.output_device_id ?? defaultOutputId) === dev.id;
                  return (
                    <td
                      key={dev.id}
                      className="py-1 px-2 text-center border-r border-studio-border/40 last:border-r-0"
                    >
                      {isMon && (
                        <span className="inline-flex items-center gap-0.5 px-1.5 py-0.5 text-[9px] mono-num font-semibold rounded-sm bg-studio-warn/15 border border-studio-warn text-studio-warn">
                          <ArrowRightLeft className="w-2.5 h-2.5" />
                          MON
                        </span>
                      )}
                    </td>
                  );
                })}
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

/** App icon from the snapshot or the shared icon cache (events no longer carry icons). */
function AppIconImg({
  appKey,
  inline,
  alt,
  className,
  fallback,
}: {
  appKey: string;
  inline?: string | null;
  alt: string;
  className: string;
  fallback: ReactNode;
}) {
  const icon = useAppIcon(appKey, inline);
  return icon ? (
    <img src={icon} alt={alt} className={className} draggable={false} />
  ) : (
    <>{fallback}</>
  );
}
