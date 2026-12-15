"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import {
  Bell,
  Bookmark,
  BookmarkCheck,
  CheckCircle2,
  ChevronRight,
  Clock,
  Copy,
  CornerUpLeft,
  Download,
  FileCode,
  FolderInput,
  Image as ImageIcon,
  Forward,
  Link as LinkIcon,
  MailOpen,
  MessageSquareText,
  MoreVertical,
  Pencil,
  SmilePlus,
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Sheet } from "@/components/ui/Sheet";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { fromLocalInputValue, toLocalInputValue } from "@/lib/snooze";
import { reminderTime, type ReminderPick } from "@/lib/chatActions";
import { formatSnoozeTime } from "@/lib/snooze";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { RoomFeatures } from "@/types/chat";
import { ReactionPicker } from "./MessageReactions";

/** What the user can do to a message here (null: not offered). */
export interface MessageHandlers {
  select?: () => void;
  react: ((key: string) => void) | null;
  thread: (() => void) | null;
  reply: (() => void) | null;
  forward: (() => void) | null;
  task: (() => void) | null;
  remind: ((at: Date) => void) | null;
  edit: (() => void) | null;
  remove: (() => void) | null;
  markUnread: (() => void) | null;
  toggleSave: (() => void) | null;
  saved: boolean;
  follow: (() => void) | null;
  copyLink: (() => void) | null;
  copyMatrixLink: (() => void) | null;
  copyText: (() => void) | null;
  /** The event's JSON ("View source"). */
  viewSource?: (() => void) | null;
  /** A file or picture: a copy in My files (Files on). */
  saveToFiles?: (() => void) | null;
  /** A file or picture: download it under its name. */
  saveAs?: (() => void) | null;
  /** A picture: on the clipboard. */
  copyImage?: (() => void) | null;
}

/** The menu's shortcuts (active while the message is hovered or focused), as shown beside each entry. */
export const SHORTCUT_LABELS = {
  edit: "E",
  markUnread: "U",
  save: "Ctrl+Shift+S",
  copyLink: "L",
  copyText: "Ctrl+C",
  remove: "Del",
} as const;

const REMINDERS: ReminderPick[] = ["in20m", "in1h", "in3h", "tomorrow", "nextWeek"];

function MenuItem({
  icon,
  label,
  shortcut,
  onClick,
  danger,
  trailing,
  testId,
}: {
  icon: ReactNode;
  label: string;
  shortcut?: string;
  onClick: () => void;
  danger?: boolean;
  trailing?: ReactNode;
  testId?: string;
}) {
  return (
    <button
      type="button"
      role="menuitem"
      data-testid={testId}
      onClick={onClick}
      className={cn(
        "flex w-full items-center gap-2.5 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent focus:bg-accent focus:outline-none",
        danger && "text-destructive hover:bg-destructive/10 focus:bg-destructive/10",
      )}
    >
      <span className="flex size-4 shrink-0 items-center justify-center opacity-80">{icon}</span>
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {shortcut && <kbd className="shrink-0 font-sans text-xs text-muted-foreground">{shortcut}</kbd>}
      {trailing}
    </button>
  );
}

