import { StrictMode, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { ChevronLeft, ChevronRight, Gamepad2, Headphones, Monitor, Music2, Search, SlidersHorizontal, Volume2 } from "lucide-react";
import type { MascotMode } from "../lib/mascotVisibilityPolicy";
import { MascotField } from "./MascotField";
import "../themes.css";
import "./preview.css";
import "./mascot-art.css";

type Theme = "midnight-violet" | "amber";
const previewChannels = [
  { id: "codex", name: "Codex", icon: Monitor, volume: 74, route: "Системный выход" },
  { id: "game", name: "Deadlock", icon: Gamepad2, volume: 100, route: "Наушники" },
  { id: "discord", name: "Discord", icon: Headphones, volume: 82, route: "Наушники" },
  { id: "opera", name: "Opera", icon: Monitor, volume: 65, route: "Колонки" },
  { id: "steam", name: "Steam", icon: Gamepad2, volume: 80, route: "Системный выход" },
  { id: "music", name: "Яндекс Музыка", icon: Music2, volume: 54, route: "Колонки" },
  { id: "system", name: "System Sounds", icon: Volume2, volume: 35, route: "Системный выход" },
] as const;

/** All mixer cards are disconnected demo controls, not actual Windows sessions. */
function Preview() {
  const [theme, setTheme] = useState<Theme>("midnight-violet");
  const [enabled, setEnabled] = useState(true);
  const [forceStatic, setForceStatic] = useState(false);
  const [mode, setMode] = useState<MascotMode>("static");
  const [query, setQuery] = useState("");
  const [volume, setVolume] = useState<Record<string, number>>(() =>
    Object.fromEntries(previewChannels.map((channel) => [channel.id, channel.volume])));
  const [muted, setMuted] = useState<Record<string, boolean>>({});
  const [solo, setSolo] = useState<Record<string, boolean>>({});
  const [master, setMaster] = useState(100);
  const playfield = useRef<HTMLDivElement>(null);
  const ribbon = useRef<HTMLDivElement>(null);
  const cards = previewChannels.filter((channel) =>
    channel.name.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()));
  function scroll(direction: -1 | 1) {
    ribbon.current?.scrollBy({ left: direction * 210, behavior: "auto" });
  }
  return <main className="mascot-demo" data-theme={theme}>
    <header className="demo-toolbar">
      <div className="demo-brand"><SlidersHorizontal size={17} aria-hidden="true"/><strong>FLOWMIX</strong>
        <span className="demo-badge">ПРОТОТИП • БЕЗ ЗВУКА</span>
      </div>
      <div className="demo-toolbar-end">
        <label className="demo-label">Тема
          <select data-testid="preview-theme" value={theme} onChange={(e) => setTheme(e.target.value as Theme)}>
            <option value="midnight-violet">Midnight Violet</option>
            <option value="amber">Amber</option>
          </select>
        </label>
        <button type="button" className="demo-switch" role="switch" aria-checked={enabled}
          data-testid="preview-enabled" onClick={() => setEnabled((value) => !value)}>
          Кот {enabled ? "вкл." : "выкл."}
        </button>
        <label className="demo-checkbox"><input type="checkbox" data-testid="preview-static" checked={forceStatic}
          onChange={(e) => setForceStatic(e.target.checked)}/> Без анимации</label>
      </div>
    </header>
    <div className="demo-master">
      <span className="demo-label"><Headphones size={14} aria-hidden="true"/> ВЫХ
        <select defaultValue="Наушники" aria-label="Демонстрационный главный выход">
          <option>Наушники</option><option>Колонки</option>
        </select>
      </span>
      <label className="demo-label demo-master-volume">МАСТЕР
        <input aria-label="Демонстрационная общая громкость" type="range" min={0} max={100}
          value={master} onChange={(e) => setMaster(e.currentTarget.valueAsNumber)}/>
        <output>{master}%</output>
      </label>
      <span className="demo-note">Все регуляторы работают только в этом макете.</span>
    </div>
    <div className="demo-columns">
      <section className="demo-app-pane" aria-label="Приложения">
        <div className="demo-pane-head">
          <div className="demo-title"><strong>КАНАЛЫ ПРИЛОЖЕНИЙ</strong><span className="demo-count">{cards.length}</span></div>
          <div className="demo-filter">
            <label className="demo-search"><Search size={14} aria-hidden="true"/>
              <input aria-label="Поиск канала" placeholder="Поиск канала…" value={query} onChange={(e) => setQuery(e.currentTarget.value)}/>
            </label>
            <button type="button" onClick={() => scroll(-1)} aria-label="Предыдущие каналы"><ChevronLeft size={17} aria-hidden="true"/></button>
            <button type="button" onClick={() => scroll(1)} aria-label="Следующие каналы"><ChevronRight size={17} aria-hidden="true"/></button>
          </div>
        </div>
        <div className="demo-playfield" ref={playfield} data-testid="mascot-playfield">
          <div className="demo-channel-ribbon" ref={ribbon} data-testid="channel-ribbon">
            {cards.map(({ id, name, icon: Icon, route }) =>
              <div className="demo-channel-card" key={id} data-muted={muted[id] ? "yes" : "no"}>
                <span className="demo-app-icon"><Icon size={20} aria-hidden="true"/></span>
                <span className="demo-channel-name" title={name}>{name}</span>
                <select aria-label={"Выход " + name} defaultValue={route}>
                  <option>Системный выход</option><option>Наушники</option><option>Колонки</option>
                </select>
                <div className="demo-fader-area">
                  <div className="demo-fader-scale" aria-hidden="true"><span>100</span><span>75</span><span>50</span><span>25</span><span>0</span></div>
                  <input type="range" min={0} max={100} value={volume[id]} aria-label={"Громкость " + name}
                    data-testid={"volume-" + id} className="demo-fader"
                    onChange={(e) => { const v=e.currentTarget.valueAsNumber; setVolume((old)=>({...old,[id]:v})); }}/>
                  <div className="demo-meter" aria-hidden="true"><span style={{ height: (muted[id] ? 0 : volume[id] * 0.76) + "%" }}/></div>
                </div>
                <output className="demo-level">{volume[id]}%</output>
                <div className="demo-card-buttons">
                  <button type="button" aria-label={"Mute " + name} aria-pressed={Boolean(muted[id])}
                    onClick={() => setMuted((old) => ({...old,[id]:!old[id]}))}>M</button>
                  <button type="button" aria-label={"Solo " + name} aria-pressed={Boolean(solo[id])}
                    onClick={() => setSolo((old) => ({...old,[id]:!old[id]}))}>S</button>
                </div>
              </div>
            )}
            {cards.length === 0 && <span className="demo-empty">Нет совпадений</span>}
          </div>
          <div className="demo-floor" aria-hidden="true"><span/></div>
          <MascotField playfield={playfield} enabled={enabled} forceStatic={forceStatic} onModeChange={setMode}/>
        </div>
      </section>
      <aside className="demo-output-pane" aria-label="Демонстрационные выходы">
        <strong className="demo-title">ШИНЫ УСТРОЙСТВ</strong>
        {["Наушники", "Колонки", "Системный выход"].map((name) =>
          <div className="demo-bus" key={name}>
            <Headphones size={15} aria-hidden="true"/><span>{name}</span>
            <input type="range" min={0} max={100} defaultValue={80} aria-label={"Громкость шины " + name}/>
          </div>
        )}
        <p>Правая панель не входит в область игры.</p>
      </aside>
    </div>
    <footer className="demo-footer">
      <span id="mascot-pointer-help">Перетащите клубок мышью и отпустите, чтобы бросить. Кот побежит за ним.</span>
      <span className="demo-mode" role="status" data-testid="preview-mode">
        {mode === "animated" ? "Активен" : mode === "static" ? "Статичный" : "Скрыт"}
      </span>
    </footer>
  </main>;
}

const root = document.getElementById("mascot-preview-root");
if (!root) throw new Error("Missing isolated mascot preview root");
createRoot(root).render(<StrictMode><Preview/></StrictMode>);
