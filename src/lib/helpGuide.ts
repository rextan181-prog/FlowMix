import guideRu from "../../docs/guide.ru.md?raw";
import guideEn from "../../docs/guide.en.md?raw";
import type { AppLanguage } from "../types/audio";

/**
 * The in-app guide is docs/guide.{ru,en}.md: the same text GitHub shows. Each article is a `##`
 * section followed by `<!-- help: id=… open=… -->`; the comment is invisible on GitHub and tells
 * the app the article's id and which part of the window "Show me" opens.
 */

export type DockTab = "ducking" | "hotkeys" | "rules" | "midi" | "matrix" | "eq";
export type HelpTarget = `dock:${DockTab}` | "settings" | "doctor" | "share";

export type HelpBlock =
  | { kind: "p"; text: string }
  | { kind: "quote"; text: string }
  | { kind: "ul"; items: string[] }
  | { kind: "ol"; items: string[] };

export interface HelpArticle {
  id: string;
  title: string;
  open: HelpTarget | null;
  blocks: HelpBlock[];
  /** Lower-cased title and text, for search. */
  haystack: string;
}

export interface HelpGuide {
  notes: HelpBlock[];
  articles: HelpArticle[];
}

const TARGETS: readonly string[] = [
  "dock:ducking",
  "dock:hotkeys",
  "dock:rules",
  "dock:midi",
  "dock:matrix",
  "dock:eq",
  "settings",
  "doctor",
  "share",
];

/** Which article the "?" of each bottom-panel tab opens. */
export const DOCK_TAB_ARTICLE: Record<DockTab, string> = {
  ducking: "ducking",
  hotkeys: "hotkeys",
  rules: "auto-scenes",
  midi: "midi",
  matrix: "routing",
  eq: "eq",
};

export function parseGuide(markdown: string): HelpGuide {
  const notes: HelpBlock[] = [];
  const articles: HelpArticle[] = [];
  let current: HelpArticle | null = null;
  let para: string[] = [];
  let list: { kind: "ul" | "ol"; items: string[] } | null = null;

  const target = () => (current ? current.blocks : notes);
  const flush = () => {
    if (para.length) {
      target().push({ kind: "p", text: para.join(" ") });
      para = [];
    }
    if (list) {
      target().push(list);
      list = null;
    }
  };

  for (const raw of markdown.replace(/\r\n?/g, "\n").split("\n")) {
    const line = raw.trim();
    const meta = /^<!--\s*help:(.*)-->$/.exec(line);
    if (meta && current) {
      const id = /id=([\w-]+)/.exec(meta[1])?.[1];
      const open = /open=([\w:-]+)/.exec(meta[1])?.[1];
      if (id) current.id = id;
      current.open = open && TARGETS.includes(open) ? (open as HelpTarget) : null;
      continue;
    }
    if (line.startsWith("## ")) {
      flush();
      current = { id: `a${articles.length}`, title: line.slice(3).trim(), open: null, blocks: [], haystack: "" };
      articles.push(current);
      continue;
    }
    if (line.startsWith("# ")) continue;
    if (!line) {
      flush();
      continue;
    }
    const ul = /^[-*]\s+(.*)$/.exec(line);
    const ol = /^\d+\.\s+(.*)$/.exec(line);
    if (ul || ol) {
      const kind = ul ? "ul" : "ol";
      if (para.length || (list && list.kind !== kind)) flush();
      list ??= { kind, items: [] };
      list.items.push((ul ?? ol)![1]);
      continue;
    }
    if (line.startsWith(">")) {
      flush();
      target().push({ kind: "quote", text: line.replace(/^>\s?/, "") });
      continue;
    }
    if (list) {
      // A wrapped list item continues on the next line.
      list.items[list.items.length - 1] += ` ${line}`;
      continue;
    }
    para.push(line);
  }
  flush();

  for (const a of articles) {
    const text = a.blocks.map((b) => ("text" in b ? b.text : b.items.join(" "))).join(" ");
    a.haystack = `${a.title} ${text}`.toLowerCase();
  }
  return { notes, articles };
}

const cache: Partial<Record<AppLanguage, HelpGuide>> = {};

export function getGuide(language: AppLanguage): HelpGuide {
  return (cache[language] ??= parseGuide(language === "ru" ? guideRu : guideEn));
}

export type InlinePart =
  | { kind: "text"; text: string }
  | { kind: "bold"; text: string }
  | { kind: "code"; text: string }
  | { kind: "link"; text: string; url: string };

/** `**bold**`, `` `code` `` and `[text](url)`; everything else is plain text. */
export function parseInline(text: string): InlinePart[] {
  const parts: InlinePart[] = [];
  const re = /\*\*([^*]+)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)\s]+)\)/g;
  let last = 0;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    if (m.index > last) parts.push({ kind: "text", text: text.slice(last, m.index) });
    if (m[1] !== undefined) parts.push({ kind: "bold", text: m[1] });
    else if (m[2] !== undefined) parts.push({ kind: "code", text: m[2] });
    else parts.push({ kind: "link", text: m[3], url: m[4] });
    last = re.lastIndex;
  }
  if (last < text.length) parts.push({ kind: "text", text: text.slice(last) });
  return parts;
}
