"use client";

import { useState } from "react";
import { Popover } from "radix-ui";
import { useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, Loader2, Shield, ShieldAlert, ShieldCheck, ShieldQuestion } from "lucide-react";
import { toast } from "sonner";
import { apiDelete, apiPost } from "@/lib/api";
import { resolveFolderId } from "@/lib/folders";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import type { MessageDetail } from "@/types/message";
import type { SenderTrust } from "@/types/generated/SenderTrust";
import type { MethodResult } from "@/types/generated/MethodResult";
import type { TrustWarning } from "@/types/generated/TrustWarning";

export type TrustLevel = "warning" | "verified" | "checked" | "unchecked";

/**
 * How the mark looks: a warning first; verified when DMARC passed (or, without
 * DMARC, a DKIM signature of the From domain passed); checked when a trusted
 * server reported but proved nothing; unchecked without trusted results.
 */
export function trustLevel(trust: SenderTrust, fromAddress: string): TrustLevel {
  if (trust.warnings.length > 0) return "warning";
  if (!trust.checked) return "unchecked";
  if (trust.dmarc?.result === "pass") return "verified";
  const fromDomain = fromAddress.split("@").pop()?.toLowerCase() ?? "";
  const aligned = (d: string | null) => !!d && (fromDomain === d || fromDomain.endsWith(`.${d}`));
  if (!trust.dmarc && trust.dkim.some((k) => k.result === "pass" && aligned(k.domain))) return "verified";
  return "checked";
}

const ICON = {
  warning: ShieldAlert,
  verified: ShieldCheck,
  checked: Shield,
  unchecked: ShieldQuestion,
} as const;

/** One warning as a sentence. */
export function useWarningText() {
  const t = useTranslations("reader.trust.warnings");
  return (w: TrustWarning, from: string): string => {
    switch (w.kind) {
      case "dmarc_fail":
        return w.domain ? t("dmarcFail", { domain: w.domain }) : t("dmarcFailNoDomain");
      case "name_shows_address":
        return t("nameShowsAddress", { address: w.address, from });
      case "name_matches_contact":
        return t("nameMatchesContact", { contact: w.contact, from });
      case "name_mentions_own_domain":
        return t("nameMentionsOwnDomain", { domain: w.domain, from });
      case "lookalike_domain":
        if (w.reason === "mixed_script" || !w.like) return t("mixedScript", { domain: w.domain });
        return w.reason === "homoglyph"
          ? t("homoglyph", { domain: w.domain, like: w.like })
          : t("oneEdit", { domain: w.domain, like: w.like });
    }
  };
}

/**
 * Above the message when something about the sender looks wrong: the
 * warnings in words. Only a warning; the message is shown as always.
 */
