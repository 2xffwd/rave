"use client";

import { BellOff, BellRing } from "lucide-react";
import { Button } from "@/components/ui/button";
import { mutedKey, useMutedMessages, useUnmuteNow } from "@/hooks/useMute";
import { useFollowUpFor, useRemoveFollowUp } from "@/hooks/useFollowUps";
import { formatSnoozeTime } from "@/lib/snooze";
import { useTranslations } from "@/lib/i18n";

const ROW = "flex shrink-0 items-center gap-2 border-b border-border bg-muted/50 px-4 py-2";

/**
 * Notes above the open message: its follow-up reminder (waiting, or back
 * without a reply) and a muted conversation, each with the way out.
 */
export function ConversationNotes({ folder, uid }: { folder: string; uid: number }) {
  const tf = useTranslations("followUp");
  const tm = useTranslations("mute");
  const followUp = useFollowUpFor(folder, uid);
  const removeFollowUp = useRemoveFollowUp();
  const mutedThread = useMutedMessages().get(mutedKey(folder, uid));
  const unmuteNow = useUnmuteNow();

  return (
    <>
      {followUp && (
        <div className={ROW} data-testid="follow-up-note">
          <BellRing className="size-4 shrink-0 text-muted-foreground" />
          <span className="flex-1 text-xs text-muted-foreground">
            {followUp.returned_at
              ? tf("noteBack", { days: followUp.days })
              : tf("noteWaiting", { time: followUp.remind_at ? formatSnoozeTime(new Date(followUp.remind_at)) : "" })}
          </span>
          <Button variant="outline" size="sm" className="h-6 text-xs" onClick={() => removeFollowUp(followUp)}>
            {followUp.returned_at ? tf("dismiss") : tf("cancelReminder")}
          </Button>
        </div>
      )}
      {mutedThread && (
        <div className={ROW} data-testid="muted-note">
          <BellOff className="size-4 shrink-0 text-muted-foreground" />
          <span className="flex-1 text-xs text-muted-foreground">{tm("banner")}</span>
          <Button variant="outline" size="sm" className="h-6 text-xs" onClick={() => unmuteNow({ threadIds: [mutedThread] })}>
            {tm("unmute")}
          </Button>
        </div>
      )}
    </>
  );
}
