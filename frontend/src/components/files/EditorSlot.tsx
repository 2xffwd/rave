"use client";

import dynamic from "next/dynamic";
import { useOfficeEditorUrl } from "@/hooks/useEditor";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useEditorStore } from "@/stores/useEditorStore";

const EditorHost = dynamic(() => import("./EditorFrame").then((m) => m.EditorHost), { ssr: false });

/**
 * Where the document editor shows (Files, OFFICE_EDITOR_URL): over the
 * content area beside the rail on a desktop, the whole screen on a phone.
 * Its code loads with the first file opened.
 */
export function EditorSlot() {
  const open = useEditorStore((s) => s.session !== null);
  return open ? <OpenEditor /> : null;
}

function OpenEditor() {
  const url = useOfficeEditorUrl();
  const isMobile = useIsMobile();
  return url ? <EditorHost editorUrl={url} isMobile={isMobile} /> : null;
}
