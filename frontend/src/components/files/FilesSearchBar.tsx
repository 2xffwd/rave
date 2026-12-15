"use client";

import { useEffect, useRef, useState } from "react";
import { Popover } from "radix-ui";
import { HelpCircle, Search, X } from "lucide-react";
import { Chip } from "@/components/ui/Chip";
import { getFilterLabel, removeFilterFromQuery } from "@/lib/search-parser";
import { FILES_SEARCH_TIPS, parseFilesQuery } from "@/lib/filesPlace";
import { useTranslations } from "@/lib/i18n";

/**
 * The Files search: words in the name or the file's text, and the operators
 * of mail search that fit files (`tag:`, `type:`, `name:`, `content:`, `in:`,
 * `larger:`/`smaller:`, `before:`/`after:`), shown as chips that take an operator out. Typing
 * searches after a short pause; Enter at once; Escape clears.
 */
export function FilesSearchBar({ value, onSearch }: { value: string; onSearch: (q: string) => void }) {
  const t = useTranslations("files.search");
  const ts = useTranslations("search");
  const [text, setText] = useState(value);
  const inputRef = useRef<HTMLInputElement>(null);
  const [lastValue, setLastValue] = useState(value);
  if (value !== lastValue) {
    // Another place chosen (or Back): the field follows.
    setLastValue(value);
    setText(value);
  }
  useEffect(() => {
    if (text.trim() === value.trim()) return;
    const timer = setTimeout(() => onSearch(text.trim()), 350);
    return () => clearTimeout(timer);
  }, [text, value, onSearch]);
  const parsed = parseFilesQuery(text);

  const insert = (op: string) => {
    const next = text ? `${text} ${op}` : op;
    setText(next);
    inputRef.current?.focus();
  };

  return (
    <div className="border-b border-border" data-testid="files-search">
      <div className="flex items-center gap-2 px-3 py-2">
        <Search className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <input
          ref={inputRef}
          type="search"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") onSearch(text.trim());
            else if (e.key === "Escape" && text) {
              e.preventDefault();
              e.stopPropagation();
              setText("");
              onSearch("");
            }
          }}
          placeholder={t("placeholder")}
          aria-label={t("label")}
          className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted-foreground [&::-webkit-search-cancel-button]:hidden"
        />
        {text && (
          <button
            type="button"
            onClick={() => {
              setText("");
              onSearch("");
            }}
            className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
            aria-label={t("clear")}
          >
            <X className="size-3.5" />
          </button>
        )}
        <Popover.Root>
          <Popover.Trigger asChild>
            <button type="button" className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground" aria-label={ts("operators")}>
              <HelpCircle className="size-4" />
            </button>
          </Popover.Trigger>
          <Popover.Portal>
            <Popover.Content align="end" sideOffset={6} className="z-50 w-96 max-w-[calc(100vw-1rem)] rounded-md border border-border bg-popover p-2 shadow-md">
              {/* As the mail search's tips: the operator as code, then what it does. */}
              <p className="mb-1.5 text-xs font-medium text-foreground">{ts("operators")}</p>
              <ul className="space-y-1">
                {FILES_SEARCH_TIPS.map((tip) => (
                  <li key={tip.operator}>
                    <Popover.Close asChild>
                      <button
                        type="button"
                        onClick={() => insert(tip.operator.split(" ")[0])}
                        title={tip.example}
                        className="flex w-full items-center gap-2 rounded px-1.5 py-1 text-left text-xs transition-colors hover:bg-accent active:bg-accent/70"
                      >
                        <code className="shrink-0 rounded bg-muted px-1 py-0.5 font-mono text-[11px] text-primary">{tip.operator}</code>
                        <span className="min-w-0 flex-1 truncate text-muted-foreground">{t(`tip.${tip.desc}`)}</span>
                      </button>
                    </Popover.Close>
                  </li>
                ))}
              </ul>
            </Popover.Content>
          </Popover.Portal>
        </Popover.Root>
      </div>
      {parsed.filters.length > 0 && (
        <div className="flex flex-wrap gap-1 px-3 pb-2" data-testid="files-search-chips">
          {parsed.filters.map((filter, idx) => (
            <Chip
              key={`${filter.operator}-${idx}`}
              variant={filter.negated ? "destructive" : "default"}
              onRemove={() => {
                const next = removeFilterFromQuery(text, filter.raw);
                setText(next);
                onSearch(next);
              }}
              removeLabel={ts("removeFilter", { operator: filter.operator })}
            >
              {getFilterLabel(filter)}
            </Chip>
          ))}
        </div>
      )}
    </div>
  );
}
