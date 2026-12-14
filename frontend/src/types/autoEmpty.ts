/** Empty Trash and Junk automatically (GET/PUT /api/settings/auto-empty). */

/** The periods offered, in days; null is off. */
export const AUTO_EMPTY_DAYS = [7, 14, 30, 60, 90] as const;

export type AutoEmptyKind = "trash" | "junk";

/** What counted as a message's age: when it was put in the folder, or its received date. */
export type AutoEmptyBasis = "saved" | "date";

/** What the daily job did with one folder last time. */
export interface AutoEmptyRun {
  kind: AutoEmptyKind;
  folder: string | null;
  status: "ok" | "missing" | "ambiguous" | "unsafe" | "failed";
  removed: number;
  by: AutoEmptyBasis | null;
  error: string | null;
}

export interface AutoEmptySettings {
  trash_days: number | null;
  junk_days: number | null;
  /** Unix seconds of the last run, null before the first. */
  last_run_at: number | null;
  last_result: AutoEmptyRun[];
}

/** One folder of a preview: how many messages would go right away. */
export interface AutoEmptyPreviewFolder {
  kind: AutoEmptyKind;
  days: number;
  folder: string | null;
  status: "ok" | "missing" | "ambiguous" | "failed";
  count: number;
  by: AutoEmptyBasis | null;
  error: string | null;
  /** The cutoff day (YYYY-MM-DD), sent back when saving the change. */
  cutoff: string;
}

/** A change of the periods (PUT): the stored ones it was made from, and the cutoff of each folder's preview. */
export type AutoEmptyUpdate = {
  trash_days: number | null;
  junk_days: number | null;
  was: { trash_days: number | null; junk_days: number | null };
  previewed: { trash?: string; junk?: string };
};
