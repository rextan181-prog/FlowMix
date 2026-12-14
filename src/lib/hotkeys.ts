// Maps physical DOM KeyboardEvent.code values to Win32 Virtual-Key codes
// so hotkey capture works identically across English, Russian, and other keyboard layouts.
const CODE_TO_VK: Record<string, { vk: number; label: string }> = {
  Space: { vk: 0x20, label: "Space" },
  Enter: { vk: 0x0d, label: "Enter" },
  Tab: { vk: 0x09, label: "Tab" },
  Escape: { vk: 0x1b, label: "Esc" },
  Backspace: { vk: 0x08, label: "Backspace" },
  Insert: { vk: 0x2d, label: "Ins" },
  Delete: { vk: 0x2e, label: "Del" },
  Home: { vk: 0x24, label: "Home" },
  End: { vk: 0x23, label: "End" },
  PageUp: { vk: 0x21, label: "PgUp" },
  PageDown: { vk: 0x22, label: "PgDn" },
  ArrowUp: { vk: 0x26, label: "Up" },
  ArrowDown: { vk: 0x28, label: "Down" },
  ArrowLeft: { vk: 0x25, label: "Left" },
  ArrowRight: { vk: 0x27, label: "Right" },
  Minus: { vk: 0xbd, label: "-" },
  Equal: { vk: 0xbb, label: "=" },
  BracketLeft: { vk: 0xdb, label: "[" },
  BracketRight: { vk: 0xdd, label: "]" },
  Backslash: { vk: 0xdc, label: "\\" },
  Semicolon: { vk: 0xba, label: ";" },
  Quote: { vk: 0xde, label: "'" },
  Comma: { vk: 0xbc, label: "," },
  Period: { vk: 0xbe, label: "." },
  Slash: { vk: 0xbf, label: "/" },
  Backquote: { vk: 0xc0, label: "`" },
  NumpadAdd: { vk: 0x6b, label: "Num+" },
  NumpadSubtract: { vk: 0x6d, label: "Num-" },
  NumpadMultiply: { vk: 0x6a, label: "Num*" },
  NumpadDivide: { vk: 0x6f, label: "Num/" },
  MediaPlayPause: { vk: 0xb3, label: "MediaPlay" },
  MediaNextTrack: { vk: 0xb0, label: "MediaNext" },
  MediaPrevTrack: { vk: 0xb1, label: "MediaPrev" },
  AudioVolumeMute: { vk: 0xad, label: "VolMute" },
  AudioVolumeUp: { vk: 0xaf, label: "VolUp" },
  AudioVolumeDown: { vk: 0xae, label: "VolDown" },
};

const MODIFIER_CODES = new Set([
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
]);

export interface CapturedCombo {
  modifiers: number;
  vk: number;
  shortcut_label: string;
}

export function captureKeyboardEvent(e: KeyboardEvent): CapturedCombo | null {
  if (MODIFIER_CODES.has(e.code)) {
    return null;
  }

  let vk = 0;
  let keyLabel = "";

  if (e.code.startsWith("Key") && e.code.length === 4) {
    const ch = e.code.slice(3).toUpperCase();
    vk = ch.charCodeAt(0);
    keyLabel = ch;
  } else if (e.code.startsWith("Digit") && e.code.length === 6) {
    const d = e.code.slice(5);
    vk = d.charCodeAt(0);
    keyLabel = d;
  } else if (e.code.startsWith("Numpad") && e.code.length === 7) {
    const d = e.code.slice(6);
    if (d >= "0" && d <= "9") {
      vk = 0x60 + Number(d);
      keyLabel = `Num${d}`;
    }
  } else if (/^F([1-9]|1[0-9]|2[0-4])$/.test(e.code)) {
    const num = Number(e.code.slice(1));
    vk = 0x70 + (num - 1);
    keyLabel = e.code;
  } else if (CODE_TO_VK[e.code]) {
    vk = CODE_TO_VK[e.code].vk;
    keyLabel = CODE_TO_VK[e.code].label;
  }

  if (!vk) {
    return null;
  }

  let modifiers = 0;
  const parts: string[] = [];
  if (e.ctrlKey) {
    modifiers |= 2;
    parts.push("Ctrl");
  }
  if (e.altKey) {
    modifiers |= 1;
    parts.push("Alt");
  }
  if (e.shiftKey) {
    modifiers |= 4;
    parts.push("Shift");
  }
  if (e.metaKey) {
    modifiers |= 8;
    parts.push("Win");
  }
  parts.push(keyLabel);

  return {
    modifiers,
    vk,
    shortcut_label: parts.join(" + "),
  };
}
