// Canvas paints need resolved colors, not CSS var() expressions. Cache one
// palette per theme scope, refresh only when a theme attribute changes.
function readPalette(scope: Element) {
  const style = getComputedStyle(scope);
  const color = (token: string, alpha = 1) => {
    const channels = style.getPropertyValue(token).trim().split(/\s+/);
    if (channels.length !== 3 || channels.some((v) => !/^\d+$/.test(v))) return style.color;
    return alpha === 1
      ? "rgb(" + channels.join(",") + ")"
      : "rgba(" + channels.join(",") + "," + alpha + ")";
  };
  return {
    canvas: color("--studio-canvas"),
    grid: color("--studio-grid"),
    text: color("--studio-text"),
    muted: color("--studio-muted"),
    dim: color("--studio-dim"),
    accent: color("--studio-accent"),
    accentWash: color("--studio-accent", 0.1),
    accentArea: color("--studio-accent", 0.25),
    warn: color("--studio-warn"),
    warnWash: color("--studio-warn", 0.12),
    warnArea: color("--studio-warn", 0.25),
    secondary: color("--studio-secondary"),
    secondaryWash: color("--studio-secondary", 0.12),
    correction: color("--studio-correction"),
    control: color("--studio-control"),
    meterBg: color("--studio-meter-bg"),
    meterOff: color("--studio-meter-off"),
    meterGreen: color("--meter-green"),
    meterYellow: color("--meter-yellow"),
    meterRed: color("--meter-red"),
    peak: color("--studio-peak"),
    onMeterRed: color("--on-meter-red"),
    onAccent: color("--on-accent"),
    onWarn: color("--on-warn"),
  };
}

export type CanvasTheme = ReturnType<typeof readPalette>;

let cache = new WeakMap<Element, CanvasTheme>();
const subscribers = new Set<() => void>();
let observer: MutationObserver | undefined;

export function watchCanvasTheme(element: Element, update: (theme: CanvasTheme) => void) {
  const refresh = () => {
    const scope = element.closest("[data-theme]") ?? document.documentElement;
    let palette = cache.get(scope);
    if (!palette) {
      palette = readPalette(scope);
      cache.set(scope, palette);
    }
    update(palette);
  };
  if (!observer) {
    observer = new MutationObserver(() => {
      cache = new WeakMap();
      subscribers.forEach((refreshTheme) => refreshTheme());
    });
    observer.observe(document.documentElement, {
      subtree: true,
      attributes: true,
      attributeFilter: ["data-theme"],
    });
  }
  subscribers.add(refresh);
  refresh();
  return () => {
    subscribers.delete(refresh);
    if (subscribers.size === 0) {
      observer?.disconnect();
      observer = undefined;
      cache = new WeakMap();
    }
  };
}
