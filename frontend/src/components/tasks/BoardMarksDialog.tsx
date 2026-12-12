"use client";

import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { Loader2, Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { useRelease, useSaveLabels, useSaveMilestones } from "@/hooks/useBoardMarks";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Board, BoardLabelInput, BoardMilestoneInput, LabelColor, TaskList } from "@/types/task";
import { LABEL_COLORS, MAX_LABELS, MAX_MILESTONES, MAX_NAME_CHARS, chipClass, releasedCards, sortedMilestones, swatchClass } from "./marks";

const fieldClass =
  "h-9 rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30";

/** A modal sheet as the board's other dialogs are (Escape and the backdrop close it). */
function Sheet({ title, onClose, children, testId }: { title: string; onClose: () => void; children: ReactNode; testId: string }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="fixed inset-0 z-50 flex items-end justify-center sm:items-center" data-testid={testId}>
      <div className="fixed inset-0 bg-black/50" onClick={onClose} />
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={`${testId}-title`}
        className="relative z-10 flex max-h-[90dvh] w-full max-w-lg flex-col rounded-t-lg border border-border bg-card p-5 shadow-lg sm:rounded-lg"
      >
        <h2 id={`${testId}-title`} className="text-base font-semibold">
          {title}
        </h2>
        {children}
      </div>
    </div>
  );
}

/** Names must differ in more than case (as the server checks). */
function clash(names: string[]): boolean {
  const seen = new Set<string>();
  for (const n of names.map((x) => x.trim().toLowerCase())) {
    if (!n) continue;
    if (seen.has(n)) return true;
    seen.add(n);
  }
  return false;
}

interface LabelRow extends BoardLabelInput {
  key: string;
}

interface MilestoneRow extends BoardMilestoneInput {
  key: string;
}

/**
 * The board's labels (name and colour) and milestones (name, date, open or
 * released). Removing one takes it off the cards. On a shared board only
 * its managers open this.
 */
export function BoardMarksDialog({ board, list, onClose }: { board: Board; list: TaskList; onClose: () => void }) {
  const t = useTranslations("tasks.marks");
  const tc = useTranslations("common");
  const saveLabels = useSaveLabels(list.id);
  const saveMilestones = useSaveMilestones(list.id);
  const [labels, setLabels] = useState<LabelRow[]>(() => (board.labels ?? []).map((l) => ({ key: l.id, id: l.id, name: l.name, color: l.color })));
  const [milestones, setMilestones] = useState<MilestoneRow[]>(() =>
    sortedMilestones(board.milestones).map((m) => ({ key: m.id, id: m.id, name: m.name, date: m.date ?? "", state: m.state })),
  );
  const [next, setNext] = useState(1);
  const labelsBad = labels.some((l) => !l.name.trim()) || clash(labels.map((l) => l.name));
  const milestonesBad = milestones.some((m) => !m.name.trim()) || clash(milestones.map((m) => m.name));
  const busy = saveLabels.isPending || saveMilestones.isPending;
  const newKey = () => {
    setNext((n) => n + 1);
    return `new-${next}`;
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (labelsBad || milestonesBad) return;
    try {
      await saveLabels.mutateAsync(labels.map((l) => ({ ...(l.id ? { id: l.id } : {}), name: l.name.trim(), color: l.color })));
      await saveMilestones.mutateAsync(milestones.map((m) => ({ ...(m.id ? { id: m.id } : {}), name: m.name.trim(), date: m.date || null, state: m.state })));
      onClose();
    } catch {
      // Told by the mutation's toast; the dialog stays open.
    }
  };

  const setLabel = (i: number, p: Partial<LabelRow>) => setLabels((rs) => rs.map((r, j) => (j === i ? { ...r, ...p } : r)));
  const setMilestone = (i: number, p: Partial<MilestoneRow>) => setMilestones((rs) => rs.map((r, j) => (j === i ? { ...r, ...p } : r)));

  return (
    <Sheet title={t("editTitle")} onClose={onClose} testId="board-marks">
      <p className="mt-1 text-xs text-muted-foreground">{list.kind === "google" ? t("hintGoogle") : list.kind === "matrix" ? t("hintShared") : t("hintCategories")}</p>
      <form onSubmit={(e) => void submit(e)} className="mt-3 flex min-h-0 flex-col gap-3 overflow-y-auto">
        <fieldset className="space-y-2">
          <legend className="text-sm font-medium">{t("labels")}</legend>
          {labels.length === 0 && <p className="text-xs text-muted-foreground">{t("noLabels")}</p>}
          <ul className="space-y-2" data-testid="board-marks-labels">
            {labels.map((l, i) => (
              <li key={l.key} className="flex flex-wrap items-center gap-1.5">
                <Input
                  aria-label={t("labelName")}
                  placeholder={t("labelName")}
                  value={l.name}
                  maxLength={MAX_NAME_CHARS}
                  onChange={(e) => setLabel(i, { name: e.target.value })}
                  className="h-9 min-w-32 flex-1"
                />
                <span role="radiogroup" aria-label={t("colorOf", { name: l.name || t("labelName") })} className="flex flex-wrap gap-1">
                  {LABEL_COLORS.map((c: LabelColor) => (
                    <button
                      key={c}
                      type="button"
                      role="radio"
                      aria-checked={l.color === c}
                      aria-label={t(`colors.${c}`)}
                      title={t(`colors.${c}`)}
                      onClick={() => setLabel(i, { color: c })}
                      className={cn("size-5 rounded-full ring-offset-2 ring-offset-card", swatchClass(c), l.color === c && "ring-2 ring-ring")}
                    />
                  ))}
                </span>
                <span className={cn("max-w-24 truncate rounded px-1.5 py-0.5 text-[10px] font-medium", chipClass(l.color))} aria-hidden>
                  {l.name || "…"}
                </span>
                <Button type="button" variant="ghost" size="icon" aria-label={t("removeLabel", { name: l.name })} onClick={() => setLabels((rs) => rs.filter((_, j) => j !== i))}>
                  <Trash2 className="size-4" />
                </Button>
              </li>
            ))}
          </ul>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={labels.length >= MAX_LABELS}
            onClick={() => setLabels((rs) => [...rs, { key: newKey(), name: "", color: LABEL_COLORS[(rs.length + 1) % LABEL_COLORS.length] }])}
          >
            <Plus className="size-4" />
            {t("addLabel")}
          </Button>
        </fieldset>
        <fieldset className="space-y-2">
          <legend className="text-sm font-medium">{t("milestones")}</legend>
          {milestones.length === 0 && <p className="text-xs text-muted-foreground">{t("noMilestones")}</p>}
          <ul className="space-y-2" data-testid="board-marks-milestones">
            {milestones.map((m, i) => (
              <li key={m.key} className="flex flex-wrap items-center gap-1.5">
                <Input
                  aria-label={t("milestoneName")}
                  placeholder={t("milestoneName")}
                  value={m.name}
                  maxLength={MAX_NAME_CHARS}
                  onChange={(e) => setMilestone(i, { name: e.target.value })}
                  className="h-9 min-w-24 flex-1"
                />
                <DateTimeField dateOnly ariaLabel={t("milestoneDate", { name: m.name })} value={m.date ?? ""} onChange={(v) => setMilestone(i, { date: v })} className="w-36" />
                <select
                  aria-label={t("milestoneState", { name: m.name })}
                  className={fieldClass}
                  value={m.state}
                  onChange={(e) => setMilestone(i, { state: e.target.value === "released" ? "released" : "open" })}
                >
                  <option value="open">{t("stateOpen")}</option>
                  <option value="released">{t("stateReleased")}</option>
                </select>
                <Button type="button" variant="ghost" size="icon" aria-label={t("removeMilestone", { name: m.name })} onClick={() => setMilestones((rs) => rs.filter((_, j) => j !== i))}>
                  <Trash2 className="size-4" />
                </Button>
              </li>
            ))}
          </ul>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={milestones.length >= MAX_MILESTONES}
            onClick={() => setMilestones((rs) => [...rs, { key: newKey(), name: "", date: "", state: "open" }])}
          >
            <Plus className="size-4" />
            {t("addMilestone")}
          </Button>
        </fieldset>
        <p className="text-xs text-muted-foreground">{labelsBad || milestonesBad ? t("namesNeeded") : t("removedHint")}</p>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" disabled={labelsBad || milestonesBad || busy}>
            {busy && <Loader2 className="size-4 animate-spin" />}
            {tc("save")}
          </Button>
        </div>
      </form>
    </Sheet>
  );
}

