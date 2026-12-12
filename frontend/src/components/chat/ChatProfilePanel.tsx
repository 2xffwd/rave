"use client";

import { createContext, useCallback, useState } from "react";
import { AtSign, Copy, Loader2, Mail, MessageSquare, Phone, Unlink, UserRound, X } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { ResizeHandle } from "@/components/shared/ResizeHandle";
import { useChatProfile } from "@/hooks/useChat";
import { linkOf, useChatLinks, useSetChatLink } from "@/hooks/useChatLinks";
import { useIsMobile } from "@/hooks/useIsMobile";
import { networkName } from "@/lib/chat";
import { copyText } from "@/lib/clipboard";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useComposeStore } from "@/stores/useComposeStore";
import { useUiStore } from "@/stores/useUiStore";
import { ChatAvatar } from "./ChatAvatar";
import { LinkContactDialog } from "./ContactLink";
import { NetworkIcon } from "./NetworkIcon";

/** Who a profile panel is for, with what the timeline already knows of them (shown while it loads). */
export interface ProfileTarget {
  userId: string;
  name: string;
  avatar: string | null | undefined;
}

/**
 * What a click on a sender does in a room (or its thread panel): their
 * picture opens the profile panel, their name mentions them in the
 * composer that is in front.
 */
export interface SenderActions {
  openProfile: (target: ProfileTarget) => void;
  mention: (userId: string, name: string) => void;
}

export const SenderContext = createContext<SenderActions | null>(null);

/** Copy a Matrix ID, with a toast either way. */
export async function copyMatrixId(userId: string, done: string, failed: string) {
  if (await copyText(userId)) toast.success(done);
  else toast.error(failed);
}

/**
 * A network identifier as a bridge gives it (`tel:+46…`, `mailto:…`, or
 * another scheme): what to show and whether it is a phone number or an
 * address.
 */
export function identifierShown(id: string): { kind: "phone" | "email" | "other"; value: string } {
  const m = /^([a-z][a-z0-9+.-]*):(.+)$/i.exec(id.trim());
  if (!m) return { kind: "other", value: id.trim() };
  const scheme = m[1].toLowerCase();
  if (scheme === "tel") return { kind: "phone", value: m[2] };
  if (scheme === "mailto") return { kind: "email", value: m[2] };
  return { kind: "other", value: m[2] };
}

/** The panel's width: at least 300 px, at most 60 % of the window (as the thread panel's, whose width it shares). */
function clampWidth(w: number): number {
  const max = typeof window === "undefined" ? 800 : window.innerWidth * 0.6;
  return Math.round(Math.max(300, Math.min(w, max)));
}

/** A labelled row of the panel. */
function Row({ label, children, testId }: { label: string; children: React.ReactNode; testId?: string }) {
  return (
    <div className="px-4 py-2" data-testid={testId}>
      <dt className="text-xs font-medium text-muted-foreground">{label}</dt>
      <dd className="mt-0.5 min-w-0 text-sm">{children}</dd>
    </div>
  );
}

/**
 * A person's profile beside the room (as Element's): picture, name, Matrix
 * ID to copy, the network and what the bridge says they are there, the
 * linked contact, and Send message / Mention. Over the room on a phone.
 */