export function SenderTrustBanner({ message }: { message: MessageDetail }) {
  const t = useTranslations("reader.trust");
  const text = useWarningText();
  const warnings = message.sender_trust?.warnings ?? [];
  if (warnings.length === 0) return null;
  return (
    <div
      role="note"
      data-testid="sender-trust-banner"
      className="flex shrink-0 items-start gap-2 border-b border-border bg-amber-500/10 px-4 py-2"
    >
      <AlertTriangle className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" />
      <div className="min-w-0 flex-1 text-xs text-foreground">
        <p className="font-medium">{t("bannerTitle")}</p>
        <ul className="mt-0.5 space-y-0.5 text-muted-foreground">
          {warnings.map((w, i) => (
            <li key={i} className="break-words">
              {text(w, message.from_address)}
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

function ResultRow({ label, result }: { label: string; result: MethodResult | null | undefined }) {
  const t = useTranslations("reader.trust");
  const outcome = result?.result;
  return (
    <div className="flex items-baseline justify-between gap-3 text-xs">
      <span className="text-muted-foreground">{label}</span>
      <span
        className={cn(
          "text-right font-medium break-all",
          outcome === "pass" && "text-emerald-600 dark:text-emerald-400",
          (outcome === "fail" || outcome === "permerror") && "text-destructive",
          outcome === "softfail" && "text-amber-600 dark:text-amber-400",
        )}
      >
        {outcome ? t(`outcome.${outcome}`) : t("outcome.missing")}
        {result?.domain && <span className="font-normal text-muted-foreground"> · {result.domain}</span>}
      </span>
    </div>
  );
}

/**
 * The small shield on the From line: how far the sender is checked, with the
 * details (DKIM, SPF, DMARC, who checked them, the warnings) on click.
 * Nothing for the user's own mail.
 */
export function SenderTrustMark({ message }: { message: MessageDetail }) {
  const t = useTranslations("reader.trust");
  const text = useWarningText();
  const queryClient = useQueryClient();
  const shouldAnimate = useUiStore((s) => s.effectiveAnimationMode) !== "off";
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const trust = message.sender_trust;
  if (!trust) return null;

  const level = trustLevel(trust, message.from_address);
  const Icon = ICON[level];
  const label = t(`mark.${level}`);
  const server = trust.authserv_id ?? trust.via_account ?? "";
  const checkedBy = trust.authserv_id
    ? t("checkedBy", { server: trust.authserv_id })
    : t("checkedByAccount", { account: trust.via_account ?? "" });
  const trustedBy =
    trust.trusted_by === "admin"
      ? t("trustedAdmin")
      : trust.trusted_by === "provider"
        ? t("trustedProvider", { account: trust.via_account ?? "" })
        : trust.trusted_by === "user"
          ? t("trustedUser")
          : null;

  const change = async (trustIt: boolean) => {
    setBusy(true);
    try {
      const path = `/messages/${encodeURIComponent(resolveFolderId(queryClient, message.folder_name))}/${message.uid}/sender-trust`;
      if (trustIt) await apiPost<SenderTrust | null>(path, {});
      else await apiDelete<SenderTrust | null>(path);
      toast.success(trustIt ? t("trusted", { server }) : t("untrusted", { server }));
      // Other open messages from the same server follow.
      void queryClient.invalidateQueries({ queryKey: ["message"] });
    } catch (e) {
      toast.error(t("saveFailed", { error: (e as Error).message }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger asChild>
        <button
          type="button"
          aria-label={label}
          title={label}
          data-testid="sender-trust-mark"
          data-level={level}
          className={cn(
            "flex size-7 shrink-0 items-center justify-center rounded-md hover:bg-accent active:bg-accent/70",
            level === "warning" && "text-amber-600 dark:text-amber-400",
            level === "verified" && "text-emerald-600 dark:text-emerald-400",
            (level === "checked" || level === "unchecked") && "text-muted-foreground",
          )}
        >
          <Icon className="size-4" />
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          className={cn(
            "z-50 w-80 max-w-[calc(100vw-1rem)] rounded-lg border border-border bg-background p-3 shadow-lg",
            shouldAnimate &&
              "duration-150 data-[state=open]:animate-in data-[state=open]:fade-in-0 data-[state=open]:zoom-in-95 data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=closed]:zoom-out-95",
          )}
          side="bottom"
          align="end"
          sideOffset={6}
          collisionPadding={8}
        >
          <p className="text-sm font-medium">{t("title")}</p>

          {trust.warnings.length > 0 && (
            <ul className="mt-2 space-y-1 rounded-md bg-amber-500/10 p-2 text-xs">
              {trust.warnings.map((w, i) => (
                <li key={i} className="flex gap-1.5 break-words">
                  <AlertTriangle className="mt-0.5 size-3 shrink-0 text-amber-600 dark:text-amber-400" />
                  <span>{text(w, message.from_address)}</span>
                </li>
              ))}
            </ul>
          )}

          {trust.checked ? (
            <div className="mt-2 space-y-1">
              <ResultRow label={t("dmarc")} result={trust.dmarc} />
              {trust.dkim.length === 0 ? (
                <ResultRow label={t("dkim")} result={null} />
              ) : (
                trust.dkim.map((k, i) => <ResultRow key={i} label={t("dkim")} result={k} />)
              )}
              <ResultRow label={t("spf")} result={trust.spf} />
              <p className="pt-1 text-xs text-muted-foreground break-words">
                {checkedBy}
                {trustedBy && ` · ${trustedBy}`}
              </p>
            </div>
          ) : (
            <p className="mt-2 text-xs text-muted-foreground">{t("notChecked")}</p>
          )}

          {!trust.checked && trust.candidate && (
            <div className="mt-2 space-y-2 border-t border-border pt-2">
              <p className="text-xs text-muted-foreground break-words">
                {trust.via_account
                  ? t("candidateAccount", { server: trust.candidate, account: trust.via_account })
                  : t("candidateDirect", { server: trust.candidate })}
              </p>
              <button
                type="button"
                disabled={busy}
                onClick={() => void change(true)}
                className="inline-flex items-center gap-1 rounded-md border border-border px-2 py-1 text-xs font-medium hover:bg-accent disabled:opacity-60"
              >
                {busy && <Loader2 className="size-3 animate-spin" />}
                {t("trustButton", { server: trust.candidate })}
              </button>
            </div>
          )}

          {trust.checked && trust.trusted_by === "user" && (
            <div className="mt-2 border-t border-border pt-2">
              <button
                type="button"
                disabled={busy}
                onClick={() => void change(false)}
                className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-60"
              >
                {busy && <Loader2 className="size-3 animate-spin" />}
                {t("untrustButton", { server })}
              </button>
            </div>
          )}

          <p className="mt-2 text-[11px] text-muted-foreground/80">{t("neverBlocked")}</p>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}