/** Today in the browser's zone, as YYYY-MM-DD. */
function today(): string {
  const d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

/**
 * *Archive done as release…*: every card in the Done column with this
 * milestone or none gets the milestone (an open one, or a new name) and is
 * archived; cards of another milestone stay. The milestone is marked
 * released on the date.
 */
export function ReleaseDialog({ board, onClose }: { board: Board; onClose: () => void }) {
  const t = useTranslations("tasks.marks");
  const tc = useTranslations("common");
  const release = useRelease(board.list_id);
  const open = sortedMilestones(board.milestones).filter((m) => m.state === "open");
  const [name, setName] = useState(open[0]?.name ?? "");
  const [date, setDate] = useState(today());
  const known = (board.milestones ?? []).find((m) => m.name.trim().toLowerCase() === name.trim().toLowerCase());
  // Every card in Done that goes (also those a filter hides), as the server counts them.
  const { cards, others } = releasedCards(board, known?.id);
  const count = cards.length;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    release.mutate({ milestone: known?.id ?? name.trim(), date: date || undefined }, { onSuccess: onClose });
  };
  return (
    <Sheet title={t("releaseTitle")} onClose={onClose} testId="board-release">
      <p className="mt-1 text-xs text-muted-foreground" data-testid="board-release-hint">
        {t("releaseHint", { count })}
        {others > 0 && <> {t("releaseOthers", { count: others })}</>}
      </p>
      <form onSubmit={submit} className="mt-3 flex flex-col gap-3">
        <label className="space-y-1 text-sm">
          <span className="font-medium">{t("milestone")}</span>
          <Input list="release-milestones" value={name} maxLength={MAX_NAME_CHARS} onChange={(e) => setName(e.target.value)} placeholder={t("releaseName")} autoFocus />
          <datalist id="release-milestones">
            {open.map((m) => (
              <option key={m.id} value={m.name} />
            ))}
          </datalist>
        </label>
        <p className="text-xs text-muted-foreground">{name.trim() && !known ? t("releaseNew", { name: name.trim() }) : known?.state === "released" ? t("releaseAgain", { name: known.name }) : " "}</p>
        <div className="space-y-1 text-sm">
          <span className="font-medium">{t("releaseDate")}</span>
          <DateTimeField dateOnly ariaLabel={t("releaseDate")} value={date} onChange={setDate} />
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" disabled={!name.trim() || release.isPending} data-testid="board-release-submit">
            {release.isPending && <Loader2 className="size-4 animate-spin" />}
            {t("releaseButton", { count })}
          </Button>
        </div>
      </form>
    </Sheet>
  );
}
