"use client";

import { useState } from "react";
import { ChevronRight, Home, Loader2, Search } from "lucide-react";
import { Dialog } from "@/components/ui/Dialog";
import { Button } from "@/components/ui/button";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { useFileList, useFileSearch } from "@/hooks/useFiles";
import { apiFile } from "@/lib/api";
import { MAX_ATTACHMENT_BYTES } from "@/lib/draftUpload";
import { formatFileSize } from "@/lib/i18n/format";
import { translate, useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useImmichAccount } from "@/hooks/useImmich";
import type { FileEntry, ImmichAsset } from "@/types/files";
import { FileTypeIcon, LoadMore, fileDate, fileSize } from "./parts";
import { ImmichPicker } from "./ImmichPicker";

/** Whether a file of My files can go on a draft (the server's limit per attachment). */
export function attachable(entry: FileEntry): boolean {
  return entry.size <= MAX_ATTACHMENT_BYTES;
}

/**
 * A file of My files as a `File` to attach (its bytes fetched), named as it
 * is in Files. One over the attachment limit is refused before anything is
 * fetched.
 */
export async function fileForAttaching(entry: FileEntry): Promise<File> {
  if (!attachable(entry)) throw new Error(translate("errors.server")("attachmentTooLarge", { detail: entry.name }));
  const f = await apiFile(`/files/${entry.id}/content`);
  return new File([f], entry.name, { type: entry.mime || f.type });
}

/**
 * *Attach from Files* over the composer: files of My files picked in their
 * folders or found by the search (several, from several folders), given
 * to `onAttach` to go on the draft like any other attachment. With an
 * Immich server connected (and a key that may download), an *Immich* tab
 * picks photos there (`onAttachImmich`). With `onInsertLinks` (public
 * links on), *Insert links* gives the picked files to it instead (#118):
 * files over the attachment limit can then be picked too.
 */
