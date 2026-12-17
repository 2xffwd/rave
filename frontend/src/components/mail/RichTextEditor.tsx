"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { useEditor, useEditorState, EditorContent, type AnyExtension, type Editor, type JSONContent } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import Link from "@tiptap/extension-link";
import Image from "@tiptap/extension-image";
import Placeholder from "@tiptap/extension-placeholder";
import Underline from "@tiptap/extension-underline";
import { SignatureNode } from "./SignatureNode";
import {
  Bold,
  Italic,
  Underline as UnderlineIcon,
  Link as LinkIcon,
  ImageIcon,
  List,
  ListOrdered,
  Undo,
  Redo,
  Smile,
  FileText,
  Loader2,
  Heading2,
  ListChecks,
  SquareCode,
} from "lucide-react";
import { toast } from "sonner";
import dynamic from "next/dynamic";
import { DemoLocked, LOCKED_CLASS } from "@/components/shared/DemoLocked";
import { cn } from "@/lib/utils";
import { ImageSizeDialog } from "./ImageSizeDialog";
import { ImageSourceMenu, type ImageSource } from "./ImageSourceMenu";
import { AttachFromFilesDialog, fileImageForInserting } from "@/components/files/AttachFromFilesDialog";
import { immichImageForInserting } from "@/hooks/useImmich";
import { LinkDialog } from "./LinkDialog";
import type { FileEntry, ImmichAsset } from "@/types/files";
import { TemplateMenu } from "./TemplateMenu";
import type { Template } from "@/hooks/useTemplates";
import { fillPlaceholders, templateBodyFromCompose } from "@/lib/templates";
import { removeSignatureFromBody } from "@/stores/useComposeStore";
import { useTranslations } from "@/lib/i18n";

const EmojiPicker = dynamic(() => import("./EmojiPicker").then((m) => m.EmojiPicker), { ssr: false });
import {
  IMAGE_SIZES,
  canResize,
  getImageSizePref,
  imageInfo,
  needsAsking,
  resizeImage,
  setImageSizePref,
  type ImageInfo,
  type ImageSize,
} from "@/lib/imageResize";

/**
 * Images with a display width (25/50/100 % of the message), written as an
 * inline style that mail clients understand; height follows.
 */
const SizedImage = Image.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      width: {
        default: null,
        parseHTML: (el: HTMLElement) => el.style.width || el.getAttribute("width") || null,
        renderHTML: (attrs: { width?: string | null }) =>
          attrs.width ? { style: `width: ${attrs.width}; max-width: 100%; height: auto;` } : {},
      },
    };
  },
});

const IMAGE_WIDTHS = ["25%", "50%", "100%"] as const;

/**
 * The editor as Notes use it (a note's Markdown): headings, checklists and
 * code blocks too, no underline or signature (Markdown has none), links
 * kept only where `isAllowedUri` says, and the document after each change.
 */
export interface NotesEditorOptions {
  /** What the document holds besides the editor's own (checklists, tables, colours, code). */
  extensions: AnyExtension[];
  isAllowedUri: (url: string) => boolean;
  onDoc: (doc: JSONContent) => void;
  /** Pasted HTML before the editor reads it (Notes drop a code theme's colours). */
  pasteHtml?: (html: string) => string;
  /** The editor, once made (null when it goes): Notes move the cursor into it from the title. */
  onEditor?: (editor: Editor | null) => void;
  /** The notes' own toolbar, in place of the editor's (it is given the link dialog and the picture button). */
  toolbar?: (editor: Editor, parts: NotesToolbarParts) => React.ReactNode;
}

/** What RichTextEditor lends a notes toolbar. */
export interface NotesToolbarParts {
  /** Opens the link dialog for the selection. */
  link: () => void;
  /** The Insert image button (with its menu), or null without uploads. */
  imageButton: React.ReactNode;
  /** Asks for a picture from the computer and inserts it (Notes' slash menu), or null without uploads. */
  pickImage: (() => void) | null;
}

/** A picture picked in Insert image → From Files / From Immich. */
export type PickedImage = { file: FileEntry } | { asset: ImmichAsset };

