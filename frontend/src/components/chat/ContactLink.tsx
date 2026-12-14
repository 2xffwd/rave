"use client";

import { useDeferredValue, useMemo, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Loader2, Mail, Search, Unlink, UserPlus, UserRound } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import type { NavMenuItem } from "@/components/shared/NavBadge";
import { linkOf, useChatLinks, useSetChatLink } from "@/hooks/useChatLinks";
import { apiGet, apiPost } from "@/lib/api";
import { useTranslations } from "@/lib/i18n";
import { useComposeStore } from "@/stores/useComposeStore";
import type { Contact } from "@/types/contact";

/** Most contacts the dialog lists for a search. */
const RESULTS = 20;

/** A name worth starting the search with: not a phone number or a Matrix ID. */
export function startQuery(name: string): string {
  const n = name.trim();
  if (n.startsWith("@") || /^[+\d\s().\-/]+$/.test(n)) return "";
  return n;
}

/** What a contact is listed as: its name, else its address, else its first phone. */
export function contactLabel(c: Pick<Contact, "name" | "email" | "phones">): string {
  return c.name.trim() || c.email.trim() || c.phones?.find((p) => p.value.trim())?.value || "";
}

/**
 * Link a person in chats to a contact: search the contacts (name, address,
 * phone) and pick one, or make a new contact with the typed name. With a link
 * already, also Unlink.
 */
export function LinkContactDialog({ userId, name, onClose }: { userId: string; name: string; onClose: () => void }) {
  const t = useTranslations("chat");
  const links = useChatLinks();
  const current = linkOf(links.data, userId);
  const set = useSetChatLink();
  const [query, setQuery] = useState(() => startQuery(name));
  const [creating, setCreating] = useState(false);
  const q = useDeferredValue(query.trim());
  const found = useQuery({
    queryKey: ["contacts", "link-search", q],
    queryFn: async () => (await apiGet<{ contacts: Contact[] }>(`/contacts?limit=${RESULTS}&q=${encodeURIComponent(q)}`)).contacts,
    staleTime: 30_000,
  });
  const busy = set.isPending || creating;
  const link = (contactId: string | null) =>
    set.mutate(
      { userId, contactId },
      {
        onSuccess: () => onClose(),
        onError: (err) => toast.error(t("linkFailed", { error: err.message })),
      },
    );
  const create = async () => {
    setCreating(true);
    try {
      const c = await apiPost<Contact>("/contacts", { name: query.trim(), email: "" });
      link(c.id);
    } catch (err) {
      toast.error(t("linkFailed", { error: err instanceof Error ? err.message : String(err) }));
    } finally {
      setCreating(false);
    }
  };
  const list = (found.data ?? []).filter((c) => contactLabel(c));
  // No "New contact" for a name a listed contact already has.
  const typed = query.trim();
  const offerNew = !!typed && !list.some((c) => c.name.trim().toLowerCase() === typed.toLowerCase());
  return (
    <Dialog
      title={t("linkTitle", { name })}
      description={t("linkDescription")}
      onClose={onClose}
      testId="chat-link-contact"
      bodyClassName="flex flex-col"
      footer={
        <>
          {offerNew && (
            <Button variant="outline" size="sm" disabled={busy} onClick={create} data-testid="chat-link-create">
              <UserPlus className="size-4" aria-hidden />
              {t("linkCreate", { name: typed })}
            </Button>
          )}
          {current && (
            <Button variant="ghost" size="sm" disabled={busy} onClick={() => link(null)} data-testid="chat-link-remove">
              <Unlink className="size-4" aria-hidden />
              {t("unlinkContact")}
            </Button>
          )}
          <Button variant="ghost" size="sm" className="ml-auto" onClick={onClose}>
            {t("linkCancel")}
          </Button>
        </>
      }
    >
      <div className="relative mb-2">
        <Search className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden />
        <Input
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t("linkSearch")}
          aria-label={t("linkSearch")}
          className="pl-8"
          data-testid="chat-link-search"
        />
      </div>
      <ul className="-mx-2 min-h-0 flex-1 overflow-y-auto" data-testid="chat-link-results">
        {found.isLoading && (
          <li className="flex justify-center py-3">
            <Loader2 className="size-4 animate-spin text-muted-foreground" aria-hidden />
          </li>
        )}
        {list.map((c) => {
          const label = contactLabel(c);
          const sub = c.name.trim() ? c.email || c.phones?.[0]?.value || "" : "";
          return (
            <li key={c.id}>
              <button
                type="button"
                disabled={busy}
                onClick={() => link(c.id)}
                data-testid="chat-link-result"
                aria-current={current?.contact_id === c.id ? "true" : undefined}
                className="flex w-full items-center gap-3 rounded-md px-2 py-2 text-left hover:bg-accent/60 disabled:opacity-50 aria-[current=true]:bg-accent"
              >
                <UserRound className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm">{label}</span>
                  {sub && <span className="block truncate text-xs text-muted-foreground">{sub}</span>}
                </span>
              </button>
            </li>
          );
        })}
        {!found.isLoading && list.length === 0 && <li className="px-2 py-2 text-sm text-muted-foreground">{t("linkNoContacts")}</li>}
      </ul>
    </Dialog>
  );
}

/**
 * Menu items for a person in chats (a chat row's or a sender's menu): Link to
 * contact…, or when linked the contact's name to change it, Unlink and Send
 * mail (when the contact has an address); and the dialog they open. Nothing
 * without `userId`.
 */
export function usePersonLinkItems(userId: string | null | undefined, name: string): { items: NavMenuItem[]; dialog: ReactNode } {
  const t = useTranslations("chat");
  const links = useChatLinks(!!userId);
  const set = useSetChatLink();
  const [open, setOpen] = useState(false);
  const current = linkOf(links.data, userId);
  const items = useMemo<NavMenuItem[]>(() => {
    if (!userId) return [];
    if (!current) {
      return [{ key: "link-contact", label: t("linkToContact"), icon: <UserRound className="size-4 shrink-0" aria-hidden />, onSelect: () => setOpen(true) }];
    }
    const out: NavMenuItem[] = [
      { key: "link-contact", label: t("linkedTo", { name: current.name }), icon: <UserRound className="size-4 shrink-0" aria-hidden />, onSelect: () => setOpen(true) },
    ];
    if (current.email) {
      out.push({
        key: "link-mail",
        label: t("sendMailTo", { name: current.name }),
        icon: <Mail className="size-4 shrink-0" aria-hidden />,
        onSelect: () => {
          useComposeStore.getState().openCompose();
          useComposeStore.setState({ to: current.name === current.email ? current.email : `${current.name} <${current.email}>` });
        },
      });
    }
    out.push({
      key: "link-remove",
      label: t("unlinkContact"),
      icon: <Unlink className="size-4 shrink-0" aria-hidden />,
      onSelect: () => set.mutate({ userId, contactId: null }, { onError: (err) => toast.error(t("linkFailed", { error: err.message })) }),
    });
    return out;
  }, [userId, current, set, t]);
  const dialog = open && userId ? <LinkContactDialog userId={userId} name={name} onClose={() => setOpen(false)} /> : null;
  return { items, dialog };
}
