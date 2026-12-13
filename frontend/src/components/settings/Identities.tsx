"use client";

import { useState } from "react";
import dynamic from "next/dynamic";
import { Check, Loader2, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useCreateIdentity, useDeleteIdentity, useUpdateIdentity } from "@/hooks/useIdentities";
import { errorMessage } from "@/lib/apiErrors";
import { sanitizeHtml } from "@/lib/sanitize";
import { useTranslations } from "@/lib/i18n";
import type { Identity } from "@/types/identity";
import { CheckRow, fieldLabelClass, inputClass } from "./SettingsUi";
import { confirmDialog } from "@/components/shared/ConfirmDialog";

const RichTextEditor = dynamic(() => import("@/components/mail/RichTextEditor").then((mod) => mod.RichTextEditor), {
  ssr: false,
});

const handleSignatureImageUpload = async (file: File): Promise<string | null> =>
  new Promise((resolve) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => resolve(null);
    reader.readAsDataURL(file);
  });

export interface IdentityFormData {
  email: string;
  display_name: string;
  signature_html: string;
  is_default: boolean;
  reply_to: string;
  /** Where its mail arrives (a connected account, null: the mailbox); undefined: not chosen in this form. */
  account_id?: number | null;
}

/** A choice for where an address's mail arrives. */
export interface ReceiveOption {
  /** A connected account's id; null: the mailbox. */
  id: number | null;
  label: string;
}

export const emptyIdentity: IdentityFormData = { email: "", display_name: "", signature_html: "", is_default: false, reply_to: "" };

export function identityFormData(i: Identity): IdentityFormData {
  return {
    email: i.email,
    display_name: i.display_name,
    signature_html: i.signature_html,
    is_default: i.is_default,
    reply_to: i.reply_to ?? "",
    account_id: i.account_id ?? null,
  };
}

/** Sender name, address, Reply-To and signature of one identity. */
export function IdentityForm({
  initial,
  onSave,
  onCancel,
  saving,
  fixedEmail = false,
  receiveOptions,
  onDelete,
  deleting = false,
  deleteBlocked,
}: {
  initial: IdentityFormData;
  onSave: (data: IdentityFormData) => void;
  onCancel: () => void;
  saving: boolean;
  /** The address is the connected account's own: shown, not edited. */
  fixedEmail?: boolean;
  /** With these, the form asks where the address's mail arrives (its account). */
  receiveOptions?: ReceiveOption[];
  /** An existing address that may be deleted: a Delete button beside Save. */
  onDelete?: () => void;
  deleting?: boolean;
  /** Why it cannot be deleted (the default address): the button says so instead. */
  deleteBlocked?: string;
}) {
  const [form, setForm] = useState<IdentityFormData>(initial);
  const t = useTranslations("settings.identities");
  const ta = useTranslations("settings.accounts");
  const tc = useTranslations("common");
  const set = (patch: Partial<IdentityFormData>) => setForm((f) => ({ ...f, ...patch }));

  return (
    <div className="space-y-4 rounded-lg border border-border bg-accent/30 p-4" data-testid="identity-form">
      <div className="grid gap-4 sm:grid-cols-2">
        <div>
          <label htmlFor="identity-name" className={fieldLabelClass}>
            {t("displayName")}
          </label>
          <input
            id="identity-name"
            type="text"
            value={form.display_name}
            onChange={(e) => set({ display_name: e.target.value })}
            className={inputClass}
            placeholder={t("displayNamePlaceholder")}
          />
        </div>
        <div>
          <label htmlFor="identity-email" className={fieldLabelClass}>
            {t("email")}
          </label>
          <input
            id="identity-email"
            type="email"
            value={form.email}
            readOnly={fixedEmail}
            onChange={(e) => set({ email: e.target.value })}
            className={`${inputClass} ${fixedEmail ? "bg-muted/50 text-muted-foreground" : ""}`}
            placeholder={t("emailPlaceholder")}
          />
        </div>
        {receiveOptions && (
          <div className="sm:col-span-2">
            <label htmlFor="identity-receives-in" className={fieldLabelClass}>
              {ta("colReceives")}
            </label>
            <select
              id="identity-receives-in"
              value={form.account_id == null ? "" : String(form.account_id)}
              disabled={fixedEmail}
              onChange={(e) => set({ account_id: e.target.value === "" ? null : Number(e.target.value) })}
              className={`${inputClass} ${fixedEmail ? "bg-muted/50 text-muted-foreground" : ""}`}
            >
              {receiveOptions.map((o) => (
                <option key={o.id ?? "mailbox"} value={o.id == null ? "" : String(o.id)}>
                  {o.label}
                </option>
              ))}
            </select>
          </div>
        )}
        <div className="sm:col-span-2">
          <label htmlFor="identity-reply-to" className={fieldLabelClass}>
            {t("replyTo")}
          </label>
          <input
            id="identity-reply-to"
            type="email"
            value={form.reply_to}
            onChange={(e) => set({ reply_to: e.target.value })}
            className={inputClass}
            placeholder={t("replyToPlaceholder")}
          />
        </div>
      </div>
      <div>
        <span className={fieldLabelClass}>{t("signature")}</span>
        <div className="rounded-md border border-border bg-background">
          <RichTextEditor
            content={form.signature_html}
            onChange={(html) => set({ signature_html: html })}
            onImageUpload={handleSignatureImageUpload}
            placeholder={t("signaturePlaceholder")}
            compact
          />
        </div>
        {form.signature_html && (
          <div className="mt-2">
            <span className={fieldLabelClass}>{t("preview")}</span>
            <div
              className="mail-rich prose prose-sm max-w-none rounded-md border border-border bg-background px-3 py-2 text-xs dark:prose-invert"
              dangerouslySetInnerHTML={{ __html: sanitizeHtml(form.signature_html) }}
            />
          </div>
        )}
      </div>
      <div className="rounded-md border border-border bg-background px-3">
        <CheckRow checked={form.is_default} onChange={() => set({ is_default: !form.is_default })}>
          {t("setDefault")}
        </CheckRow>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button type="button" onClick={() => onSave(form)} disabled={saving || !form.email.trim()}>
          {saving ? <Loader2 className="size-4 animate-spin" /> : <Check className="size-4" />}
          {tc("save")}
        </Button>
        <Button type="button" variant="ghost" onClick={onCancel}>
          {tc("cancel")}
        </Button>
        {onDelete && (
          <Button
            type="button"
            variant="ghost"
            className="ml-auto text-destructive hover:bg-destructive/10 hover:text-destructive aria-disabled:opacity-50"
            onClick={onDelete}
            disabled={deleting}
            aria-disabled={deleteBlocked ? true : undefined}
            title={deleteBlocked}
            aria-label={t("deleteItem", { name: initial.email })}
          >
            {deleting ? <Loader2 className="size-4 animate-spin" /> : <Trash2 className="size-4" />}
            {tc("delete")}
          </Button>
        )}
      </div>
    </div>
  );
}

