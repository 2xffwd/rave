"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Download } from "lucide-react";
import { Button } from "@/components/ui/button";
import { apiDownload } from "@/lib/api";
import { useTranslations } from "@/lib/i18n";
import type { CsvField, CsvMapping, CsvMappingNeeded } from "@/types/contact";

/** The fields a column can be, in the order the mapping step offers them. */
export const CSV_FIELDS: CsvField[] = ["ignore", "name", "first_name", "last_name", "email", "phone", "company", "notes", "groups", "birthday"];

/** A field's name in `contacts.csvMapping.fields`. */
const FIELD_KEYS = {
  ignore: "ignore",
  name: "name",
  first_name: "firstName",
  last_name: "lastName",
  email: "email",
  phone: "phone",
  company: "company",
  notes: "notes",
  groups: "groups",
  birthday: "birthday",
} as const satisfies Record<CsvField, string>;

/** Whether a mapping reads anything to know a contact by: a name, an address or a phone number. */
export function canImport(columns: CsvField[]): boolean {
  return columns.some((c) => c === "name" || c === "first_name" || c === "last_name" || c === "email" || c === "phone");
}

/** The rows the mapping step shows: the first row is a contact too when it is no header. */
export function previewRows(needed: CsvMappingNeeded, header: boolean): string[][] {
  return header ? needed.preview : [needed.columns, ...needed.preview];
}

export type ExportFormat = "vcf" | "csv";

/** Where an export is downloaded from: all contacts, or a group's members. */
export function exportPath(format: ExportFormat, groupId?: string | null): string {
  const q = new URLSearchParams();
  if (format === "csv") q.set("format", "csv");
  if (groupId) q.set("group", groupId);
  const s = q.toString();
  return s ? `/contacts/export?${s}` : "/contacts/export";
}

/** Export: a menu of the formats, for all contacts and (with a group chosen) for the group. */
export function ExportMenu({ group }: { group?: { id: string; name: string } | null }) {
  const t = useTranslations("contacts");
  const [open, setOpen] = useState<{ x: number; y: number } | null>(null);
  const menu = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    menu.current?.querySelector<HTMLButtonElement>("button")?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(null);
    };
    const onDown = (e: MouseEvent | TouchEvent) => {
      if (menu.current && !menu.current.contains(e.target as Node)) setOpen(null);
    };
    window.addEventListener("keydown", onKey);
    document.addEventListener("mousedown", onDown);
    document.addEventListener("touchstart", onDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("touchstart", onDown);
    };
  }, [open]);

  const download = (format: ExportFormat, groupId?: string) => {
    setOpen(null);
    apiDownload(exportPath(format, groupId), `contacts.${format}`).catch(() => {});
  };
  const item = "flex w-full items-center rounded-md px-3 py-1.5 text-left text-sm text-foreground hover:bg-accent focus:bg-accent focus:outline-none";
  const section = (label: string, groupId?: string) => (
    <div role="group" aria-label={label}>
      <div className="truncate px-3 pb-0.5 pt-1.5 text-xs font-medium text-muted-foreground">{label}</div>
      <button type="button" role="menuitem" className={item} onClick={() => download("vcf", groupId)}>
        {t("export.vcf")}
      </button>
      <button type="button" role="menuitem" className={item} onClick={() => download("csv", groupId)}>
        {t("export.csv")}
      </button>
    </div>
  );

  return (
    <>
      <Button
        variant="ghost"
        size="icon-sm"
        title={t("exportMenu")}
        aria-label={t("exportMenu")}
        aria-haspopup="menu"
        aria-expanded={!!open}
        onClick={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          setOpen(open ? null : { x: r.left, y: r.bottom + 4 });
        }}
      >
        <Download className="size-4" />
      </Button>
      {open &&
        createPortal(
          <div
            ref={menu}
            role="menu"
            aria-label={t("exportMenu")}
            style={{ left: Math.max(4, Math.min(open.x, (typeof window === "undefined" ? open.x : window.innerWidth) - 252)), top: open.y }}
            className="fixed z-50 w-60 rounded-lg border border-border bg-background p-1 shadow-lg"
          >
            {section(t("export.all"))}
            {group && section(t("export.group", { name: group.name }), group.id)}
          </div>,
          document.body,
        )}
    </>
  );
}

