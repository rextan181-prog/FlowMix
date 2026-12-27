import { installDialogFocus } from "../lib/appearance";
import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowRight, BookOpen, ExternalLink, Search, X } from "lucide-react";
import type { AppLanguage } from "../types/audio";
import { getGuide, parseInline, type HelpBlock, type HelpTarget } from "../lib/helpGuide";

const GUIDE_URL = {
  ru: "https://github.com/rextan181-prog/FlowMix/blob/main/docs/guide.ru.md",
  en: "https://github.com/rextan181-prog/FlowMix/blob/main/docs/guide.en.md",
} as const;

const TEXT = {
  ru: {
    title: "Справка",
    search: "Поиск: громкость, Discord, эквалайзер…",
    nothing: "Ничего не нашлось. Попробуйте другое слово.",
    show: "Показать в программе",
    online: "Эта же инструкция на GitHub",
    hint: "F1 — открыть справку",
  },
  en: {
    title: "Help",
    search: "Search: volume, Discord, equalizer…",
    nothing: "Nothing found. Try another word.",
    show: "Show me",
    online: "This guide on GitHub",
    hint: "F1 opens help",
  },
} as const;

function openLink(url: string) {
  void invoke("open_help_link", { url }).catch(() => {});
}

function Inline({ text }: { text: string }) {
  return (
    <>
      {parseInline(text).map((part, i) => {
        switch (part.kind) {
          case "bold":
            return (
              <strong key={i} className="font-semibold text-studio-text">
                {part.text}
              </strong>
            );
          case "code":
            return (
              <code key={i} className="mono-num text-[11px] px-1 py-px rounded-sm bg-studio-bg border border-studio-border text-studio-text break-all">
                {part.text}
              </code>
            );
          case "link":
            return (
              <button
                key={i}
                type="button"
                onClick={() => openLink(part.url)}
                className="inline text-studio-accent underline underline-offset-2 hover:text-studio-text"
              >
                {part.text}
              </button>
            );
          default:
            return <span key={i}>{part.text}</span>;
        }
      })}
    </>
  );
}

function Block({ block }: { block: HelpBlock }) {
  switch (block.kind) {
    case "p":
      return (
        <p>
          <Inline text={block.text} />
        </p>
      );
    case "quote":
      return (
        <p className="rounded border border-studio-accent/40 bg-studio-accent/10 px-2.5 py-1.5 text-[11px]">
          <Inline text={block.text} />
        </p>
      );
    case "ul":
      return (
        <ul className="list-disc pl-5 flex flex-col gap-1">
          {block.items.map((item, i) => (
            <li key={i}>
              <Inline text={item} />
            </li>
          ))}
        </ul>
      );
    case "ol":
      return (
        <ol className="list-decimal pl-5 flex flex-col gap-1">
          {block.items.map((item, i) => (
            <li key={i}>
              <Inline text={item} />
            </li>
          ))}
        </ol>
      );
  }
}

interface HelpPanelProps {
  open: boolean;
  language: AppLanguage;
  /** Article to show when the panel opens (e.g. from a "?" next to a tab). */
  articleId: string | null;
  onNavigate: (target: HelpTarget) => void;
  onClose: () => void;
}

