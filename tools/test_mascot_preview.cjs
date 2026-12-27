const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const root = path.join(__dirname, "..");
const read = (file) => fs.readFileSync(path.join(root, file), "utf8");
const entry = read("mascot-preview.html");
const main = read("src/mascot-preview/main.tsx");
const field = read("src/mascot-preview/MascotField.tsx");
const css = read("src/mascot-preview/preview.css");
const art = read("src/mascot-preview/mascot-art.css");

test("standalone preview uses the demo fixture; studio integration uses only native visibility IPC", () => {
  assert.match(entry, /\/src\/mascot-preview\/main\.tsx/);
  for (const file of ["index.html", "src/main.tsx", "src/App.tsx", "src/components/MixerGrid.tsx"]) {
    assert.doesNotMatch(read(file), /mascot-preview|MascotField/);
  }
  assert.doesNotMatch(entry + main + field, /\binvoke\s*\(|AudioContext|getUserMedia|navigator\.mediaDevices/);
  assert.doesNotMatch(entry + main, /@tauri-apps|nativeRequired/);
  assert.match(field, /if \(!enabled \|\| !nativeRequired\) return/);
  assert.match(field, /getCurrentWindow\(\)/);
  assert.match(field, /watchMascotWindow\(current/);
  assert.match(read("src/components/MascotFloor.tsx"), /nativeRequired yarnLabel/);
  assert.doesNotMatch(read("src/components/MixerGrid.tsx"), /MascotFloor|showMascotFloor|min-h-\[458px\]/);
  assert.match(read("src/components/StudioDock.tsx"), /mascotSlot=\{!simpleMode && mascotEnabled \?/);
  assert.match(read("src/components/mascot-floor.css"), /width:100%; height:100%; min-width:0; min-height:0/);
  assert.match(read("src/components/MascotFloor.tsx"), /width >= 104 && height >= 64/);
  assert.match(read("src/components/MascotFloor.tsx"), /dockTop \+ dock.clientHeight/);
  assert.doesNotMatch(read("src/components/mascot-floor.css"), /flex:0 0 92px|min-height:92px/);
  assert.match(main, /ПРОТОТИП/);
});

test("only yarn handle captures pointer, overlay and static art pass through", () => {
  assert.match(css, /\.mascot-overlay\s*\{[^}]*pointer-events:none/);
  assert.equal((css.match(/pointer-events:auto/g) || []).length, 1);
  assert.match(css, /\.mascot-overlay \.mascot-yarn-handle\s*\{[^}]*pointer-events:auto[^}]*touch-action:none/);
  assert.match(css, /\.mascot-yarn-still\s*\{[^}]*pointer-events:none/);
  assert.equal((field.match(/\.setPointerCapture\(/g) || []).length, 1);
  assert.match(field, /onPointerDown=\{pointerDown\}[^]*onLostPointerCapture=/);
  assert.match(field, /releasePointerCapture\(/);
  assert.doesNotMatch(field, /(?:window|document)\.addEventListener\(["']pointer/);
});

test("hidden/static policy and held-capture teardown are explicit", () => {
  assert.match(field, /resolveMascotMode\(/);
  assert.match(field, /needsMascotFrame\(sceneRef\.current\)/);
  assert.match(field, /document\.visibilityState === "visible"/);
  assert.match(field, /cancelAnimationFrame\(/);
  assert.match(field, /if \(mode === "hidden"\) return null;/);
  assert.match(field, /animated\s*\? <button/);
  assert.match(field, /next\.drag\?\.pointerId === current\.id/);
  assert.match(field, /next\.drag\?\.pointerId !== hold\.current\.id/);
  assert.doesNotMatch(field, /onKeyDown|KeyboardEvent|ArrowLeft|ArrowRight|ArrowUp|ArrowDown|Escape|throwYarn/);
  assert.match(field, /tabIndex=\{-1\}/);
  assert.doesNotMatch(main, /mascot-keyboard-help|Enter\/|Esc|стрелки/);
});

test("rendered cat uses local pose frames and bounded idle blink", () => {
  assert.match(art, /\[data-theme="amber"\]/);
  assert.match(art, /\[data-theme="midnight-violet"\]/);
  assert.match(art, /data-idle-blink=yes/);
  assert.doesNotMatch(art, /infinite/);
  assert.match(art, /prefers-reduced-motion:reduce/);
  assert.match(art, /animation:none!important/);
  const sprite = read("src/mascot-preview/MascotArt.tsx");
  assert.match(sprite, /kitten-atlas\.webp/);
  assert.match(sprite, /yarn\.webp/);
  assert.match(sprite, /walk1/);
  assert.match(sprite, /lookUp/);
  assert.match(sprite, /lookDown/);
  assert.match(sprite, /case "play"/);
  assert.match(sprite, /case "sleep"/);
  assert.match(field, /getMascotSleepRequest/);
  assert.match(field, /beginMascotSleep\(sceneRef\.current, sleepToken\)/);
  assert.match(field, /cancelSleep\(\)/);
  assert.match(field, /clearTimeout/);
});
