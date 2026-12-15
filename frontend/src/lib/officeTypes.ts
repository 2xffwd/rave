/**
 * Office attachments the server can preview as PDF (capability
 * `office_preview`: Gotenberg and/or rave-office's converter). Mirrors the backend's
 * `office_preview::office_extension`: content type and file name must agree.
 */

export type OfficeKind = "document" | "spreadsheet" | "presentation";

const FORMATS: { ext: string; kind: OfficeKind; types: string[] }[] = [
  { ext: "doc", kind: "document", types: ["application/msword"] },
  { ext: "docx", kind: "document", types: ["application/vnd.openxmlformats-officedocument.wordprocessingml.document"] },
  { ext: "odt", kind: "document", types: ["application/vnd.oasis.opendocument.text"] },
  { ext: "rtf", kind: "document", types: ["application/rtf", "text/rtf", "application/x-rtf", "text/richtext"] },
  { ext: "xls", kind: "spreadsheet", types: ["application/vnd.ms-excel"] },
  { ext: "xlsx", kind: "spreadsheet", types: ["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"] },
  // Lower case: the content type is compared lower-cased.
  { ext: "xlsm", kind: "spreadsheet", types: ["application/vnd.ms-excel.sheet.macroenabled.12"] },
  { ext: "xltx", kind: "spreadsheet", types: ["application/vnd.openxmlformats-officedocument.spreadsheetml.template"] },
  { ext: "xltm", kind: "spreadsheet", types: ["application/vnd.ms-excel.template.macroenabled.12"] },
  { ext: "ods", kind: "spreadsheet", types: ["application/vnd.oasis.opendocument.spreadsheet"] },
  { ext: "ppt", kind: "presentation", types: ["application/vnd.ms-powerpoint"] },
  { ext: "pptx", kind: "presentation", types: ["application/vnd.openxmlformats-officedocument.presentationml.presentation"] },
  { ext: "odp", kind: "presentation", types: ["application/vnd.oasis.opendocument.presentation"] },
];

/** Types mail programs use when they do not know better: the name decides. */
const GENERIC_TYPES = new Set([
  "application/octet-stream",
  "binary/octet-stream",
  "application/binary",
  "application/unknown",
  "application/x-unknown",
  "application/zip",
  "application/x-zip-compressed",
]);

function extensionOf(filename: string | null | undefined): string | null {
  if (!filename) return null;
  const name = filename.split(/[/\\]/).pop() ?? filename;
  const dot = name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) return null;
  return name.slice(dot + 1).toLowerCase();
}

/** The office format of an attachment, or null when it is none the server converts. */
export function officeKind(contentType: string, filename?: string | null): OfficeKind | null {
  const ct = contentType.split(";")[0].trim().toLowerCase();
  const byType = FORMATS.find((f) => f.types.includes(ct));
  const ext = extensionOf(filename);
  const byName = ext ? FORMATS.find((f) => f.ext === ext) : undefined;
  if (byType && byName) return byName.kind;
  if (byType && !ext) return byType.kind;
  if (byType) return null;
  if (byName && GENERIC_TYPES.has(ct)) return byName.kind;
  return null;
}