interface RichTextEditorProps {
  content: string;
  onChange: (html: string) => void;
  onImageUpload?: (file: File) => Promise<string | null>;
  /** The public demo: no uploads, so Insert image is shown disabled with why. */
  imageUploadLocked?: boolean;
  /**
   * Where else Insert image may take a picture from (Files, a connected
   * Immich): with either, the button opens a menu (From your computer /
   * From Files / From Immich). The picture fetched goes the computer's way
   * (shrunk as chosen, uploaded, inserted as an inline image).
   */
  imageSources?: { files: boolean; immich: boolean };
  /**
   * A picture picked in Files or Immich made ready by the caller instead of
   * fetched here (Notes attach it on the server): the address to insert,
   * or null when nothing is to be inserted (the caller said why).
   */
  pickedImage?: (pick: PickedImage) => Promise<string | null>;
  placeholder?: string;
  className?: string;
  compact?: boolean;
  /**
   * Compose only: shows the Templates menu (insert a canned reply at the
   * cursor, or save the body as one). `to` fills `{name}`/`{first_name}`; a
   * template's subject goes to `onSubject` when `subject` is empty.
   */
  templates?: { to: string; subject: string; onSubject: (subject: string) => void };
  /** Notes' editor (see NotesEditorOptions); mail's otherwise. */
  notes?: NotesEditorOptions;
  /** Shown above the text, scrolling with it (a note's title). */
  header?: React.ReactNode;
  /** Classes of the text's column (a note's width). */
  bodyClassName?: string;
}

export function ToolbarButton({
  onClick,
  active,
  disabled,
  title,
  children,
}: {
  onClick: () => void;
  active?: boolean;
  disabled?: boolean;
  title: string;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      onMouseDown={(e) => {
        e.preventDefault();
        onClick();
      }}
      disabled={disabled}
      title={title}
      className={cn(
        "rounded p-1.5 text-muted-foreground transition-colors hover:bg-accent active:bg-accent/70 hover:text-foreground disabled:opacity-30",
        active && "bg-accent text-foreground",
      )}
    >
      {children}
    </button>
  );
}