export function HelpPanel({ open, language, articleId, onNavigate, onClose }: HelpPanelProps) {
  const guide = getGuide(language);
  const tx = TEXT[language];
  const [selected, setSelected] = useState<string>(guide.articles[0]?.id ?? "");
  const [query, setQuery] = useState("");
  const contentRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setSelected(articleId && guide.articles.some((a) => a.id === articleId) ? articleId : guide.articles[0]?.id ?? "");
  }, [open, articleId, guide]);

  useEffect(() => {
    contentRef.current?.scrollTo({ top: 0 });
  }, [selected]);

  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (!open || !dialogRef.current) return;
    return installDialogFocus(dialogRef.current, () => closeRef.current());
  }, [open]);


  const searching = query.trim() !== "";
  const visible = useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return guide.articles.filter((a) => words.every((w) => a.haystack.includes(w)));
  }, [guide, query]);

  if (!open) return null;

  const article =
    visible.find((a) => a.id === selected) ?? (searching ? visible[0] : guide.articles.find((a) => a.id === selected));

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-studio-scrim/60 p-4" onClick={onClose}>
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={tx.title}
        className="w-full max-w-[860px] h-[min(640px,100%)] bg-studio-strip border border-studio-border rounded-lg shadow-2xl flex flex-col overflow-hidden"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-3 px-4 py-2.5 border-b border-studio-border">
          <div className="flex items-center gap-2 min-w-0">
            <BookOpen className="w-4 h-4 text-studio-accent shrink-0" />
            <span className="text-sm font-semibold text-studio-text">{tx.title}</span>
            <span className="hidden sm:inline text-[10px] text-studio-dim mono-num">{tx.hint}</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={language === "ru" ? "Закрыть" : "Close"}
            className="shrink-0 w-7 h-7 flex items-center justify-center rounded text-studio-muted hover:text-studio-text hover:bg-studio-active"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="flex-1 min-h-0 flex flex-col sm:flex-row">
          <nav className="sm:w-60 shrink-0 border-b sm:border-b-0 sm:border-r border-studio-border flex flex-col min-h-0 max-h-[38%] sm:max-h-none">
            <div className="p-2">
              <label className="flex items-center gap-1.5 px-2 py-1 rounded border border-studio-border bg-studio-bg focus-within:border-studio-accent">
                <Search className="w-3 h-3 text-studio-dim shrink-0" />
                <input
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={tx.search}
                  autoFocus
                  className="w-full bg-transparent text-[11px] text-studio-text placeholder:text-studio-dim focus:outline-none"
                />
              </label>
            </div>
            <div className="flex-1 min-h-0 overflow-y-auto px-1.5 pb-2 flex flex-col gap-px">
              {visible.map((a) => (
                <button
                  key={a.id}
                  type="button"
                  onClick={() => setSelected(a.id)}
                  className={`text-left px-2 py-1.5 rounded text-[12px] leading-snug ${
                    a.id === article?.id
                      ? "bg-studio-accent/15 text-studio-text"
                      : "text-studio-muted hover:text-studio-text hover:bg-studio-active"
                  }`}
                >
                  {a.title}
                </button>
              ))}
              {visible.length === 0 && <span className="px-2 py-1.5 text-[11px] text-studio-dim">{tx.nothing}</span>}
            </div>
          </nav>

          <div ref={contentRef} className="flex-1 min-w-0 min-h-0 overflow-y-auto px-5 py-4">
            {article && (
              <article className="select-text flex flex-col gap-2.5 text-[12.5px] leading-relaxed text-studio-muted">
                <div className="flex items-start justify-between gap-3">
                  <h2 className="text-base font-semibold text-studio-text">{article.title}</h2>
                  {article.open && (
                    <button
                      type="button"
                      onClick={() => onNavigate(article.open!)}
                      className="shrink-0 inline-flex items-center gap-1 px-2.5 py-1 rounded border border-studio-accent text-studio-accent text-[11px] font-semibold hover:bg-studio-accent/10"
                    >
                      {tx.show}
                      <ArrowRight className="w-3 h-3" />
                    </button>
                  )}
                </div>
                {article.blocks.map((block, i) => (
                  <Block key={i} block={block} />
                ))}
                {article.id === guide.articles[0]?.id &&
                  guide.notes.filter((b) => b.kind === "quote").map((b, i) => <Block key={`n${i}`} block={b} />)}
              </article>
            )}
          </div>
        </div>

        <div className="flex items-center justify-end px-4 py-2 border-t border-studio-border text-[11px]">
          <button
            type="button"
            onClick={() => openLink(GUIDE_URL[language])}
            className="inline-flex items-center gap-1 text-studio-dim hover:text-studio-text"
          >
            <ExternalLink className="w-3 h-3" />
            {tx.online}
          </button>
        </div>
      </div>
    </div>
  );
}
