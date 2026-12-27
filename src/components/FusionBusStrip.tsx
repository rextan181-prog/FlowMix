import { useRef, type CSSProperties } from "react";
import { Mic, MicOff, Speaker, VolumeX, Check, Star } from "lucide-react";
import type { AppLanguage, AudioDevice, DeviceFlow } from "../types/audio";
import { PeakMeterCanvas } from "./PeakMeterCanvas";
import { HorizontalStudioFader, VerticalStudioFader } from "./StudioFader";
import { MixerReadout } from "./mixerReadout";
import { beginMixerGesture } from "../lib/mixerGesture";
import { busKey, compactEndpoint } from "../lib/mixerBanks";
import { formatDeviceTelemetry, isBluetoothHfpDevice, t, tr } from "../lib/i18n";

interface BusStripProps {
  row: boolean;
  language: AppLanguage;
  label: string;
  profileId?: string | null;
  color: string;
  device: AudioDevice;
  onSelectDefault: (deviceId: string, flow: DeviceFlow) => void;
  onVolume: (deviceId: string, flow: DeviceFlow, volume: number) => void;
  onMute: (deviceId: string, flow: DeviceFlow, muted: boolean) => void;
}

export function BusStrip({
  row, language, label, color, device, profileId, onSelectDefault, onVolume, onMute,
}: BusStripProps) {
  const peak = useRef<HTMLSpanElement | null>(null);
  const context = JSON.stringify([profileId, busKey(device)]);
  const input = device.flow === "capture";
  const hfp = isBluetoothHfpDevice(device);
  const telemetry = formatDeviceTelemetry(device);
  const Icon = input ? (device.muted ? MicOff : Mic) : (device.muted ? VolumeX : Speaker);
  const shortName = compactEndpoint(label);
  // Put the distinguishing part first for endpoint families such as
  // "SteelSeries Sonar — Game" / "SteelSeries Sonar — Chat".
  const split = shortName.match(/^(.{8,}?) (?:—|–|-) (.{2,32})$/);
  const displayName = split ? split[2] + " · " + split[1] : shortName;
  const name = t(language, input ? "in" : "out") + " · " + label;
  const volume = tr(language, "Volume", "Громкость") + " · " + name;
  const mute = tr(language, "Mute", "Выключить звук") + " · " + name;
  const onChange = (v: number) => onVolume(device.id, device.flow, v);
  const Fader = row ? HorizontalStudioFader : VerticalStudioFader;
  const defaultText = tr(language, "Default", "Основное");
  return (
    <div className="mx-bus" style={{ "--mx-tint": color } as CSSProperties}>
      <div className="mx-bus-head">
        <span>{t(language, input ? "in" : "out")}</span>
        <Icon size={26} color={device.muted ? "rgb(var(--studio-danger))" : color} />
        <strong title={label + "\n" + device.name}>{displayName}</strong>
        <small title={hfp ? t(language, "hfpWarningTip") : telemetry}
          className={hfp ? "text-studio-warn" : "text-studio-muted"}>{telemetry}</small>
        {device.is_default
          ? <span className="mx-default" title={defaultText} aria-label={defaultText}>{row ? <Check size={15} /> : defaultText}</span>
          : <button type="button" className="mx-default" title={t(language, "busSetDefault")}
              aria-label={t(language, "busSetDefault") + " · " + name}
              onClick={() => onSelectDefault(device.id, device.flow)}>
              {row ? <Star size={14} /> : tr(language, "Set default", "Сделать осн.")}
            </button>}
      </div>
      <button type="button" aria-pressed={device.muted} aria-label={mute} title={mute}
        className="mx-mute" onClick={() => onMute(device.id, device.flow, !device.muted)}>M</button>
      <div className="mx-gain">
        <Fader language={language} resetValue={1} value={device.volume} muted={device.muted}
          gestureKey={context} onGesture={beginMixerGesture}
          compactHeight ariaLabel={volume} onChange={onChange} accentColor={color} />
        <PeakMeterCanvas source={input ? "input" : "output"} sourceKey={device.id}
          orientation={row ? "horizontal" : "vertical"} muted={device.muted} peakReadoutRef={peak} clipTooltip={t(language, "clipTip")}
          className="mx-meter" />
      </div>
      <MixerReadout key={context} language={language} label={volume} volume={device.volume}
        muted={device.muted} peak={peak} onCommit={onChange} />
    </div>
  );
}
