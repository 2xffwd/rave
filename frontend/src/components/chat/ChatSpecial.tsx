"use client";

import { type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Dialog } from "@/components/ui/Dialog";
import { toast } from "sonner";
import {
  CalendarClock,
  Copy,
  Eye,
  Forward,
  History,
  Hourglass,
  Info,
  Loader2,
  Phone,
  PhoneMissed,
  Pin,
  ShieldAlert,
  Timer,
  Trash2,
  UserPlus,
  UserRound,
  Video,
  Vote,
  Wallet,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { useCreateContact } from "@/hooks/useContacts";
import { apiFile, apiGet } from "@/lib/api";
import { contactInput, MAX_VCARD, parseVCards, vcardFileName, type VCardContact } from "@/lib/chatSpecial";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { ChatDeleted, ChatEventSource, ChatMessage, ChatSystemIcon } from "@/types/chat";
import { formatDateTime } from "@/lib/i18n/format";

const SYSTEM_ICONS: Record<ChatSystemIcon, typeof Info> = {
  timer: Timer,
  history: History,
  calendar: CalendarClock,
  pin: Pin,
  payment: Wallet,
  security: ShieldAlert,
  info: Info,
};

/** A bridge's notice of something on the network (a timer, a pin, a payment...): centred and subdued, its own text. */
export function SystemLine({ m }: { m: ChatMessage }) {
  const Icon = SYSTEM_ICONS[m.system ?? "info"] ?? Info;
  return (
    <div className="flex justify-center px-6 py-0.5" data-testid="chat-system" data-system={m.system ?? "info"}>
      <span className="flex max-w-full items-start gap-1.5 text-center text-xs text-muted-foreground">
        <Icon className="mt-px size-3.5 shrink-0" aria-hidden />
        <span className="min-w-0 whitespace-pre-wrap break-words">{m.body}</span>
      </span>
    </div>
  );
}

/**
 * A call: a Matrix call, or a bridge's notice of a call on the network (WhatsApp, Signal,
 * Telegram), which is answered on the phone: the bridge carries no calls. A missed one in red.
 */
export function CallLine({ m, label }: { m: ChatMessage; label: string }) {
  const t = useTranslations("chat");
  const Icon = m.call_missed ? PhoneMissed : m.call_type === "video" ? Video : Phone;
  // A bridge's notice has text (its own "answer in the app"); a Matrix call has none.
  const ringing = !!m.body && !m.call_missed && /answer|incoming/i.test(m.body);
  return (
    <div
      className="flex min-w-0 items-center gap-2.5 rounded-md bg-black/5 px-2.5 py-2 dark:bg-white/10"
      data-testid="chat-call"
      data-call-type={m.call_type ?? ""}
      data-missed={m.call_missed ? "true" : undefined}
    >
      <span
        className={cn(
          "flex size-7 shrink-0 items-center justify-center rounded-full",
          m.call_missed ? "bg-red-600/15 text-red-600 dark:text-red-400" : "bg-green-600/15 text-green-700 dark:text-green-400",
        )}
      >
        <Icon className="size-4" aria-hidden />
      </span>
      <span className="min-w-0">
        <span className={cn("block font-medium", m.call_missed && "text-red-600 dark:text-red-400")}>{label}</span>
        {ringing && <span className="block text-xs text-muted-foreground">{t("callAnswerOnPhone")}</span>}
      </span>
    </div>
  );
}

/** A subdued line with an icon: WhatsApp still to send the message, or one to open in the app. */
function NoticeLabel({ icon: Icon, label, testId }: { icon: typeof Info; label: string; testId: string }) {
  return (
    <span className="flex items-center gap-1.5 italic text-muted-foreground" data-testid={testId}>
      <Icon className="size-3.5 shrink-0" aria-hidden />
      {label}
    </span>
  );
}

/** A poll as the bridge sent it: the question and the options; votes are cast in the app. */
function PollCard({ m }: { m: ChatMessage }) {
  const t = useTranslations("chat");
  const p = m.poll;
  if (!p) return null;
  return (
    <div className="min-w-0 rounded-md bg-black/5 px-3 py-2 dark:bg-white/10" data-testid="chat-poll">
      <div className="mb-1.5 flex items-start gap-2">
        <Vote className="mt-0.5 size-4 shrink-0 opacity-70" aria-hidden />
        <span className="min-w-0 break-words font-medium">{p.question ?? t("poll")}</span>
      </div>
      <ul className="flex flex-col gap-1">
        {p.options.map((o) => (
          <li key={o.id || o.text} className="flex items-center gap-2 rounded border border-border/70 px-2 py-1 text-sm">
            <span className={cn("size-3 shrink-0 border border-current opacity-50", p.max_selections > 1 ? "rounded-sm" : "rounded-full")} aria-hidden />
            <span className="min-w-0 break-words">{o.text}</span>
          </li>
        ))}
      </ul>
      <p className="mt-1.5 text-xs text-muted-foreground">
        {p.max_selections > 1 && <>{t("pollChooseUpTo", { count: p.max_selections })} · </>}
        {t("pollVoteInApp")}
      </p>
    </div>
  );
}

/** One contact from a card: name, numbers and addresses, and "Add to contacts". */
function ContactEntryCard({ c }: { c: VCardContact }) {
  const t = useTranslations("chat");
  const create = useCreateContact();
  const add = () =>
    create.mutate(contactInput(c), {
      onSuccess: () => toast.success(t("contactAdded", { name: c.name || c.phones[0]?.value || "" })),
    });
  return (
    <div className="flex min-w-0 items-start gap-2.5" data-testid="chat-contact-entry">
      <span className="flex size-8 shrink-0 items-center justify-center rounded-full bg-primary/15 text-primary">
        <UserRound className="size-4" aria-hidden />
      </span>
      <div className="min-w-0 flex-1">
        <div className="truncate font-medium">{c.name || c.phones[0]?.value || c.emails[0]?.value}</div>
        {c.phones.map((p) => (
          <a key={`p${p.value}`} href={`tel:${p.value.replace(/[^\d+]/g, "")}`} className="block truncate text-xs text-muted-foreground hover:underline">
            {p.value}
          </a>
        ))}
        {c.emails.map((e) => (
          <a key={`e${e.value}`} href={`mailto:${encodeURIComponent(e.value).replace(/%40/g, "@")}`} className="block truncate text-xs text-muted-foreground hover:underline">
            {e.value}
          </a>
        ))}
        <Button variant="outline" size="sm" className="mt-1.5 h-7 px-2 text-xs" onClick={add} disabled={create.isPending || create.isSuccess} data-testid="chat-contact-add">
          {create.isPending ? <Loader2 className="size-3.5 animate-spin" /> : <UserPlus className="size-3.5" />}
          {create.isSuccess ? t("contactAddedShort") : t("addToContacts")}
        </Button>
      </div>
    </div>
  );
}

/** A contact card (a vCard file): read through the media route (small files of known size only), else its name. */
function ContactCard({ m, room }: { m: ChatMessage; room: string }) {
  const t = useTranslations("chat");
  // Only a file known to be small is fetched (one of unknown size could be anything).
  const small = !!m.media && m.media.size != null && m.media.size <= MAX_VCARD;
  const q = useQuery({
    queryKey: ["chat-vcard", room, m.event_id],
    queryFn: async () => {
      const f = await apiFile(`/chat/rooms/${encodeURIComponent(room)}/media/${encodeURIComponent(m.event_id)}`);
      if (f.size > MAX_VCARD) return [];
      return parseVCards(await f.text());
    },
    enabled: small && !!m.event_id && !m.event_id.startsWith("~"),
    staleTime: Infinity,
    retry: 1,
  });
  const cards = q.data ?? [];
  return (
    <div className="min-w-0 rounded-md bg-black/5 px-3 py-2 dark:bg-white/10" data-testid="chat-contact">
      {q.isLoading ? (
        <Loader2 className="size-4 animate-spin text-muted-foreground" />
      ) : cards.length > 0 ? (
        <div className="flex flex-col gap-3">
          {cards.map((c, i) => (
            <ContactEntryCard key={i} c={c} />
          ))}
        </div>
      ) : (
        <div className="flex items-center gap-2">
          <UserRound className="size-4 shrink-0 opacity-70" aria-hidden />
          <span className="min-w-0 truncate font-medium">{vcardFileName(m.filename) || t("contact")}</span>
          {q.isError || (q.isSuccess && cards.length === 0) ? <span className="text-xs text-muted-foreground">· {t("contactUnreadable")}</span> : null}
        </div>
      )}
      {m.body && <div className="mt-1 whitespace-pre-wrap break-words">{m.body}</div>}
    </div>
  );
}

/**
 * The content of a bridge's special message (a call, a poll, a contact card, WhatsApp waiting for
 * the message, unsupported, view once), or null for an ordinary one.
 */
export function SpecialContent({ m, room, label }: { m: ChatMessage; room: string; label: string | null }): ReactNode {
  const t = useTranslations("chat");
  switch (m.kind) {
    case "call":
      return <CallLine m={m} label={label ?? t("call")} />;
    case "waiting":
      return <NoticeLabel icon={Hourglass} label={t("waitingMessage")} testId="chat-waiting" />;
    case "unsupported":
      return <NoticeLabel icon={Info} label={t("unsupportedInApp")} testId="chat-unsupported" />;
    case "view_once":
      return <NoticeLabel icon={Eye} label={t("viewOnce")} testId="chat-view-once" />;
    case "poll":
      return m.poll ? <PollCard m={m} /> : null;
    case "media":
      return m.contact ? <ContactCard m={m} room={room} /> : null;
    default:
      return null;
  }
}

/** "Forwarded" above a forwarded message (WhatsApp). */
export function ForwardedLabel() {
  const t = useTranslations("chat");
  return (
    <span className="mb-0.5 flex items-center gap-1 text-[11px] italic text-muted-foreground" data-testid="chat-forwarded">
      <Forward className="size-3" aria-hidden />
      {t("forwardedLabel")}
    </span>
  );
}

/**
 * Over a message someone else deleted that the user keeps (Settings → Chat):
 * deleted by its sender, or gone by a disappearing-message timer, and when.
 */
export function DeletedLabel({ deleted }: { deleted: ChatDeleted }) {
  const t = useTranslations("chat");
  const when = formatDateTime(deleted.at);
  return (
    <span className="mb-0.5 flex items-center gap-1 text-[11px] italic text-muted-foreground" data-testid="chat-kept-deleted" data-kind={deleted.kind}>
      {deleted.kind === "disappeared" ? <Hourglass className="size-3" aria-hidden /> : <Trash2 className="size-3" aria-hidden />}
      {deleted.kind === "disappeared" ? t("keptDisappeared", { when }) : t("keptDeleted", { when })}
    </span>
  );
}

/** A small hourglass on a message in a chat with disappearing messages. */
export function DisappearingMark() {
  const t = useTranslations("chat");
  return (
    <span className="ml-1 inline-flex align-middle text-muted-foreground" title={t("disappearingMessage")} data-testid="chat-disappearing">
      <Hourglass className="size-3" aria-label={t("disappearingMessage")} />
    </span>
  );
}

const sourceText = (s: ChatEventSource) => JSON.stringify(s.edit ? { event: s.event, edit: s.edit } : s.event, null, 2);

/** "View source": the message's event as JSON (decrypted; attachment keys left out), with a copy button. */
export function MessageSourceDialog({ room, eventId, onClose }: { room: string; eventId: string; onClose: () => void }) {
  const t = useTranslations("chat");
  const q = useQuery({
    queryKey: ["chat-event-source", room, eventId],
    queryFn: () => apiGet<ChatEventSource>(`/chat/rooms/${encodeURIComponent(room)}/events/${encodeURIComponent(eventId)}/source`),
    retry: false,
  });
  const copy = async () => {
    if (!q.data) return;
    try {
      await navigator.clipboard.writeText(sourceText(q.data));
      toast.success(t("sourceCopied"));
    } catch {
      toast.error(t("copyFailed"));
    }
  };
  const pre = "max-h-[50vh] overflow-auto whitespace-pre rounded-md bg-muted p-2 font-mono text-[11px] leading-snug";
  return (
    <Dialog
      title={t("sourceTitle")}
      description={t("sourceDescription")}
      onClose={onClose}
      size="lg"
      testId="chat-source"
      footer={
        <Button size="sm" onClick={() => void copy()} disabled={!q.data} data-testid="chat-source-copy">
          <Copy className="size-4" />
          {t("copySource")}
        </Button>
      }
    >
      {q.isLoading ? (
        <Loader2 className="size-5 animate-spin text-muted-foreground" />
      ) : q.isError || !q.data ? (
        <p className="text-sm text-destructive">{t("sourceFailed")}</p>
      ) : (
        <div className="flex min-h-0 flex-col gap-2 overflow-y-auto">
          <pre className={pre} data-testid="chat-source-json">
            {JSON.stringify(q.data.event, null, 2)}
          </pre>
          {q.data.edit ? (
            <>
              <h3 className="text-sm font-medium">{t("sourceEdit")}</h3>
              <pre className={pre} data-testid="chat-source-edit">
                {JSON.stringify(q.data.edit, null, 2)}
              </pre>
            </>
          ) : null}
        </div>
      )}
    </Dialog>
  );
}