/** "Add a reminder": the quick times and a time of one's own. */
function ReminderChoices({ onPick }: { onPick: (at: Date) => void }) {
  const t = useTranslations("chat");
  const [now] = useState(() => new Date());
  const [custom, setCustom] = useState(false);
  const [value, setValue] = useState(() => toLocalInputValue(reminderTime("tomorrow", now)));
  const picked = fromLocalInputValue(value);
  return (
    <div className="border-y border-border bg-muted/30 py-1" data-testid="chat-reminder-choices">
      {REMINDERS.map((p) => {
        const at = reminderTime(p, now);
        return (
          <MenuItem
            key={p}
            icon={<Clock className="size-3.5" />}
            label={t(`reminder.${p}`)}
            onClick={() => onPick(at)}
            trailing={<span className="shrink-0 text-xs text-muted-foreground">{formatSnoozeTime(at, now)}</span>}
            testId={`chat-reminder-${p}`}
          />
        );
      })}
      {custom ? (
        <form
          className="flex flex-col gap-2 px-3 py-1.5"
          onSubmit={(e) => {
            e.preventDefault();
            if (picked && picked > now) onPick(picked);
          }}
        >
          <DateTimeField ariaLabel={t("reminder.custom")} value={value} onChange={setValue} autoFocus />
          <Button type="submit" size="sm" disabled={!picked || picked <= now}>
            {t("reminder.set")}
          </Button>
        </form>
      ) : (
        <MenuItem icon={<Clock className="size-3.5" />} label={t("reminder.custom")} onClick={() => setCustom(true)} testId="chat-reminder-custom" />
      )}
    </div>
  );
}

/** A request to open a message's ⋮ menu from elsewhere: `n` counts requests, `at` is where. */
export interface MenuRequest {
  n: number;
  at?: { x: number; y: number };
}

/** The ⋮ menu's entries (also the phone's long-press sheet, below its quick actions). */
function MoreItems({ h, close }: { h: MessageHandlers; close: () => void }) {
  const t = useTranslations("chat");
  const ti = useTranslations("imageMenu");
  const [reminders, setReminders] = useState(false);
  const run = (f: (() => void) | null) => () => {
    close();
    f?.();
  };
  return (
    <>
      {h.reply && <MenuItem icon={<CornerUpLeft className="size-4" />} label={t("reply")} onClick={run(h.reply)} testId="chat-menu-reply" />}
      {h.edit && <MenuItem icon={<Pencil className="size-4" />} label={t("editMessage")} shortcut={SHORTCUT_LABELS.edit} onClick={run(h.edit)} testId="chat-menu-edit" />}
      {h.markUnread && (
        <MenuItem icon={<MailOpen className="size-4" />} label={t("markUnread")} shortcut={SHORTCUT_LABELS.markUnread} onClick={run(h.markUnread)} testId="chat-menu-unread" />
      )}
      {h.toggleSave && (
        <MenuItem
          icon={h.saved ? <BookmarkCheck className="size-4" /> : <Bookmark className="size-4" />}
          label={h.saved ? t("unsaveMessage") : t("saveMessage")}
          shortcut={SHORTCUT_LABELS.save}
          onClick={run(h.toggleSave)}
          testId="chat-menu-save"
        />
      )}
      {h.remind && (
        <MenuItem
          icon={<Clock className="size-4" />}
          label={t("addReminder")}
          onClick={() => setReminders((r) => !r)}
          trailing={<ChevronRight className={cn("size-4 shrink-0 text-muted-foreground transition-transform", reminders && "rotate-90")} />}
          testId="chat-menu-remind"
        />
      )}
      {h.remind && reminders && (
        <ReminderChoices
          onPick={(at) => {
            close();
            h.remind?.(at);
          }}
        />
      )}
      {h.follow && <MenuItem icon={<Bell className="size-4" />} label={t("followThread")} onClick={run(h.follow)} testId="chat-menu-follow" />}
      {(h.saveToFiles || h.saveAs || h.copyImage) && <div className="my-1 border-t border-border" />}
      {h.saveToFiles && <MenuItem icon={<FolderInput className="size-4" />} label={ti("saveToFiles")} onClick={run(h.saveToFiles)} testId="chat-menu-save-to-files" />}
      {h.saveAs && <MenuItem icon={<Download className="size-4" />} label={ti("saveAs")} onClick={run(h.saveAs)} testId="chat-menu-save-as" />}
      {h.copyImage && <MenuItem icon={<ImageIcon className="size-4" />} label={ti("copyImage")} onClick={run(h.copyImage)} testId="chat-menu-copy-image" />}
      <div className="my-1 border-t border-border" />
      {h.copyLink && <MenuItem icon={<LinkIcon className="size-4" />} label={t("copyLink")} shortcut={SHORTCUT_LABELS.copyLink} onClick={run(h.copyLink)} testId="chat-menu-copy-link" />}
      {h.copyMatrixLink && (
        <MenuItem icon={<LinkIcon className="size-4" />} label={t("copyMatrixLink")} onClick={run(h.copyMatrixLink)} testId="chat-menu-copy-matrix-link" />
      )}
      {h.copyText && <MenuItem icon={<Copy className="size-4" />} label={t("copyText")} shortcut={SHORTCUT_LABELS.copyText} onClick={run(h.copyText)} testId="chat-menu-copy-text" />}
      {h.viewSource && <MenuItem icon={<FileCode className="size-4" />} label={t("viewSource")} onClick={run(h.viewSource)} testId="chat-menu-view-source" />}
      {h.select && <MenuItem icon={<CheckCircle2 className="size-4" />} label={t("selectMessages")} onClick={run(h.select)} testId="chat-menu-select" />}
      {h.remove && (
        <>
          <div className="my-1 border-t border-border" />
          <MenuItem icon={<Trash2 className="size-4" />} label={t("deleteMessage")} shortcut={SHORTCUT_LABELS.remove} onClick={run(h.remove)} danger testId="chat-menu-delete" />
        </>
      )}
    </>
  );
}