export function AttachFromFilesDialog({
  onAttach,
  onAttachImmich,
  onInsertLinks,
  onClose,
}: {
  onAttach: (files: FileEntry[]) => void;
  onAttachImmich?: (assets: ImmichAsset[]) => void;
  onInsertLinks?: (files: FileEntry[]) => void;
  onClose: () => void;
}) {
  const t = useTranslations("files");
  const immich = useImmichAccount();
  const immichOn = !!onAttachImmich && !!immich.data?.account?.can_download;
  const [tab, setTab] = useState<"files" | "immich">("files");
  const [pickedImmich, setPickedImmich] = useState<Map<string, ImmichAsset>>(new Map());
  const toggleImmich = (a: ImmichAsset) =>
    setPickedImmich((m) => {
      const next = new Map(m);
      if (next.has(a.id)) next.delete(a.id);
      else next.set(a.id, a);
      return next;
    });
  const tc = useTranslations("common");
  const [at, setAt] = useState<number | null>(null);
  const [text, setText] = useState("");
  const q = useDebouncedValue(text.trim(), 300);
  const searching = q !== "";
  const list = useFileList(at, "name", "asc", !searching);
  const found = useFileSearch(q, searching);
  const paged = searching ? found : list;
  const items = paged.data?.items ?? [];
  const loading = searching ? found.isLoading : list.isLoading;
  const path = list.data?.path ?? [];
  const [picked, setPicked] = useState<Map<number, FileEntry>>(new Map());

  const pickable = (f: FileEntry) => attachable(f) || !!onInsertLinks;
  const allAttachable = [...picked.values()].every(attachable);
  const toggle = (f: FileEntry) =>
    setPicked((m) => {
      const next = new Map(m);
      if (next.has(f.id)) next.delete(f.id);
      else next.set(f.id, f);
      return next;
    });

  const count = tab === "immich" ? pickedImmich.size : picked.size;

  return (
    <Dialog
      title={t("attachFromFiles")}
      onClose={onClose}
      size="lg"
      testId="attach-from-files"
      bodyClassName="flex min-h-0 flex-col gap-2"
      // Over the composer (z-50 too): this one on top.
      className="z-[60]"
      overlayClassName="z-[60]"
      footer={
        <>
          <span className="mr-auto self-center text-sm text-muted-foreground" aria-live="polite">
            {count > 0 ? t("selected", { count }) : ""}
          </span>
          <Button variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          {onInsertLinks && tab === "files" && (
            <Button
              variant="outline"
              disabled={picked.size === 0}
              onClick={() => onInsertLinks([...picked.values()])}
              title={t("share.insertLinksHint")}
              data-testid="attach-from-files-links"
            >
              {t("share.insertLinks", { count: picked.size })}
            </Button>
          )}
          <Button
            disabled={count === 0 || (tab === "files" && !allAttachable)}
            onClick={() => (tab === "immich" ? onAttachImmich?.([...pickedImmich.values()]) : onAttach([...picked.values()]))}
            data-testid="attach-from-files-confirm"
          >
            {t("attachCount", { count })}
          </Button>
        </>
      }
    >
      {immichOn && (
        <div role="tablist" aria-label={t("attachFromFiles")} className="flex gap-1 border-b border-border">
          {(["files", "immich"] as const).map((k) => (
            <button
              key={k}
              type="button"
              role="tab"
              aria-selected={tab === k}
              onClick={() => setTab(k)}
              className={cn("-mb-px border-b-2 px-3 py-1.5 text-sm", tab === k ? "border-primary font-medium" : "border-transparent text-muted-foreground hover:text-foreground")}
            >
              {k === "files" ? t("myFiles") : t("immich.place")}
            </button>
          ))}
        </div>
      )}
      {tab === "immich" && immichOn ? (
        <ImmichPicker picked={pickedImmich} onToggle={toggleImmich} />
      ) : (
      <>
      <div className="flex items-center gap-2 rounded-md border border-border px-2">
        <Search className="size-4 text-muted-foreground" aria-hidden />
        <input
          type="search"
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={t("search.placeholder")}
          aria-label={t("search.label")}
          className="h-9 min-w-0 flex-1 bg-transparent text-sm outline-none"
        />
      </div>
      {!searching && (
        <nav aria-label={t("path")} className="flex min-w-0 flex-wrap items-center gap-0.5 text-sm">
          <button type="button" onClick={() => setAt(null)} className={cn("inline-flex items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent", at === null && "font-semibold")}>
            <Home className="size-3.5" aria-hidden />
            {t("myFiles")}
          </button>
          {path.map((c) => (
            <span key={c.id} className="inline-flex items-center gap-0.5">
              <ChevronRight className="size-3.5 text-muted-foreground" aria-hidden />
              <button type="button" onClick={() => setAt(c.id)} className="max-w-40 truncate rounded px-1.5 py-0.5 hover:bg-accent">
                {c.name}
              </button>
            </span>
          ))}
        </nav>
      )}
      <div className="min-h-48 flex-1 overflow-y-auto rounded-md border border-border">
        {loading ? (
          <div className="flex justify-center p-6">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        ) : items.length === 0 ? (
          <p className="p-6 text-center text-sm text-muted-foreground">{searching ? t("noResults") : t("emptyFolderShort")}</p>
        ) : (
          <ul className="divide-y divide-border">
            {items.map((f) =>
              f.kind === "folder" ? (
                <li key={f.id}>
                  <button
                    type="button"
                    onClick={() => {
                      setText("");
                      setAt(f.id);
                    }}
                    className="flex w-full items-center gap-2.5 px-3 py-2 text-left text-sm hover:bg-accent"
                  >
                    <FileTypeIcon type="folder" />
                    <span className="min-w-0 flex-1 truncate">{f.name}</span>
                    <ChevronRight className="size-3.5 text-muted-foreground" aria-hidden />
                  </button>
                </li>
              ) : (
                <li key={f.id}>
                  <label className={cn("flex items-center gap-2.5 px-3 py-2 text-sm", pickable(f) ? "cursor-pointer hover:bg-accent" : "opacity-60")}>
                    <input
                      type="checkbox"
                      className="size-4 accent-primary"
                      checked={picked.has(f.id)}
                      disabled={!pickable(f)}
                      onChange={() => toggle(f)}
                    />
                    <FileTypeIcon type={f.file_type} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate">{f.name}</span>
                      <span className="block truncate text-xs text-muted-foreground">
                        {fileSize(f.size)} · {fileDate(f.modified_at)}
                        {searching && f.path ? ` · ${f.path}` : ""}
                        {!attachable(f) && ` · ${onInsertLinks ? t("share.tooLargeLinkOnly") : t("tooLargeToAttach", { max: formatFileSize(MAX_ATTACHMENT_BYTES) })}`}
                      </span>
                    </span>
                  </label>
                </li>
              ),
            )}
          </ul>
        )}
        {!loading && items.length > 0 && paged.data && (
          <LoadMore
            shown={items.length}
            total={paged.data.total}
            hasMore={!!paged.hasNextPage}
            loading={paged.isFetchingNextPage}
            onMore={() => void paged.fetchNextPage()}
          />
        )}
      </div>
      </>
      )}
    </Dialog>
  );
}
