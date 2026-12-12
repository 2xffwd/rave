"use client";

import { useState } from "react";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { usePickTrashFolder, useTrashChoices, type FetchAccount } from "@/hooks/useFetchAccounts";
import { errorMessage } from "@/lib/apiErrors";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { useTranslations } from "@/lib/i18n";
import { selectClass } from "../SettingsUi";

/**
 * The trash at the source, for a server that marks no folder as its trash:
 * without one nothing is moved there (mail is never deleted outright). The
 * user picks one of its folders (likely trash folders first) and confirms;
 * a folder the server marks itself always wins, and then nothing is offered.
 */
export function TrashFolderPicker({ account }: { account: FetchAccount }) {
  const t = useTranslations("settings.otherAccounts.trashPick");
  const tc = useTranslations("common");
  const [open, setOpen] = useState(false);
  const [choice, setChoice] = useState("");
  const choices = useTrashChoices(account.id, open);
  const pick = usePickTrashFolder();
  const picked = account.trash_folder ?? null;
  const missing = account.mirror_blocked === "trash_missing";

  const save = async (folder: string | null) => {
    if (folder) {
      const ok = await confirmDialog({
        title: t("confirmTitle"),
        message: t("confirmMessage", { folder: decodeImapUtf7(folder), name: account.name }),
        confirmLabel: t("confirmButton"),
      });
      if (!ok) return;
    }
    pick.mutate(
      { id: account.id, folder },
      {
        onSuccess: () => {
          toast.success(folder ? t("picked", { folder: decodeImapUtf7(folder) }) : t("forgotten"));
          setOpen(false);
          setChoice("");
        },
        onError: (e) => toast.error(errorMessage(e)),
      },
    );
  };

  const data = choices.data;
  const likely = data?.folders.filter((f) => f.likely) ?? [];
  const other = data?.folders.filter((f) => !f.likely) ?? [];
  const selected = choice || likely[0]?.name || "";

  return (
    <div className="space-y-2 text-xs" data-testid="trash-folder">
      {picked ? (
        <p className={missing ? "text-amber-700 dark:text-amber-400" : "text-muted-foreground"} role={missing ? "status" : undefined}>
          {t(missing ? "pickedMissing" : "pickedNote", { folder: decodeImapUtf7(picked) })}
        </p>
      ) : (
        <p className="text-muted-foreground">{t("intro")}</p>
      )}
      {!open && (
        <div className="flex flex-wrap gap-2">
          <Button type="button" size="sm" variant="outline" onClick={() => setOpen(true)} disabled={pick.isPending}>
            {t(picked ? "change" : "choose")}
          </Button>
          {picked && (
            <Button type="button" size="sm" variant="ghost" onClick={() => void save(null)} disabled={pick.isPending}>
              {t("forget")}
            </Button>
          )}
        </div>
      )}
      {open && choices.isPending && (
        <p className="flex items-center gap-2 text-muted-foreground">
          <Loader2 className="size-4 animate-spin" />
          {t("loading")}
        </p>
      )}
      {open && choices.isError && <p className="text-destructive">{errorMessage(choices.error)}</p>}
      {open && data?.marked && (
        <p className="text-muted-foreground" data-testid="trash-marked">
          {t("marked", { folder: decodeImapUtf7(data.marked) })}
        </p>
      )}
      {open && data && !data.marked && data.folders.length === 0 && <p className="text-muted-foreground">{t("noFolders")}</p>}
      {open && data && !data.marked && data.folders.length > 0 && (
        <div className="flex flex-wrap items-center gap-2">
          <select
            aria-label={t("folder")}
            value={selected}
            onChange={(e) => setChoice(e.target.value)}
            disabled={pick.isPending}
            className={`${selectClass} min-w-40 py-2`}
          >
            {!likely.length && <option value="">{t("selectPrompt")}</option>}
            {likely.length > 0 && (
              <optgroup label={t("likely")}>
                {likely.map((f) => (
                  <option key={f.name} value={f.name}>
                    {decodeImapUtf7(f.name)}
                  </option>
                ))}
              </optgroup>
            )}
            {other.length > 0 && (
              <optgroup label={t("other")}>
                {other.map((f) => (
                  <option key={f.name} value={f.name}>
                    {decodeImapUtf7(f.name)}
                  </option>
                ))}
              </optgroup>
            )}
          </select>
          <Button type="button" size="sm" onClick={() => void save(selected)} disabled={!selected || pick.isPending}>
            {pick.isPending && <Loader2 className="size-4 animate-spin" />}
            {t("use")}
          </Button>
        </div>
      )}
      {open && (
        <Button type="button" size="sm" variant="ghost" onClick={() => setOpen(false)} disabled={pick.isPending}>
          {tc("cancel")}
        </Button>
      )}
    </div>
  );
}