/** A menu floating at a button (in the window, above it when there is no room below). */
function FloatingMenu({
  anchor,
  at = null,
  onClose,
  children,
}: {
  anchor: React.RefObject<HTMLElement | null>;
  /** A point to open at instead of the button (a right-click). */
  at?: { x: number; y: number } | null;
  onClose: () => void;
  children: ReactNode;
}) {
  // The button, or a point as a rectangle of no size.
  const rect = useCallback(
    () => (at ? { left: at.x, right: at.x, top: at.y, bottom: at.y } : anchor.current?.getBoundingClientRect()),
    [at, anchor],
  );
  const t = useTranslations("chat");
  const root = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number; maxHeight: number } | null>(null);
  useLayoutEffect(() => {
    const place = () => {
      const r = rect();
      if (!r) return;
      const width = 280;
      const below = window.innerHeight - r.bottom - 8;
      const above = r.top - 8;
      const down = below >= 320 || below >= above;
      const maxHeight = Math.min(down ? below : above, 420);
      // Above the button: by the menu's own height (measured once shown), not its largest.
      const height = Math.min(root.current?.offsetHeight || maxHeight, maxHeight);
      setPos({
        // At a point the menu opens to its right, at the button it ends at the button's right edge.
        left: Math.max(8, Math.min(at ? r.left : r.right - width, window.innerWidth - width - 8)),
        top: down ? r.bottom + 4 : Math.max(8, r.top - 4 - height),
        maxHeight,
      });
    };
    place();
  }, [rect, at]);
  // Once shown, its height is known: placed again (it only matters above the button).
  const shown = pos !== null;
  useLayoutEffect(() => {
    if (!shown) return;
    const r = rect();
    const h = root.current?.offsetHeight;
    if (!r || !h) return;
    setPos((p) => {
      if (!p || p.top > r.top) return p;
      const top = Math.max(8, r.top - 4 - Math.min(h, p.maxHeight));
      return top === p.top ? p : { ...p, top };
    });
  }, [shown, rect]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    const onDown = (e: MouseEvent) => {
      const el = e.target as Node;
      if (!root.current?.contains(el) && !anchor.current?.contains(el)) onClose();
    };
    document.addEventListener("keydown", onKey, true);
    document.addEventListener("mousedown", onDown);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("mousedown", onDown);
    };
  }, [onClose, anchor]);
  useEffect(() => {
    root.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
  }, [pos]);
  if (!pos || typeof document === "undefined") return null;
  return createPortal(
    <div
      ref={root}
      role="menu"
      aria-label={t("moreActions")}
      data-testid="chat-message-menu"
      style={{ left: pos.left, top: pos.top, maxHeight: pos.maxHeight }}
      onKeyDown={(e) => {
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
        e.preventDefault();
        const items = Array.from(root.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []);
        const i = items.indexOf(document.activeElement as HTMLElement);
        items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length]?.focus();
      }}
      className="fixed z-[70] w-[280px] overflow-y-auto rounded-lg border border-border bg-popover py-1 text-popover-foreground shadow-xl"
    >
      {children}
    </div>,
    document.body,
  );
}

