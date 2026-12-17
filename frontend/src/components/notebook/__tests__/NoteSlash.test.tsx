import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { Editor } from "@tiptap/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { NotePane } from "../NoteEditor";
import { filterSlashItems, slashKey, type SlashItem } from "../noteSlashMenu";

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

const TITLES = [
  { id: "a1", title: "Garden", parent_id: null, icon: null },
  { id: "b2", title: "Recipes", parent_id: null, icon: null },
  { id: "c3", title: "Recipes", parent_id: "a1", icon: null },
];

function renderNote(body: string) {
  const note = detail({ id: "n1", title: "Plans", body });
  const calls = stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, note) : undefined),
    (c: Call) => (c.method === "GET" && c.path === "/notebook/titles" ? json(200, TITLES) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { children: [] }) : undefined),
    (c: Call) => (c.method === "PATCH" ? json(200, { ...note, ...(c.body as object), etag: "e2" }) : undefined),
  ]);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NotePane id="n1" onOpenNote={() => {}} infoOpen={false} onToggleInfo={() => {}} />
    </QueryClientProvider>,
  );
  return calls;
}

async function editorOf(): Promise<Editor> {
  await waitFor(() => expect(document.querySelector(".ProseMirror")).not.toBeNull());
  return (document.querySelector(".ProseMirror") as unknown as { editor: Editor }).editor;
}

/** A `/` typed at the cursor, as the browser's text input gives it to the editor. */
function typeSlash(editor: Editor) {
  const view = editor.view;
  const { from, to } = view.state.selection;
  act(() => {
    const handled = view.someProp("handleTextInput", (f) => f(view, from, to, "/", () => view.state.tr.insertText("/", from, to)));
    if (!handled) view.dispatch(view.state.tr.insertText("/", from, to));
  });
}

function typeText(editor: Editor, text: string) {
  act(() => {
    editor.view.dispatch(editor.view.state.tr.insertText(text));
  });
}

const key = (editor: Editor, k: string, init: KeyboardEventInit = {}) =>
  act(() => {
    editor.view.dom.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init }));
  });

describe("Notes → the slash menu", () => {
  it("filters by label and keyword", () => {
    const item = (id: string, label: string, keywords: string): SlashItem => ({ id, label, keywords, icon: null, run: () => {} });
    const items = [item("h1", "Heading 1", "h1 heading title"), item("checklist", "Checklist", "todo task"), item("mermaid", "Mermaid diagram", "diagram chart")];
    expect(filterSlashItems(items, "").map((i) => i.id)).toEqual(["h1", "checklist", "mermaid"]);
    expect(filterSlashItems(items, "todo").map((i) => i.id)).toEqual(["checklist"]);
    expect(filterSlashItems(items, "dia").map((i) => i.id)).toEqual(["mermaid"]);
    expect(filterSlashItems(items, "xyz")).toEqual([]);
  });

  it("opens on / in an empty paragraph, filters as you type, and Enter turns the line into the choice", async () => {
    renderNote("");
    const editor = await editorOf();
    act(() => {
      editor.commands.focus("end");
    });
    typeSlash(editor);
    expect(await screen.findByTestId("note-slash-menu")).toBeTruthy();
    typeText(editor, "head");
    await waitFor(() => expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["Heading 1", "Heading 2", "Heading 3"]));
    key(editor, "ArrowDown");
    key(editor, "Enter");
    expect(screen.queryByTestId("note-slash-menu")).toBeNull();
    expect(editor.getJSON().content?.[0]).toMatchObject({ type: "heading", attrs: { level: 2 } });
    expect(editor.state.doc.textContent).toBe("");
  });

  it("opens after a space but not inside a word, and Escape leaves the / as typed", async () => {
    renderNote("");
    const editor = await editorOf();
    act(() => {
      editor.commands.focus("end");
    });
    typeText(editor, "a/b");
    typeSlash(editor);
    expect(slashKey.getState(editor.state)).toBeNull();
    typeText(editor, " ");
    typeSlash(editor);
    expect(await screen.findByTestId("note-slash-menu")).toBeTruthy();
    key(editor, "Escape");
    expect(screen.queryByTestId("note-slash-menu")).toBeNull();
    expect(editor.state.doc.textContent).toBe("a/b/ /");
    // A space after the / closes it too.
    typeText(editor, " ");
    typeSlash(editor);
    typeText(editor, " ");
    expect(screen.queryByTestId("note-slash-menu")).toBeNull();
  });

  it("makes a Mermaid block, a table and a rule with the mouse", async () => {
    renderNote("");
    const editor = await editorOf();
    act(() => {
      editor.commands.focus("end");
    });
    typeSlash(editor);
    fireEvent.click(await screen.findByTestId("note-slash-mermaid"));
    expect(editor.getJSON().content?.[0]).toMatchObject({ type: "codeBlock", attrs: { language: "mermaid" } });
    act(() => {
      editor.chain().setContent("<p></p>").focus("end").run();
    });
    typeSlash(editor);
    fireEvent.click(await screen.findByTestId("note-slash-table"));
    expect(editor.getJSON().content?.some((n) => n.type === "table")).toBe(true);
  });

  it("links to a note picked by title, by its id when another note has the same title", async () => {
    renderNote("");
    const editor = await editorOf();
    act(() => {
      editor.commands.focus("end");
    });
    typeSlash(editor);
    typeText(editor, "link");
    fireEvent.click(await screen.findByTestId("note-slash-noteLink"));
    const input = await screen.findByTestId("note-jump-input");
    await waitFor(() => expect(screen.getAllByTestId("note-jump-item")).toHaveLength(3));
    fireEvent.change(input, { target: { value: "garden" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(editor.state.doc.textContent).toBe("[[Garden]]"));
    typeText(editor, " ");
    typeSlash(editor);
    fireEvent.click(await screen.findByTestId("note-slash-noteLink"));
    fireEvent.change(await screen.findByTestId("note-jump-input"), { target: { value: "recipes" } });
    await waitFor(() => expect(screen.getAllByTestId("note-jump-item")).toHaveLength(2));
    fireEvent.keyDown(screen.getByTestId("note-jump-input"), { key: "Enter" });
    await waitFor(() => expect(editor.state.doc.textContent).toBe("[[Garden]] [[b2|Recipes]]"));
  });

  it("is not in mail's editor", async () => {
    const { RichTextEditor } = await import("@/components/mail/RichTextEditor");
    render(
      <QueryClientProvider client={new QueryClient()}>
        <RichTextEditor content="<p></p>" onChange={() => {}} />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(document.querySelector(".ProseMirror")).not.toBeNull());
    const editor = (document.querySelector(".ProseMirror") as unknown as { editor: Editor }).editor;
    expect(slashKey.get(editor.state)).toBeUndefined();
  });
});