export function RichTextEditor({
  content,
  onChange,
  onImageUpload,
  imageUploadLocked = false,
  imageSources,
  pickedImage,
  placeholder,
  className,
  compact = false,
  templates,
  notes,
  header,
  bodyClassName,
}: RichTextEditorProps) {
  const t = useTranslations("compose.editor");
  const tCompose = useTranslations("compose");
  const imageInputRef = useRef<HTMLInputElement>(null);
  const imageAnchorRef = useRef<HTMLSpanElement>(null);
  const [imageMenuOpen, setImageMenuOpen] = useState(false);
  const [imagePicker, setImagePicker] = useState<"files" | "immich" | null>(null);
  const [fetchingImages, setFetchingImages] = useState(false);
  const imageMenu = !!imageSources && (imageSources.files || imageSources.immich);
  const [emojiOpen, setEmojiOpen] = useState(false);
  const emojiAnchorRef = useRef<HTMLSpanElement>(null);
  const [templatesOpen, setTemplatesOpen] = useState(false);
  const templatesAnchorRef = useRef<HTMLSpanElement>(null);
  const [isReady, setIsReady] = useState(false);
  const [sizePrompt, setSizePrompt] = useState<{
    file: File;
    info: ImageInfo;
    resolve: (size: ImageSize | null, remember: boolean) => void;
  } | null>(null);

  /** The file to upload: as is, shrunk to the remembered size, or as chosen in the dialog. */
  const prepareImage = useCallback(async (file: File): Promise<File | null> => {
    if (!canResize(file)) return file;
    let info: ImageInfo;
    try {
      info = await imageInfo(file);
    } catch {
      return file;
    }
    if (!needsAsking(file, info)) return file;
    let size: ImageSize | "ask" = getImageSizePref();
    if (size === "ask") {
      const picked = await new Promise<{ size: ImageSize | null; remember: boolean }>((resolve) =>
        setSizePrompt({ file, info, resolve: (s, remember) => resolve({ size: s, remember }) }),
      );
      setSizePrompt(null);
      if (!picked.size) return null;
      if (picked.remember) setImageSizePref(picked.size);
      size = picked.size;
    }
    if (size === "original") return file;
    const target = IMAGE_SIZES.find((s) => s.id === size)!;
    return resizeImage(file, target.maxSide);
  }, []);

  // The editor's paste/drop handlers are set up once; they call the latest
  // insertImageFile (defined below, once the editor exists).
  const insertImageRef = useRef<(file: File) => Promise<void>>(async () => {});
  const canUploadRef = useRef(!!onImageUpload);
  useEffect(() => {
    canUploadRef.current = !!onImageUpload;
  }, [onImageUpload]);

  /** Image files from a paste or drop go through the upload (and size choice), not into the HTML as data. */
  const takeImageFiles = (data: DataTransfer | undefined | null): boolean => {
    // Pictures as files; some sources (a screenshot tool's copy on Linux, some browsers) put the
    // picture only among the items, with `files` empty, so those are read too.
    const fromFiles = Array.from(data?.files ?? []);
    const fromItems = Array.from(data?.items ?? [])
      .filter((i) => i.kind === "file")
      .map((i) => i.getAsFile())
      .filter((f): f is File => !!f);
    const images = (fromFiles.length > 0 ? fromFiles : fromItems).filter((f) => f.type.startsWith("image/"));
    if (images.length === 0 || !canUploadRef.current) return false;
    void (async () => {
      for (const f of images) await insertImageRef.current(f);
    })();
    return true;
  };

  // The HTML values this editor recently handed to onChange (see the sync
  // effect below). Several, because a value can come back after the next
  // keystroke has already been emitted.
  const emitted = useRef<string[]>([]);
  const onDocRef = useRef(notes?.onDoc);
  useEffect(() => {
    onDocRef.current = notes?.onDoc;
  });
  // Notes' form is chosen when the editor is made; it does not change while it lives.
  const [notesForm] = useState(() => (notes ? { extensions: notes.extensions, isAllowedUri: notes.isAllowedUri, pasteHtml: notes.pasteHtml } : null));
  const editor = useEditor({
    immediatelyRender: true,
    extensions: [
      StarterKit.configure({
        heading: notesForm ? { levels: [1, 2, 3, 4, 5, 6] } : false,
        link: false,
        underline: false,
        // Notes bring their own (code that may also be bold or a link; code blocks with Mermaid).
        ...(notesForm ? { code: false, codeBlock: false } : {}),
      }),
      Link.configure({
        openOnClick: false,
        ...(notesForm ? { autolink: false, isAllowedUri: (url: string) => notesForm.isAllowedUri(url) } : {}),
        HTMLAttributes: {
          class: "text-primary underline",
        },
      }),
      SizedImage.configure({
        inline: true,
        allowBase64: true,
      }),
      Placeholder.configure({
        placeholder: placeholder ?? tCompose("bodyPlaceholder"),
      }),
      ...(notesForm ? notesForm.extensions : [Underline, SignatureNode]),
    ],
    content,
    onUpdate: ({ editor }) => {
      const html = editor.getHTML();
      emitted.current.push(html);
      if (emitted.current.length > 50) emitted.current.shift();
      onChange(html);
      onDocRef.current?.(editor.getJSON());
    },
    editorProps: {
      ...(notesForm?.pasteHtml ? { transformPastedHTML: notesForm.pasteHtml } : {}),
      handlePaste: (_view, event) => {
        if (!takeImageFiles(event.clipboardData)) return false;
        event.preventDefault();
        return true;
      },
      handleDrop: (_view, event) => {
        if (!takeImageFiles((event as DragEvent).dataTransfer)) return false;
        event.preventDefault();
        return true;
      },
      attributes: {
        class:
          notesForm
            ? "note-body text-sm min-h-[200px] outline-none px-4 py-3"
            : `mail-rich prose prose-sm dark:prose-invert max-w-none ${compact ? "min-h-[100px]" : "min-h-[200px]"} outline-none px-4 py-3`,
      },
    },
  });

  const onEditorRef = useRef(notes?.onEditor);
  useEffect(() => {
    onEditorRef.current = notes?.onEditor;
  });
  useEffect(() => {
    onEditorRef.current?.(editor);
    return () => onEditorRef.current?.(null);
  }, [editor]);

  // Prevent running until editor is fully initialized
  useEffect(() => {
    if (!editor) return;

    const onCreate = () => setIsReady(true);

    editor.on('create', onCreate);

    return () => {
      editor.off('create', onCreate);
    };
  }, [editor]);

  // Sync external content changes (e.g. when opening a draft). Our own edits
  // come back as `content` too: those must never be written back, or the
  // document is replaced and the cursor jumps to the start, so typed text
  // comes out backwards (Android keyboards, whose composing text makes the
  // HTML differ for a moment). Only a value we did not emit is external, and
  // it waits while the keyboard is composing. It also runs once the editor is
  // ready: content set while it was starting (compose putting in the signature
  // right after opening) would otherwise never reach it.
  useEffect(() => {
    if (!isReady) return;
    if (!editor || editor.isDestroyed) return;
    if (emitted.current.includes(content)) return;
    if (editor.view.composing) return;
    if (content !== editor.getHTML()) {
      emitted.current = [];
      editor.commands.setContent(content);
    }
  }, [content, isReady]); // eslint-disable-line react-hooks/exhaustive-deps

  // The link dialog, with the link the selection already has ("" for none).
  // The editor keeps its selection while the dialog has the focus.
  const [linkPrompt, setLinkPrompt] = useState<string | null>(null);
  const handleLink = useCallback(() => {
    if (!editor) return;
    setLinkPrompt(editor.isActive("link") ? ((editor.getAttributes("link").href as string | undefined) ?? "") : "");
  }, [editor]);

  const applyLink = useCallback(
    (url: string | null) => {
      setLinkPrompt(null);
      if (!editor || editor.isDestroyed) return;
      if (url === null) {
        editor.chain().focus().run();
        return;
      }
      const chain = editor.chain().focus().extendMarkRange("link");
      if (url === "") chain.unsetLink().run();
      // Nothing selected and no link here: the address becomes the link's text.
      else if (editor.state.selection.empty && !editor.isActive("link"))
        chain.insertContent({ type: "text", text: url, marks: [{ type: "link", attrs: { href: url } }] }).run();
      else chain.setLink({ href: url }).run();
    },
    [editor],
  );

  // Whether an image is selected, and its width (for the size buttons).
  const imageSelection = useEditorState({
    editor,
    selector: ({ editor: e }) =>
      e ? { active: e.isActive("image"), width: (e.getAttributes("image").width as string | null) ?? null } : null,
  });

  /** Upload an image (from the button, a paste or a drop) and insert it at the cursor. */
  const insertImageFile = useCallback(
    async (file: File) => {
      if (!onImageUpload) return;
      const prepared = await prepareImage(file);
      if (!prepared) return;
      const url = await onImageUpload(prepared);
      if (url && editor && !editor.isDestroyed) {
        editor.chain().focus().setImage({ src: url }).run();
      }
    },
    [editor, onImageUpload, prepareImage],
  );
  useEffect(() => {
    insertImageRef.current = insertImageFile;
  }, [insertImageFile]);

  const handleImageSelected = useCallback(
    async (e: React.ChangeEvent<HTMLInputElement>) => {
      const file = e.target.files?.[0];
      e.target.value = "";
      if (file) await insertImageFile(file);
    },
    [insertImageFile],
  );

  /**
   * Pictures picked in Files or Immich: fetched one by one, then inserted as
   * one from the computer; with `pickedImage`, each one's address from it.
   */
  const insertFetched = useCallback(
    async (loads: (() => Promise<File | { src: string | null }>)[]) => {
      setImagePicker(null);
      setFetchingImages(true);
      try {
        for (const load of loads) {
          try {
            const got = await load();
            if (got instanceof File) await insertImageFile(got);
            else if (got.src && editor && !editor.isDestroyed) editor.chain().focus().setImage({ src: got.src }).run();
          } catch (e) {
            toast.error(t("insertImageFailed", { error: e instanceof Error ? e.message : String(e) }));
          }
        }
      } finally {
        setFetchingImages(false);
      }
    },
    [editor, insertImageFile, t],
  );

  const pickImageSource = useCallback((source: ImageSource) => {
    setImageMenuOpen(false);
    if (source === "computer") imageInputRef.current?.click();
    else setImagePicker(source);
  }, []);
  const closeImageMenu = useCallback(() => setImageMenuOpen(false), []);
  /** A picture from the computer, asked for from elsewhere than the button (Notes' slash menu). */
  const pickImage = useCallback(() => imageInputRef.current?.click(), []);

  const closeTemplates = useCallback(() => setTemplatesOpen(false), []);

  const insertTemplate = useCallback(
    (t: Template) => {
      setTemplatesOpen(false);
      if (!editor || editor.isDestroyed || !templates) return;
      editor.chain().focus().insertContent(fillPlaceholders(t.body_html, templates.to)).run();
      if (t.subject && !templates.subject.trim()) templates.onSubject(t.subject);
    },
    [editor, templates],
  );

  /** The body without the signature (and draft-only images), or null when empty. */
  const currentTemplateBody = useCallback(() => {
    if (!editor || !templates) return null;
    const { html, droppedImages } = templateBodyFromCompose(removeSignatureFromBody(editor.getHTML()));
    const doc = new DOMParser().parseFromString(html, "text/html");
    if (!doc.body.textContent?.trim() && !doc.body.querySelector("img")) return null;
    return { body_html: html, subject: templates.subject.trim(), droppedImages };
  }, [editor, templates]);

  if (!editor) return null;

  const imageButton = (
    <>
        {imageMenuOpen && imageSources && (
        <ImageSourceMenu
          anchor={imageAnchorRef}
          files={imageSources.files}
          immich={imageSources.immich}
          onPick={pickImageSource}
          onClose={closeImageMenu}
        />
      )}
      {onImageUpload && imageMenu ? (
          <span ref={imageAnchorRef} className="inline-flex">
            <ToolbarButton
              onClick={() => setImageMenuOpen((o) => !o)}
              active={imageMenuOpen}
              disabled={fetchingImages}
              title={t("insertImage")}
            >
              {fetchingImages ? <Loader2 className="size-4 animate-spin" /> : <ImageIcon className="size-4" />}
            </ToolbarButton>
          </span>
        ) : onImageUpload ? (
          <ToolbarButton
            onClick={() => imageInputRef.current?.click()}
            title={t("insertImage")}
          >
            <ImageIcon className="size-4" />
          </ToolbarButton>
        ) : (
          imageUploadLocked && (
            <DemoLocked reason="lockedUploads" note="popover" align="start">
              {(locked) => (
                <button
                  type="button"
                  aria-label={t("insertImage")}
                  className={cn("rounded p-1.5 text-muted-foreground", LOCKED_CLASS)}
                  {...locked}
                >
                  <ImageIcon className="size-4" />
                </button>
              )}
            </DemoLocked>
          )
        )}
    </>
  );

  return (
    <div className={cn("flex flex-col", className)}>
      {notes?.toolbar ? (
        // pickImage reads the file input's ref only when the slash menu calls it (a click or a key), not here.
        // eslint-disable-next-line react-hooks/refs
        notes.toolbar(editor, {
          link: handleLink,
          imageButton: onImageUpload ? imageButton : null,
          pickImage: onImageUpload ? pickImage : null,
        })
      ) : (
      <div className={cn("flex items-center gap-0.5 overflow-x-auto border-b border-border/50 px-3 [scrollbar-width:none]", compact ? "py-1" : "py-1.5")}>
        <ToolbarButton
          onClick={() => editor.chain().focus().toggleBold().run()}
          active={editor.isActive("bold")}
          title={t("bold")}
        >
          <Bold className="size-4" />
        </ToolbarButton>
        <ToolbarButton
          onClick={() => editor.chain().focus().toggleItalic().run()}
          active={editor.isActive("italic")}
          title={t("italic")}
        >
          <Italic className="size-4" />
        </ToolbarButton>
        {notesForm ? (
          <ToolbarButton
            onClick={() => editor.chain().focus().toggleHeading({ level: 2 }).run()}
            active={editor.isActive("heading")}
            title={t("heading")}
          >
            <Heading2 className="size-4" />
          </ToolbarButton>
        ) : (
          <ToolbarButton
            onClick={() => editor.chain().focus().toggleUnderline().run()}
            active={editor.isActive("underline")}
            title={t("underline")}
          >
            <UnderlineIcon className="size-4" />
          </ToolbarButton>
        )}

        <div className="mx-1 h-4 w-px bg-border" />

        <ToolbarButton
          onClick={handleLink}
          active={editor.isActive("link")}
          title={t("link")}
        >
          <LinkIcon className="size-4" />
        </ToolbarButton>

        {imageButton}



        <span ref={emojiAnchorRef} className="inline-flex">
          <ToolbarButton onClick={() => setEmojiOpen((o) => !o)} active={emojiOpen} title={t("insertEmoji")}>
            <Smile className="size-4" />
          </ToolbarButton>
        </span>
        {emojiOpen && (
          <EmojiPicker
            anchor={emojiAnchorRef}
            onPick={(emoji) => editor.chain().focus().insertContent(emoji).run()}
            onClose={() => setEmojiOpen(false)}
          />
        )}

        {templates && (
          <>
            <span ref={templatesAnchorRef} className="inline-flex">
              <ToolbarButton onClick={() => setTemplatesOpen((o) => !o)} active={templatesOpen} title={t("templates")}>
                <FileText className="size-4" />
              </ToolbarButton>
            </span>
            {templatesOpen && (
              <TemplateMenu
                anchor={templatesAnchorRef}
                onPick={insertTemplate}
                getCurrent={currentTemplateBody}
                onClose={closeTemplates}
              />
            )}
          </>
        )}

        <div className="mx-1 h-4 w-px bg-border" />

        <ToolbarButton
          onClick={() => editor.chain().focus().toggleBulletList().run()}
          active={editor.isActive("bulletList")}
          title={t("bulletList")}
        >
          <List className="size-4" />
        </ToolbarButton>
        <ToolbarButton
          onClick={() => editor.chain().focus().toggleOrderedList().run()}
          active={editor.isActive("orderedList")}
          title={t("orderedList")}
        >
          <ListOrdered className="size-4" />
        </ToolbarButton>
        {notesForm && (
          <>
            <ToolbarButton
              onClick={() => editor.chain().focus().toggleTaskList().run()}
              active={editor.isActive("taskList")}
              title={t("checklist")}
            >
              <ListChecks className="size-4" />
            </ToolbarButton>
            <ToolbarButton
              onClick={() => editor.chain().focus().toggleCodeBlock().run()}
              active={editor.isActive("codeBlock")}
              title={t("codeBlock")}
            >
              <SquareCode className="size-4" />
            </ToolbarButton>
          </>
        )}

        <div className="mx-1 h-4 w-px bg-border" />

        <ToolbarButton
          onClick={() => editor.chain().focus().undo().run()}
          disabled={!editor.can().undo()}
          title={t("undo")}
        >
          <Undo className="size-4" />
        </ToolbarButton>
        <ToolbarButton
          onClick={() => editor.chain().focus().redo().run()}
          disabled={!editor.can().redo()}
          title={t("redo")}
        >
          <Redo className="size-4" />
        </ToolbarButton>

        {/* Selected image: display width (click the active one again for its own size) */}
        {imageSelection?.active && (
          <div className="ml-2 flex items-center gap-0.5 border-l border-border/50 pl-2">
            {IMAGE_WIDTHS.map((w) => (
              <ToolbarButton
                key={w}
                title={t("imageWidth", { width: w })}
                active={imageSelection.width === w}
                onClick={() =>
                  editor
                    .chain()
                    .focus()
                    .updateAttributes("image", { width: imageSelection.width === w ? null : w })
                    .run()
                }
              >
                <span className="px-0.5 text-[11px] font-medium">{w}</span>
              </ToolbarButton>
            ))}
          </div>
        )}
      </div>
      )}

      {/* Hidden file input for image upload */}
      {onImageUpload && (
        <input
          ref={imageInputRef}
          type="file"
          accept="image/*"
          className="hidden"
          onChange={handleImageSelected}
        />
      )}

      {imagePicker && imageSources && (
        <AttachFromFilesDialog
          mode="insertImages"
          tab={imagePicker}
          filesTab={imageSources.files}
          onAttach={(files) =>
            void insertFetched(files.map((f) => (pickedImage ? async () => ({ src: await pickedImage({ file: f }) }) : () => fileImageForInserting(f))))
          }
          onAttachImmich={
            imageSources.immich
              ? (assets) =>
                  void insertFetched(assets.map((a) => (pickedImage ? async () => ({ src: await pickedImage({ asset: a }) }) : () => immichImageForInserting(a))))
              : undefined
          }
          onClose={() => setImagePicker(null)}
        />
      )}

      {linkPrompt !== null && <LinkDialog current={linkPrompt} onDone={applyLink} />}

      {sizePrompt && (
        <ImageSizeDialog file={sizePrompt.file} info={sizePrompt.info} onChoose={sizePrompt.resolve} />
      )}

      {/* Editor */}
      <div className="flex-1 overflow-auto">
        <div className={bodyClassName}>
          {header}
          <EditorContent editor={editor} />
        </div>
      </div>
    </div>
  );
}
