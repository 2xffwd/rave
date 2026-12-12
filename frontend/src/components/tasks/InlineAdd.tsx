"use client";

import { useState, type ElementType } from "react";
import { Loader2, Plus } from "lucide-react";
import { cn } from "@/lib/utils";

/**
 * "＋ Add task" at the bottom of a list (boards add through the new-task form):
 * a quiet row that turns into a title field. Enter adds and keeps the field
 * open for the next one; Escape (or leaving it empty) closes it.
 */
export function InlineAdd({
  label,
  placeholder,
  open,
  onOpenChange,
  onAdd,
  pending = false,
  as: Tag = "li",
  className,
  testId = "inline-add",
}: {
  label: string;
  placeholder: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Add a task with this title (trimmed, not empty). */
  onAdd: (title: string) => void;
  pending?: boolean;
  as?: ElementType;
  className?: string;
  testId?: string;
}) {
  const [title, setTitle] = useState("");
  const close = () => {
    setTitle("");
    onOpenChange(false);
  };
  if (!open) {
    return (
      <Tag className={className}>
        <button
          type="button"
          onClick={() => onOpenChange(true)}
          className="flex w-full items-center gap-2 rounded-md px-3 py-2 text-left text-sm text-muted-foreground hover:bg-accent/50 hover:text-foreground"
          data-testid={`${testId}-row`}
        >
          <Plus className="size-4 shrink-0" aria-hidden />
          {label}
        </button>
      </Tag>
    );
  }
  return (
    <Tag className={cn("px-2 py-1.5", className)}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          const t = title.trim();
          if (!t) return;
          onAdd(t);
          setTitle("");
        }}
        className="flex items-center gap-2"
      >
        <Plus className="ml-1 size-4 shrink-0 text-muted-foreground" aria-hidden />
        <input
          // Opened on purpose (the row, ＋ or New task): typing starts at once.
          autoFocus
          type="text"
          value={title}
          maxLength={1000}
          aria-label={placeholder}
          placeholder={placeholder}
          onChange={(e) => setTitle(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              // Not the app's own Escape (it would close more).
              e.preventDefault();
              e.stopPropagation();
              // Let go of focus first (the keyboard goes down, the ＋ comes back).
              e.currentTarget.blur();
              close();
            }
          }}
          onBlur={(e) => {
            // Left empty (a tap elsewhere): closed; with a title typed it stays.
            if (!e.currentTarget.value.trim()) close();
          }}
          className="h-8 min-w-0 flex-1 rounded-md border border-input bg-background px-2 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
          data-testid={`${testId}-input`}
        />
        {pending && <Loader2 className="size-4 shrink-0 animate-spin text-muted-foreground" aria-hidden />}
      </form>
    </Tag>
  );
}
