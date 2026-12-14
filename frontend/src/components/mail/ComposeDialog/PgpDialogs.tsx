"use client";

import { useState } from "react";
import { Loader2, Lock, ShieldCheck } from "lucide-react";
import { AlertDialog } from "@/components/ui/AlertDialog";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import { useTranslations } from "@/lib/i18n";

/**
 * The key passphrase before a signed or encrypted send. Stacked over compose
 * (a dialog of its own, not an overlay inside it): Escape and Cancel close
 * only this, and the passphrase is gone with it.
 */
export function PgpPassphraseDialog({
  mode,
  sending,
  onSend,
  onCancel,
}: {
  mode: "sign" | "encrypt";
  sending: boolean;
  onSend: (passphrase: string) => void;
  onCancel: () => void;
}) {
  const t = useTranslations("compose");
  const tc = useTranslations("common");
  const [passphrase, setPassphrase] = useState("");
  const send = () => {
    if (passphrase && !sending) onSend(passphrase);
  };

  return (
    <Dialog
      title={
        <span className="flex items-center gap-2">
          {mode === "encrypt" ? <Lock className="size-4" aria-hidden /> : <ShieldCheck className="size-4" aria-hidden />}
          {t("pgp.title", { mode })}
        </span>
      }
      description={t("pgp.prompt", { mode })}
      onClose={onCancel}
      size="sm"
      testId="compose-pgp-passphrase"
      footer={
        <>
          <Button type="button" variant="ghost" size="sm" onClick={onCancel}>
            {tc("cancel")}
          </Button>
          <Button type="button" size="sm" onClick={send} disabled={!passphrase || sending}>
            {sending && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
            {t("pgp.send", { mode })}
          </Button>
        </>
      }
    >
      <Input
        type="password"
        autoComplete="off"
        aria-label={t("pgp.passphrase")}
        placeholder={t("pgp.passphrase")}
        value={passphrase}
        onChange={(e) => setPassphrase(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== "Enter") return;
          // Compose's own keys (send, save) don't see it as well.
          e.preventDefault();
          e.stopPropagation();
          send();
        }}
      />
    </Dialog>
  );
}

/** Some recipients have no public key: send anyway (to those who have one) or go back. */
export function MissingKeysDialog({
  recipients,
  onConfirm,
  onCancel,
}: {
  recipients: string[];
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const t = useTranslations("compose");
  return (
    <AlertDialog
      title={t("pgp.missingKeysTitle")}
      description={t("pgp.missingKeysDescription")}
      confirmLabel={t("sendAnyway")}
      onConfirm={onConfirm}
      onCancel={onCancel}
      // Enter goes back: those without a key could not read it.
      initialFocus="cancel"
      testId="compose-pgp-missing-keys"
    >
      <ul className="max-h-40 space-y-1 overflow-y-auto">
        {recipients.map((r) => (
          <li key={r} className="text-sm font-medium">
            {r}
          </li>
        ))}
      </ul>
    </AlertDialog>
  );
}
