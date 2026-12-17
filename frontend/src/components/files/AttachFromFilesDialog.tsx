"use client";

import { useState } from "react";
import { ChevronRight, Home, Loader2, Search } from "lucide-react";
import { Dialog } from "@/components/ui/Dialog";
import { Button } from "@/components/ui/button";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { useFileList, useFileSearch } from "@/hooks/useFiles";
import { apiFile } from "@/lib/api";
import { MAX_ATTACHMENT_BYTES } from "@/lib/draftUpload";
import { MAX_CHAT_UPLOAD } from "@/lib/chatMedia";
import { formatFileSize } from "@/lib/i18n/format";
import { translate, useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useImmichAccount } from "@/hooks/useImmich";
import { useServerCapability } from "@/hooks/usePgp";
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

/** Whether a file of My files can be sent to a chat (this server's chat limit; the room's own is checked when it is staged). */
export function chatSendable(entry: FileEntry): boolean {
  return entry.kind === "file" && entry.size <= MAX_CHAT_UPLOAD;
}

/** A file of My files as a `File` to send to a chat, its bytes as they are, named as in Files. */
export async function fileForChat(entry: FileEntry): Promise<File> {
  if (!chatSendable(entry)) throw new Error(translate("errors.server")("attachmentTooLarge", { detail: entry.name }));
  const f = await apiFile(`/files/${entry.id}/content`);
  return new File([f], entry.name, { type: entry.mime || f.type });
}

/** A HEIC/HEIF picture (iPhone photos): inserted as the server's JPEG of it (capability `heic_preview`). */
function isHeicFile(entry: Pick<FileEntry, "mime" | "name">): boolean {
  return /^image\/hei[cf](-sequence)?$/i.test(entry.mime) || /\.(heic|heif|hif)$/i.test(entry.name);
}

/** A Photoshop file: inserted as the server's JPEG of its composite image (every build). */
function isPsdFile(entry: Pick<FileEntry, "mime" | "name">): boolean {
  return /^image\/(vnd\.adobe\.photoshop|x-photoshop|psd)$/i.test(entry.mime) || /\.(psd|psb|psdt)$/i.test(entry.name);
}

/** Pictures every browser shows, inserted from their own bytes. */
export function isWebImage(entry: Pick<FileEntry, "mime" | "name">): boolean {
  return /^image\/(png|jpeg|gif|webp)$/i.test(entry.mime) || (!entry.mime.startsWith("image/") && /\.(png|jpe?g|gif|webp)$/i.test(entry.name));
}

/**
 * Whether a file of My files can go into a mail's body as a picture
 * (Insert image → From Files): PNG, JPEG, GIF and WebP within the
 * attachment limit, and HEIC (`heicPreview`) and Photoshop files of any
 * size, as their JPEG preview.
 */
export function insertableImage(entry: FileEntry, heicPreview: boolean): boolean {
  if (entry.kind !== "file") return false;
  if (isPsdFile(entry)) return true;
  if (isHeicFile(entry)) return heicPreview;
  return isWebImage(entry) && attachable(entry);
}

/**
 * A picture of My files as a `File` to insert in a mail's body: its bytes,
 * or for HEIC and Photoshop files the server's JPEG preview. The composer
 * then shrinks it as it does a picture from the computer.
 */
export async function fileImageForInserting(entry: FileEntry): Promise<File> {
  if (isHeicFile(entry) || isPsdFile(entry)) {
    const f = await apiFile(`/files/${entry.id}/preview.jpg`);
    return new File([f], `${entry.name.replace(/\.[^.]+$/, "") || "image"}.jpg`, { type: "image/jpeg" });
  }
  const f = await fileForAttaching(entry);
  if (f.type.startsWith("image/")) return f;
  // Stored without a picture type: the name's ending says which.
  const ext = /\.(png|gif|webp)$/i.exec(entry.name)?.[1].toLowerCase() ?? "jpeg";
  return new File([f], f.name, { type: `image/${ext}` });
}

