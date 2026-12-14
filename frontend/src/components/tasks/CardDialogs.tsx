"use client";

import type { ReactNode } from "react";
import { Dialog } from "@/components/ui/Dialog";
import { useTranslations } from "@/lib/i18n";
import type { Task, TaskList } from "@/types/task";
import { SearchPicker } from "./Pickers";

/** The ⋯ menu's dialogs of the open card: Move to another list… and Make subtask of… */

function PickDialog({ title, description, onClose, children, testId }: { title: string; description: string; onClose: () => void; children: ReactNode; testId: string }) {
  return (
    <Dialog
      title={title}
      description={description}
      onClose={onClose}
      testId={testId}
      bodyClassName="flex flex-col gap-3 pt-3"
      // The panel's own keys are not for what is typed here.
      onKeyDown={(e) => e.stopPropagation()}
    >
      {children}
    </Dialog>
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
