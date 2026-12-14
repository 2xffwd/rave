"use client";

import { useMemo, useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Loader2, Mail } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { Label } from "@/components/ui/label";
import { defaultTaskList, rememberTaskList, useCreateTask, useTaskLists } from "@/hooks/useTasks";
import { resolveFolderId } from "@/lib/folders";
import { useTranslations } from "@/lib/i18n";
import { useUiStore, type MakeTaskTarget } from "@/stores/useUiStore";

const fieldClass =
  "h-9 w-full rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30";

function MakeTaskForm({ target, onClose }: { target: MakeTaskTarget; onClose: () => void }) {
  const t = useTranslations("tasks");
  const tc = useTranslations("common");
  const qc = useQueryClient();
  const { data } = useTaskLists();
  const lists = useMemo(() => (data?.lists ?? []).filter((l) => l.can_write), [data]);
  const [title, setTitle] = useState(target.subject.trim());
  const [due, setDue] = useState("");
  const [listId, setListId] = useState<number | null>(null);
  const create = useCreateTask();
  const chosen = listId ?? defaultTaskList(lists)?.id ?? null;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!title.trim() || chosen === null) return;
    let folderId: string;
    try {
      folderId = resolveFolderId(qc, target.folder);
    } catch {
      toast.error(t("mailUnknown"));
      return;
    }
    rememberTaskList(chosen);
    create.mutate(
      {
        list_id: chosen,
        title: title.trim(),
        ...(due ? { due, due_all_day: true } : {}),
        mail: { folder_id: folderId, uid: target.uid },
      },
      {
        onSuccess: (task) => {
          onClose();
          toast.success(t("created"), {
            action: {
              label: t("show"),
              onClick: () => {
                const ui = useUiStore.getState();
                ui.setTaskSelection(task.list_id, task.id);
                ui.setViewMode("tasks");
              },
            },
          });
        },
      },
    );
  };

  return (
    <Dialog
      title={t("makeTask")}
      onClose={onClose}
      className="bg-card"
      footer={
        <>
          <Button type="button" variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="make-task-form" disabled={!title.trim() || chosen === null || create.isPending}>
            {create.isPending && <Loader2 className="size-4 animate-spin" />}
            {t("makeTask")}
          </Button>
        </>
      }
    >
      <form id="make-task-form" onSubmit={submit} className="space-y-3">
        <div className="space-y-1">
          <Label htmlFor="make-task-name">{t("title")}</Label>
          <Input id="make-task-name" autoFocus value={title} maxLength={1000} onChange={(e) => setTitle(e.target.value)} />
        </div>
        <div className="flex flex-wrap gap-2">
          <div className="min-w-36 flex-1 space-y-1">
            <Label htmlFor="make-task-due">{t("due")}</Label>
            <DateTimeField id="make-task-due" dateOnly value={due} onChange={setDue} />
          </div>
          <div className="min-w-36 flex-1 space-y-1">
            <Label htmlFor="make-task-list">{t("list")}</Label>
            <select
              id="make-task-list"
              className={fieldClass}
              value={chosen === null ? "" : String(chosen)}
              onChange={(e) => setListId(Number(e.target.value))}
            >
              {lists.map((l) => (
                <option key={l.id} value={String(l.id)}>
                  {l.account ? `${l.name} · ${l.account}` : l.name}
                </option>
              ))}
            </select>
          </div>
        </div>
        <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <Mail className="size-3.5" />
          {t("linksBack")}
        </p>
      </form>
    </Dialog>
  );
}

/** "Make task" from an email (reading pane button, phone menu, Shift+T): mounted once with the mail view. */
export function MakeTaskDialog() {
  const target = useUiStore((s) => s.makeTaskFor);
  const setTarget = useUiStore((s) => s.setMakeTaskFor);
  if (!target) return null;
  return <MakeTaskForm key={`${target.folder}|${target.uid}`} target={target} onClose={() => setTarget(null)} />;
}