/**
 * *Attach from Files* over the composer: files of My files picked in their
 * folders or found by the search (several, from several folders), given
 * to `onAttach` to go on the draft like any other attachment. With an
 * Immich server connected (and a key that may download), an *Immich* tab
 * picks photos there (`onAttachImmich`). With `onInsertLinks` (public
 * links on), *Insert links* gives the picked files to it instead (#118):
 * files over the attachment limit can then be picked too.
 *
 * With `mode="insertImages"` (Insert image in the editor) it picks pictures
 * only, one or more, and the button says *Insert*; `onAttach` and
 * `onAttachImmich` then get what to insert. `tab` opens it on My files or
 * Immich, and `filesTab={false}` leaves My files out.
 *
 * With `mode="chat"` (the chat composer's "+") any file up to the chat
 * limit can be picked, and on the Immich tab photos only (their preview is
 * sent; videos are not offered, with a hint saying so).
 *
 * With `mode="note"` (Notes' *Insert from Files*) any file of any size can
 * be picked (the server shares its bytes with the note, nothing is sent
 * again): *Attach* gives them to `onAttach`, *Link to the file* to
 * `onLinkFiles` (a link that follows the file's later changes).
 */
export function AttachFromFilesDialog({
  onAttach,
  onAttachImmich,
  onInsertLinks,
  onLinkFiles,
  onClose,
  mode = "attach",
  tab: initialTab = "files",
  filesTab = true,
}: {
  onAttach: (files: FileEntry[]) => void;
  onAttachImmich?: (assets: ImmichAsset[]) => void;
  onInsertLinks?: (files: FileEntry[]) => void;
  onLinkFiles?: (files: FileEntry[]) => void;
  onClose: () => void;
  mode?: "attach" | "insertImages" | "chat" | "note";
  tab?: "files" | "immich";
  filesTab?: boolean;
}) {
  const t = useTranslations("files");
  const inserting = mode === "insertImages";
  const chat = mode === "chat";
  const note = mode === "note";
  const limit = chat ? MAX_CHAT_UPLOAD : MAX_ATTACHMENT_BYTES;
  const fits = chat ? chatSendable : attachable;
  const heicPreview = useServerCapability("heic_preview", false);
  const immich = useImmichAccount();
  const immichOn = !note && !!onAttachImmich && !!immich.data?.account?.can_download;
  const [tab, setTab] = useState<"files" | "immich">(filesTab ? initialTab : "immich");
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

  const pickable = (f: FileEntry) =>
    note ? f.kind === "file" : inserting ? insertableImage(f, heicPreview) : fits(f) || (!chat && !!onInsertLinks);
  const allAttachable = note || [...picked.values()].every(inserting ? (f: FileEntry) => insertableImage(f, heicPreview) : fits);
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
      title={inserting ? t("insertImages") : note ? t("insertInNote") : t("attachFromFiles")}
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
          {note && onLinkFiles && (
            <Button
              variant="outline"
              disabled={picked.size === 0}
              onClick={() => onLinkFiles([...picked.values()])}
              title={t("linkToFileHint")}
              data-testid="attach-from-files-link-live"
            >
              {t("linkToFile", { count: picked.size })}
            </Button>
          )}
          {onInsertLinks && !inserting && !chat && !note && tab === "files" && (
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
            {inserting ? t("insertCount", { count }) : t("attachCount", { count })}
          </Button>
        </>
      }
    >
      {immichOn && filesTab && (
        <div role="tablist" aria-label={inserting ? t("insertImages") : t("attachFromFiles")} className="flex gap-1 border-b border-border">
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
      {tab === "immich" && (immichOn || !filesTab) ? (
        <>
          {chat && <p className="text-xs text-muted-foreground" data-testid="immich-chat-hint">{t("immich.chatPhotosOnly")}</p>}
          <ImmichPicker picked={pickedImmich} onToggle={toggleImmich} imagesOnly={inserting || chat} />
        </>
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
                        {note
                          ? null
                          : inserting
                          ? !pickable(f) && ` · ${isWebImage(f) ? t("tooLargeToAttach", { max: formatFileSize(MAX_ATTACHMENT_BYTES) }) : t("notAPicture")}`
                          : !fits(f) && ` · ${onInsertLinks && !chat ? t("share.tooLargeLinkOnly") : t("tooLargeToAttach", { max: formatFileSize(limit) })}`}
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