function ToolbarButton({ label, onClick, children, testId, btnRef }: { label: string; onClick: () => void; children: ReactNode; testId: string; btnRef?: React.Ref<HTMLButtonElement> }) {
  return (
    <button
      ref={btnRef}
      type="button"
      aria-label={label}
      title={label}
      data-testid={testId}
      onClick={onClick}
      className="flex size-8 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
    >
      {children}
    </button>
  );
}

/**
 * Slack's message toolbar, on hover (or focus) on a computer: add a reaction, answer in a thread
 * (a plain answer where the network has no threads), forward, make a task, and ⋮ for the rest.
 */
export function MessageToolbar({
  h,
  features,
  open,
  menuRequest = null,
}: {
  h: MessageHandlers;
  features: RoomFeatures | null | undefined;
  open: boolean;
  /** Raised to open the ⋮ menu from elsewhere (a right-click on a picture), at its point. */
  menuRequest?: MenuRequest | null;
}) {
  const t = useTranslations("chat");
  const [picking, setPicking] = useState(false);
  const [menu, setMenu] = useState(false);
  const [seenRequest, setSeenRequest] = useState(menuRequest);
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  if (menuRequest !== seenRequest) {
    setSeenRequest(menuRequest);
    if (menuRequest) {
      setMenuAt(menuRequest.at ?? null);
      setMenu(true);
    }
  }
  const smile = useRef<HTMLButtonElement>(null);
  const more = useRef<HTMLButtonElement>(null);
  const sticky = picking || menu;
  // Threads: the toolbar answers there, and the menu offers the plain answer; without threads the toolbar answers.
  const answer = h.thread ?? h.reply;
  const menuHandlers = h.thread ? h : { ...h, reply: null };
  return (
    <div
      role="toolbar"
      aria-label={t("messageActions")}
      data-testid="chat-message-toolbar"
      className={cn(
        "absolute -top-4 right-2 z-10 items-center gap-0.5 rounded-lg border border-border bg-popover p-0.5 shadow-md",
        open || sticky ? "flex" : "hidden group-focus-within:flex group-hover:flex",
      )}
    >
      {h.react && (
        <ToolbarButton label={t("addReaction")} onClick={() => setPicking((p) => !p)} testId="chat-action-react" btnRef={smile}>
          <SmilePlus className="size-4" />
        </ToolbarButton>
      )}
      {answer && (
        <ToolbarButton label={h.thread ? t("replyInThread") : t("reply")} onClick={answer} testId={h.thread ? "chat-action-thread" : "chat-action-reply"}>
          {h.thread ? <MessageSquareText className="size-4" /> : <CornerUpLeft className="size-4" />}
        </ToolbarButton>
      )}
      {h.forward && (
        <ToolbarButton label={t("forward")} onClick={h.forward} testId="chat-action-forward">
          <Forward className="size-4" />
        </ToolbarButton>
      )}
      {h.task && (
        <ToolbarButton label={t("makeTask")} onClick={h.task} testId="chat-action-task">
          <CheckCircle2 className="size-4" />
        </ToolbarButton>
      )}
      {h.edit && (
        <ToolbarButton label={t("editMessage")} onClick={h.edit} testId="chat-action-edit">
          <Pencil className="size-4" />
        </ToolbarButton>
      )}
      <ToolbarButton label={t("moreActions")} onClick={() => (setMenuAt(null), setMenu((o) => !o))} testId="chat-action-more" btnRef={more}>
        <MoreVertical className="size-4" />
      </ToolbarButton>
      {picking && h.react && (
        <ReactionPicker
          features={features}
          anchor={smile}
          onPick={(k) => {
            setPicking(false);
            h.react?.(k);
          }}
          onClose={() => setPicking(false)}
        />
      )}
      {menu && (
        <FloatingMenu anchor={more} at={menuAt} onClose={() => setMenu(false)}>
          <MoreItems h={menuHandlers} close={() => setMenu(false)} />
        </FloatingMenu>
      )}
    </div>
  );
}

