import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { Editor } from "@tiptap/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { NotePane } from "../NoteEditor";
import { NoteInfo } from "../NoteInfo";
import { outlineFromMarkdown } from "../noteOutline";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/lib/mermaid", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/mermaid")>()),
  renderMermaid: vi.fn(async () => "<svg></svg>"),
}));

// jsdom has no layout; ProseMirror asks for rects when scrolling the cursor into view.
beforeAll(() => {
  const noRects = () => [] as unknown as DOMRectList;
  Range.prototype.getClientRects = noRects;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  Element.prototype.getClientRects = noRects;
});

function renderNote(body: string, withInfo = false) {
  const note = detail({ id: "n1", title: "Plans", body });
  const calls = stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, note) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { children: [] }) : undefined),
    (c: Call) => (c.method === "GET" && c.path.endsWith("/backlinks") ? json(200, { items: [], total: 0 }) : undefined),
    (c: Call) => (c.method === "GET" && c.path.endsWith("/revisions") ? json(200, []) : undefined),
    (c: Call) => (c.method === "PATCH" ? json(200, { ...note, ...(c.body as object), etag: "e2" }) : undefined),
  ]);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NotePane id="n1" onOpenNote={() => {}} infoOpen={withInfo} onToggleInfo={() => {}} />
      {withInfo && <NoteInfo id="n1" onOpenNote={() => {}} />}
    </QueryClientProvider>,
  );
  return calls;
}

async function editorOf(): Promise<Editor> {
  await waitFor(() => expect(document.querySelector(".ProseMirror")).not.toBeNull());
  return (document.querySelector(".ProseMirror") as unknown as { editor: Editor }).editor;
}

describe("Notes → the outline", () => {
  it("reads the Markdown's ATX headings H1–H4, not those in code", () => {
    const md = "# Title\n\ntext\n\n## Sub *one*\n\n```\n# not a heading\n```\n\n#### Deep ##\n\n##### Too deep\n\n#nospace";
    expect(outlineFromMarkdown(md)).toEqual([
      { level: 1, text: "Title", line: 0 },
      { level: 2, text: "Sub one", line: 4 },
      { level: 4, text: "Deep", line: 10 },
    ]);
  });

  it("shows the note's headings in the details panel, indented by level, follows typing and goes to one on a click", async () => {
    renderNote("# Plan\n\nIntro\n\n## Spring\n\nSow\n\n### Leeks\n\nIn pots", true);
    const editor = await editorOf();
    await waitFor(() => expect(screen.getAllByTestId("note-outline-item").map((b) => b.textContent)).toEqual(["Plan", "Spring", "Leeks"]));
    expect(screen.getAllByTestId("note-outline-item").map((b) => b.getAttribute("data-level"))).toEqual(["1", "2", "3"]);
    expect((screen.getAllByTestId("note-outline-item")[2].parentElement as HTMLElement).style.paddingLeft).toBe("1.5rem");
    fireEvent.click(screen.getAllByTestId("note-outline-item")[1]);
    expect(editor.state.selection.$from.parent.textContent).toBe("Spring");
    // Typing a new heading: the outline follows once typing rests.
    act(() => {
      editor.chain().setTextSelection(editor.state.doc.content.size).insertContent("<h2>Autumn</h2>").run();
    });
    await waitFor(() => expect(screen.getAllByTestId("note-outline-item").map((b) => b.textContent)).toEqual(["Plan", "Spring", "Leeks", "Autumn"]));
  });

  it("is not shown for a note without headings", async () => {
    renderNote("Just a line", true);
    await editorOf();
    await screen.findByTestId("note-info");
    await new Promise((r) => setTimeout(r, 400));
    expect(screen.queryByTestId("note-outline")).toBeNull();
  });
});