export function ChatProfilePanel({
  room,
  target,
  onClose,
  onOpenChat,
  onMention,
}: {
  room: string;
  target: ProfileTarget;
  onClose: () => void;
  /** Open (or start) the one-to-one chat with them. */
  onOpenChat: (userId: string, name: string) => void;
  onMention: (userId: string, name: string) => void;
}) {
  const t = useTranslations("chat");
  const mobile = useIsMobile();
  const q = useChatProfile(room, target.userId);
  const p = q.data;
  const name = p?.name || target.name || target.userId;
  const avatar = p ? p.avatar : target.avatar;
  const links = useChatLinks();
  const set = useSetChatLink();
  const contact = linkOf(links.data, target.userId);
  const [linking, setLinking] = useState(false);
  const width = useUiStore((s) => s.chatThreadWidth);
  const setWidth = useUiStore((s) => s.setChatThreadWidth);
  const shownWidth = clampWidth(width);
  const getWidth = useCallback(() => shownWidth, [shownWidth]);
  const resize = useCallback((w: number) => setWidth(clampWidth(w)), [setWidth]);
  const own = p?.own === true;
  const bot = p?.bot === true;
  const canAct = !own && !bot;

  const openContact = () => {
    if (!contact) return;
    useUiStore.getState().setContactFocus(contact.contact_id);
    useUiStore.getState().setViewMode("contacts");
  };
  const mailContact = () => {
    if (!contact?.email) return;
    useComposeStore.getState().openCompose();
    useComposeStore.setState({ to: contact.name === contact.email ? contact.email : `${contact.name} <${contact.email}>` });
  };

  return (
    <>
      {!mobile && <ResizeHandle reverse getSize={getWidth} setSize={resize} />}
      <aside
        aria-label={t("profileOf", { name })}
        data-testid="chat-profile"
        className={cn("flex min-h-0 flex-col bg-background", mobile ? "absolute inset-0 z-20" : "shrink-0 border-l border-border")}
        style={mobile ? undefined : { width: shownWidth }}
        onKeyDown={(e) => {
          // Not for Escape in the link dialog (a portal, whose keys bubble here).
          if (e.key === "Escape" && !linking && !e.defaultPrevented) {
            e.preventDefault();
            onClose();
          }
        }}
      >
        <div className="flex items-center gap-2 border-b border-border px-3 py-2">
          <h3 className="min-w-0 flex-1 truncate text-sm font-semibold">{t("profile")}</h3>
          <Button variant="ghost" size="icon" aria-label={t("closeProfile")} title={t("closeProfile")} onClick={onClose} autoFocus={!mobile} data-testid="chat-profile-close">
            <X className="size-4" />
          </Button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto pb-4">
          <div className="flex flex-col items-center gap-2 px-4 pb-3 pt-5 text-center">
            <ChatAvatar avatar={avatar} name={name} seed={target.userId} className="size-24 text-3xl" testId="chat-profile-avatar" />
            <h4 className="max-w-full break-words text-lg font-semibold" data-testid="chat-profile-name">
              {name}
            </h4>
            {own && <p className="text-xs text-muted-foreground">{t("profileYou")}</p>}
            {bot && <p className="text-xs text-muted-foreground">{t("profileBot")}</p>}
            {p && p.membership !== "join" && !own && (
              <p className="text-xs text-muted-foreground" data-testid="chat-profile-membership">
                {p.membership === "invite" ? t("profileInvited") : t("profileLeft")}
              </p>
            )}
            {canAct && (
              <div className="mt-1 flex flex-wrap justify-center gap-2">
                <Button size="sm" onClick={() => onOpenChat(target.userId, name)} data-testid="chat-profile-message">
                  <MessageSquare className="size-4" aria-hidden />
                  {t("sendMessage")}
                </Button>
                <Button size="sm" variant="outline" onClick={() => onMention(target.userId, name)} data-testid="chat-profile-mention">
                  <AtSign className="size-4" aria-hidden />
                  {t("mentionAction")}
                </Button>
              </div>
            )}
          </div>
          <dl className="border-t border-border pt-1">
            <Row label={t("matrixId")}>
              <div className="flex items-center gap-1">
                <span className="min-w-0 flex-1 break-all font-mono text-xs" data-testid="chat-profile-id">
                  {target.userId}
                </span>
                <Button
                  variant="ghost"
                  size="icon"
                  className="size-7 shrink-0"
                  aria-label={t("copyMatrixId")}
                  title={t("copyMatrixId")}
                  onClick={() => void copyMatrixId(target.userId, t("matrixIdCopied"), t("copyFailed"))}
                  data-testid="chat-profile-copy-id"
                >
                  <Copy className="size-3.5" />
                </Button>
              </div>
            </Row>
            {p?.network && (
              <Row label={t("profileNetwork")} testId="chat-profile-network">
                <span className="flex items-center gap-1.5">
                  <NetworkIcon network={p.network} />
                  <span>{p.network === "matrix" ? `${networkName("matrix")} · ${p.server}` : networkName(p.network)}</span>
                </span>
                {p.bridge?.name && p.bridge.name !== networkName(p.network) && (
                  <span className="mt-0.5 block text-xs text-muted-foreground">{t("profileBridgedBy", { bridge: p.bridge.name })}</span>
                )}
              </Row>
            )}
            {p && p.identifiers.length > 0 && (
              <Row label={t("profileOnNetwork", { network: networkName(p.network) })} testId="chat-profile-identifiers">
                <ul className="space-y-0.5">
                  {p.identifiers.map((id) => {
                    const s = identifierShown(id);
                    const Icon = s.kind === "phone" ? Phone : s.kind === "email" ? Mail : UserRound;
                    return (
                      <li key={id} className="flex items-center gap-1.5">
                        <Icon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                        <span className="min-w-0 select-all break-all">{s.value}</span>
                      </li>
                    );
                  })}
                </ul>
              </Row>
            )}
            {q.isLoading && (
              <div className="flex justify-center py-2">
                <Loader2 className="size-4 animate-spin text-muted-foreground" aria-hidden />
              </div>
            )}
            {q.isError && <p className="px-4 py-2 text-xs text-muted-foreground">{t("profileLoadFailed")}</p>}
            {!own && (
              <Row label={t("profileContact")} testId="chat-profile-contact">
                {contact ? (
                  <div className="flex flex-col items-start gap-1">
                    <button type="button" onClick={openContact} className="flex items-center gap-1.5 text-left font-medium hover:underline" data-testid="chat-profile-open-contact">
                      <UserRound className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                      <span className="min-w-0 truncate">{contact.name}</span>
                    </button>
                    <div className="flex flex-wrap gap-1">
                      {contact.email && (
                        <Button variant="ghost" size="sm" onClick={mailContact}>
                          <Mail className="size-4" aria-hidden />
                          {t("sendMailTo", { name: contact.name })}
                        </Button>
                      )}
                      <Button variant="ghost" size="sm" onClick={() => setLinking(true)}>
                        <UserRound className="size-4" aria-hidden />
                        {t("profileChangeContact")}
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={set.isPending}
                        onClick={() =>
                          set.mutate({ userId: target.userId, contactId: null }, { onError: (err) => toast.error(t("linkFailed", { error: err.message })) })
                        }
                        data-testid="chat-profile-unlink"
                      >
                        <Unlink className="size-4" aria-hidden />
                        {t("unlinkContact")}
                      </Button>
                    </div>
                  </div>
                ) : (
                  <Button variant="outline" size="sm" className="mt-0.5" onClick={() => setLinking(true)} data-testid="chat-profile-link">
                    <UserRound className="size-4" aria-hidden />
                    {t("linkToContact")}
                  </Button>
                )}
              </Row>
            )}
          </dl>
        </div>
      </aside>
      {linking && <LinkContactDialog userId={target.userId} name={name} onClose={() => setLinking(false)} />}
    </>
  );
}