/** Saving an identity (new or changed), with the usual toasts. */
export function useSaveIdentity() {
  const t = useTranslations("settings.identities");
  const create = useCreateIdentity();
  const update = useUpdateIdentity();
  const save = (id: number | null, data: IdentityFormData, accountId: number | null, done: () => void) => {
    const body = {
      email: data.email.trim(),
      display_name: data.display_name,
      signature_html: data.signature_html,
      is_default: data.is_default,
      reply_to: data.reply_to.trim(),
    };
    if (id == null) {
      create.mutate(
        { ...body, account_id: data.account_id !== undefined ? data.account_id : accountId },
        {
          onSuccess: () => {
            toast.success(t("created"));
            done();
          },
          onError: (e) => toast.error(t("createFailed", { error: errorMessage(e) })),
        },
      );
    } else {
      update.mutate(
        { id, data: data.account_id !== undefined ? { ...body, account_id: data.account_id } : body },
        {
          onSuccess: () => {
            toast.success(t("updated"));
            done();
          },
          onError: (e) => toast.error(t("updateFailed", { error: errorMessage(e) })),
        },
      );
    }
  };
  return { save, saving: create.isPending || update.isPending };
}

/**
 * Deleting an address after asking: not the default one (said why), with the
 * usual toasts. `done` runs once it is gone.
 */
export function useDeleteAddress() {
  const t = useTranslations("settings.identities");
  const tc = useTranslations("common");
  const remove = useDeleteIdentity();
  const del = async (identity: Identity, done?: () => void) => {
    if (identity.is_default) {
      toast.error(t("cannotDeleteDefault"));
      return;
    }
    if (!(await confirmDialog({ message: t("confirmDelete", { email: identity.email }), confirmLabel: tc("delete"), destructive: true }))) return;
    remove.mutate(identity.id, {
      onSuccess: () => {
        toast.success(t("deleted"));
        done?.();
      },
      onError: (e) => toast.error(t("deleteFailed", { error: errorMessage(e) })),
    });
  };
  return { del, deleting: remove.isPending };
}