const selectClass =
  "h-8 w-full min-w-28 rounded-md border border-input bg-background px-1.5 text-xs text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30";

/**
 * The import's mapping step, for a CSV file whose layout Rave does not
 * know: what each column holds (starting from the columns Rave recognised),
 * with the first rows to see by, and whether the first row is a header.
 */
export function CsvMappingDialog({
  needed,
  fileName,
  pending,
  onImport,
  onClose,
}: {
  needed: CsvMappingNeeded;
  fileName: string;
  pending: boolean;
  onImport: (mapping: CsvMapping) => void;
  onClose: () => void;
}) {
  const t = useTranslations("contacts.csvMapping");
  const tc = useTranslations("common");
  const [columns, setColumns] = useState<CsvField[]>(() => needed.columns.map((_, i) => needed.suggested.columns[i] ?? "ignore"));
  const [header, setHeader] = useState(needed.suggested.header);
  const rows = useMemo(() => previewRows(needed, header), [needed, header]);
  const ok = canImport(columns);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center p-4">
      <div className="fixed inset-0 bg-black/50" onClick={onClose} />
      <div role="dialog" aria-modal="true" aria-labelledby="csv-mapping-title" className="relative z-10 flex max-h-full w-full max-w-3xl flex-col rounded-lg border border-border bg-card p-6 shadow-lg">
        <h2 id="csv-mapping-title" className="text-lg font-semibold text-foreground">
          {t("title")}
        </h2>
        <p className="mt-1 text-sm text-muted-foreground">{t("intro", { file: fileName })}</p>
        <label className="mt-3 flex items-center gap-2 text-sm text-foreground">
          <input type="checkbox" checked={header} onChange={(e) => setHeader(e.target.checked)} />
          {t("header")}
        </label>
        <div className="mt-3 min-h-0 overflow-auto rounded-md border border-border">
          <table className="w-full border-collapse text-xs">
            <thead>
              <tr>
                {needed.columns.map((name, i) => {
                  const label = header && name.trim() ? name : t("column", { n: i + 1 });
                  return (
                    <th key={i} className="border-b border-border bg-muted/40 p-1.5 text-left align-top font-medium text-foreground">
                      <div className="mb-1 truncate" title={label}>
                        {label}
                      </div>
                      <select
                        aria-label={label}
                        value={columns[i]}
                        onChange={(e) => setColumns((c) => c.map((v, j) => (j === i ? (e.target.value as CsvField) : v)))}
                        className={selectClass}
                      >
                        {CSV_FIELDS.map((f) => (
                          <option key={f} value={f}>
                            {t(`fields.${FIELD_KEYS[f]}`)}
                          </option>
                        ))}
                      </select>
                    </th>
                  );
                })}
              </tr>
            </thead>
            <tbody>
              {rows.map((row, r) => (
                <tr key={r} className="border-b border-border last:border-0">
                  {needed.columns.map((_, i) => (
                    <td key={i} className={columns[i] === "ignore" ? "max-w-48 truncate p-1.5 text-muted-foreground/60" : "max-w-48 truncate p-1.5 text-foreground"} title={row[i] ?? ""}>
                      {row[i] ?? ""}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <p className="mt-2 text-xs text-muted-foreground">{t("rows", { count: needed.rows + (header ? 0 : 1) })}</p>
        {!ok && <p className="mt-1 text-xs text-destructive">{t("needs")}</p>}
        <div className="mt-4 flex justify-end gap-2">
          <Button type="button" variant="outline" size="sm" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="button" size="sm" disabled={!ok || pending} onClick={() => onImport({ columns, header })}>
            {t("import")}
          </Button>
        </div>
      </div>
    </div>
  );
}
