"use client";

import { useState } from "react";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { needsTrash, useCleanup, type CleanupPlan, type FetchAccount, type MirrorPlan, type MoveBlocked } from "@/hooks/useFetchAccounts";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { TrashFolderPicker } from "./TrashFolder";

export const SUGGESTED_DAYS = 7;

function blockedKey(blocked: MoveBlocked) {
  return blocked === "no_move" ? "blockedNoMove" : blocked === "trash_missing" ? "blockedTrashMissing" : "blockedNoTrash";
}

/**
 * Preview / run of a cleanup at the source, and the deletions here that go
 * at the source on the next run ("delete at the source too"). With only
 * the latter on, only the preview is offered: they go by themselves.
 */
export function CleanupPanel({ account }: { account: FetchAccount }) {
  const t = useTranslations("settings.otherAccounts");
  const cleanup = useCleanup();
  // A plan is for the trash folder picked when it was made: picking another
  // makes it stale.
  const [shown, setPlan] = useState<{ plan: CleanupPlan; trash: string | null } | null>(null);
  const plan = shown && shown.trash === (account.trash_folder ?? null) ? shown.plan : null;
  // A plan blocked for want of a trash folder offers to pick one, unless the
  // card does already (`showTrashPicker`).
  const offerTrash =
    !account.trash_folder && !needsTrash(account.mirror_blocked) && (needsTrash(plan?.blocked) || needsTrash(plan?.mirror?.blocked));
  const keep = account.cleanup_days ?? SUGGESTED_DAYS;
  const byAge = account.cleanup_days != null;

  const run = async (execute: boolean) => {
    if (execute && !(await confirmDialog({ message: t("confirmCleanup", { days: keep, name: account.name }), confirmLabel: t("cleanupNow"), destructive: true }))) return;
    cleanup.mutate(
      { id: account.id, days: keep, execute, mirrorOnly: !byAge },
      {
        onSuccess: (p) => {
          setPlan({ plan: p, trash: account.trash_folder ?? null });
          if (execute) toast.success(t("cleanedUp", { count: p.moved }));
        },
        onError: (e) => toast.error(errorMessage(e)),
      },
    );
  };

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap gap-2">
        <Button type="button" size="sm" variant="outline" onClick={() => void run(false)} disabled={cleanup.isPending}>
          {cleanup.isPending && <Loader2 className="size-4 animate-spin" />}
          {t(byAge ? "preview" : "mirrorPreview")}
        </Button>
        {byAge && (
          <Button type="button" size="sm" variant="outline" onClick={() => void run(true)} disabled={cleanup.isPending}>
            {t("cleanupNow")}
          </Button>
        )}
      </div>
      {plan?.mirror && <MirrorSummary plan={plan.mirror} />}
      {plan && byAge && plan.blocked && (
        <p className="text-xs text-amber-700 dark:text-amber-400" data-testid="cleanup-plan" role="status">
          {t(blockedKey(plan.blocked))}
        </p>
      )}
      {offerTrash && <TrashFolderPicker account={account} />}
      {plan && byAge && !plan.blocked && (
        <div className="space-y-1 text-xs text-muted-foreground" data-testid="cleanup-plan">
          <p>
            {plan.moved > 0
              ? t("planMoved", { count: plan.moved, trash: plan.trash ?? "" })
              : t("planToTrash", {
                  count: plan.by_ledger + plan.by_local + (plan.by_deleted ?? 0),
                  trash: plan.trash ?? "",
                  days: keep,
                })}{" "}
            {t("planWhy", { fetched: plan.by_ledger, here: plan.by_local })}
            {(plan.by_deleted ?? 0) > 0 && <> {t("planDeleted", { count: plan.by_deleted ?? 0 })}</>}
          </p>
          <p>{t("planKept", { count: plan.kept })}</p>
          {plan.not_delivered > 0 && <p>{t("planNotDelivered", { count: plan.not_delivered })}</p>}
          {(plan.missing_here ?? 0) > 0 && <p>{t("planMissingHere", { count: plan.missing_here ?? 0 })}</p>}
          {plan.capped && <p>{t("planCapped")}</p>}
          {plan.kept_examples.length > 0 && (
            <ul className="max-h-40 list-disc overflow-y-auto pl-5">
              {plan.kept_examples.map((m, i) => (
                <li key={i}>
                  {m.subject || t("noSubject")} — {m.from} ({m.folder}):{" "}
                  {m.reason === "not_delivered"
                    ? t("keptNotDelivered", { reason: m.detail ?? "" })
                    : m.reason === "different"
                      ? t("keptDifferent")
                      : m.reason === "missing_here"
                        ? t("keptMissingHere")
                        : m.reason === "deleted_elsewhere"
                          ? t("keptDeletedElsewhere")
                          : m.reason === "imported"
                            ? t("keptImported")
                            : t("keptNotHere")}
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}

/** The deletions here that go (or went) at the source. */
function MirrorSummary({ plan }: { plan: MirrorPlan }) {
  const t = useTranslations("settings.otherAccounts");
  const count = plan.deleted + plan.trashed;
  if (plan.blocked) {
    return (
      <p className="text-xs text-amber-700 dark:text-amber-400" data-testid="mirror-plan" role="status">
        {t(plan.blocked === "no_move" ? "mirrorBlockedNoMove" : plan.blocked === "trash_missing" ? "mirrorBlockedTrashMissing" : "mirrorBlockedNoTrash")}
      </p>
    );
  }
  return (
    <div className="space-y-1 text-xs text-muted-foreground" data-testid="mirror-plan">
      <p>
        {plan.moved > 0
          ? t("mirrorMoved", { count: plan.moved, trash: plan.trash ?? "" })
          : t("mirrorToTrash", { count, trash: plan.trash ?? "" })}
        {count > 0 && <> {t("mirrorWhy", { deleted: plan.deleted, trashed: plan.trashed })}</>}
      </p>
      {plan.gone > 0 && <p>{t("mirrorGone", { count: plan.gone })}</p>}
      {plan.different > 0 && <p>{t("mirrorDifferent", { count: plan.different })}</p>}
      {(plan.ambiguous ?? 0) > 0 && <p>{t("mirrorAmbiguous", { count: plan.ambiguous ?? 0 })}</p>}
      {plan.still_here > 0 && <p>{t("mirrorStillHere", { count: plan.still_here })}</p>}
      {plan.capped && <p>{t("mirrorCapped")}</p>}
      {plan.items.length > 0 && (
        <ul className="max-h-40 list-disc overflow-y-auto pl-5">
          {plan.items.map((m, i) => (
            <li key={i}>
              {m.subject || t("noSubject")} — {m.from}: {t(m.reason === "trash" ? "mirrorInTrash" : "mirrorDeleted")}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
