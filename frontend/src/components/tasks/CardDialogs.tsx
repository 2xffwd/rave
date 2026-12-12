"use client";

import type { ReactNode } from "react";
import { Dialog } from "radix-ui";
import { X } from "lucide-react";
import { useTranslations } from "@/lib/i18n";
import type { Task, TaskList } from "@/types/task";
import { SearchPicker } from "./Pickers";

/** The ⋯ menu's dialogs of the open card: Move to another list… and Make subtask of… */

function PickDialog({ title, description, onClose, children, testId }: { title: string; description: string; onClose: () => void; children: ReactNode; testId: string }) {
  const tc = useTranslations("common");
  return (
    <Dialog.Root open onOpenChange={(o) => !o && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-black/40" />
        <Dialog.Content
          className="fixed inset-x-0 bottom-0 z-50 flex max-h-[85dvh] flex-col gap-3 rounded-t-xl border border-border bg-background p-4 shadow-2xl sm:inset-x-auto sm:bottom-auto sm:left-1/2 sm:top-1/2 sm:w-[calc(100%-2rem)] sm:max-w-md sm:-translate-x-1/2 sm:-translate-y-1/2 sm:rounded-xl"
          data-testid={testId}
          // The panel's own keys are not for what is typed here.
          onKeyDown={(e) => e.stopPropagation()}
        >
          <div className="flex items-start gap-2">
            <div className="min-w-0 flex-1">
              <Dialog.Title className="text-base font-semibold">{title}</Dialog.Title>
              <Dialog.Description className="mt-1 text-xs text-muted-foreground">{description}</Dialog.Description>
            </div>
            <Dialog.Close className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground" aria-label={tc("close")}>
              <X className="size-4" />
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** Another list the user can write to, to move the task to (it leaves its subtask place behind). */
export function MoveToListDialog({ task, lists, onPick, onClose }: { task: Task; lists: TaskList[]; onPick: (list: TaskList) => void; onClose: () => void }) {
  const t = useTranslations("tasks.panel");
  const others = lists.filter((l) => l.can_write && l.id !== task.list_id);
  return (
    <PickDialog title={t("moveTitle")} description={t("moveHint")} onClose={onClose} testId="task-move-dialog">
      <SearchPicker
        label={t("searchLists")}
        items={others.map((l) => ({ id: String(l.id), label: l.name, hint: l.account ?? undefined }))}
        selected={new Set()}
        onToggle={(id) => {
          const l = others.find((x) => String(x.id) === id);
          if (l) onPick(l);
          onClose();
        }}
        empty={t("noOtherLists")}
      />
    </PickDialog>
  );
}

/** A task of the same list to make this one a subtask of (not itself, not its own subtasks, not done ones), or none. */
export function ParentDialog({ task, siblings, onPick, onClose }: { task: Task; siblings: Task[]; onPick: (parent: string | null) => void; onClose: () => void }) {
  const t = useTranslations("tasks");
  const tp = useTranslations("tasks.panel");
  const parents = siblings.filter((s) => s.id !== task.id && s.parent_id !== task.id && !s.completed);
  return (
    <PickDialog title={tp("parentTitle")} description={tp("parentHint")} onClose={onClose} testId="task-parent-dialog">
      <SearchPicker
        label={tp("searchTasks")}
        items={[
          { id: "", label: t("noParent") },
          ...parents.map((p) => ({ id: p.id, label: p.title || t("untitled"), hint: p.number ? `#${p.number}` : undefined })),
        ]}
        selected={new Set([task.parent_id ?? ""])}
        onToggle={(id) => {
          if (id !== (task.parent_id ?? "")) onPick(id || null);
          onClose();
        }}
      />
    </PickDialog>
  );
}
