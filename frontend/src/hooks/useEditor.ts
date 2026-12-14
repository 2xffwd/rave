"use client";

import { useCallback } from "react";
import { choose } from "@/components/ui/AlertDialog";
import { useServerCapability, useServerHealth } from "@/hooks/usePgp";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useFilesEnabled } from "@/hooks/useFiles";
import { editorFor, setSizeWarningDone, sizeWarningDone, type EditorInfo } from "@/lib/editors";
import { translate } from "@/lib/i18n";
import { useEditorStore, type EditorSource } from "@/stores/useEditorStore";
import { useUiStore } from "@/stores/useUiStore";

/** Where the editors are served (OFFICE_EDITOR_URL), when they are on. */
export function useOfficeEditorUrl(): string | null {
  const on = useServerCapability("office_editor", false);
  const files = useFilesEnabled();
  const url = useServerHealth().data?.office_editor_url;
  return on && files && url ? url : null;
}

/**
 * Edit in Files: which files can be edited here, and opening one. On a
 * phone the first opening of each editor asks first, as it downloads tens
 * of MB once.
 */
export function useEditFile() {
  const url = useOfficeEditorUrl();
  const isMobile = useIsMobile();
  const editorOf = useCallback((name: string): EditorInfo | null => (url ? editorFor(name, isMobile) : null), [url, isMobile]);
  const edit = useCallback(
    async (source: EditorSource) => {
      const name = source.kind === "file" ? source.file.name : source.filename;
      const editor = editorOf(name);
      if (!editor) return;
      if (isMobile && !sizeWarningDone(editor.app)) {
        const t = translate("files.editor");
        const ok = await choose({
          title: t("sizeTitle"),
          message: t("sizeText", { editor: editor.label, size: editor.downloadMb }),
          choices: [{ value: true, label: t("sizeContinue") }],
        });
        if (!ok) return;
        setSizeWarningDone(editor.app);
      }
      useEditorStore.getState().open(source, editor, useUiStore.getState().viewMode);
    },
    [editorOf, isMobile],
  );
  return { editorOf, edit };
}