/** Quick reactions in the phone's sheet. */
const QUICK = ["\u{1F44D}", "❤️", "\u{1F602}", "\u{1F62E}", "\u{1F622}", "\u{1F64F}"];

/** A long press on a phone: quick reactions, the toolbar's actions and the menu's, from the bottom. */
export function MessageActionSheet({ h, features, allowed, onClose }: { h: MessageHandlers; features: RoomFeatures | null | undefined; allowed: string[] | null; onClose: () => void }) {
  const t = useTranslations("chat");
  const [picking, setPicking] = useState(false);
  // The emoji picker opens over the screen's bottom edge, where the sheet was:
  // the sheet steps aside for it (a modal sheet would keep focus from its search).
  const pickerAnchor = useRef<HTMLDivElement>(null);
  const quick = (allowed ?? QUICK).slice(0, 6);
  const run = (f: (() => void) | null) => () => {
    onClose();
    f?.();
  };
  return (
    <>
      <Sheet
        open={!picking}
        onClose={onClose}
        title={t("messageActions")}
        testId="chat-message-sheet"
        overlayTestId="chat-sheet-overlay"
        className="z-[61]"
        overlayClassName="z-[60]"
      >
        {h.react && (
          <div role="group" aria-label={t("addReaction")} className="flex items-center justify-between gap-1 px-3 pb-2">
            {quick.map((k) => (
              <button key={k} type="button" onClick={run(() => h.react?.(k))} className="flex size-11 items-center justify-center rounded-full bg-muted text-xl" data-testid="chat-sheet-quick">
                {k}
              </button>
            ))}
            {!allowed && (
              <button
                type="button"
                aria-label={t("addReaction")}
                onClick={() => setPicking(true)}
                className="flex size-11 items-center justify-center rounded-full bg-muted text-muted-foreground"
              >
                <SmilePlus className="size-5" />
              </button>
            )}
          </div>
        )}
        <div role="menu" aria-label={t("messageActions")} className="border-t border-border py-1">
          {h.thread && <MenuItem icon={<MessageSquareText className="size-4" />} label={t("replyInThread")} onClick={run(h.thread)} testId="chat-sheet-thread" />}
          {h.forward && <MenuItem icon={<Forward className="size-4" />} label={t("forward")} onClick={run(h.forward)} testId="chat-sheet-forward" />}
          {h.task && <MenuItem icon={<CheckCircle2 className="size-4" />} label={t("makeTask")} onClick={run(h.task)} testId="chat-sheet-task" />}
          <MoreItems h={h} close={onClose} />
        </div>
      </Sheet>
      {picking && h.react && typeof document !== "undefined" && (
        <>
          {createPortal(
            <div ref={pickerAnchor} aria-hidden className="pointer-events-none fixed bottom-[max(1rem,env(safe-area-inset-bottom))] left-1/2 size-0" />,
            document.body,
          )}
          <ReactionPicker
            features={features}
            anchor={pickerAnchor}
            onPick={(k) => {
              setPicking(false);
              onClose();
              h.react?.(k);
            }}
            // Back to the sheet.
            onClose={() => setPicking(false)}
          />
        </>
      )}
    </>
  );
}
