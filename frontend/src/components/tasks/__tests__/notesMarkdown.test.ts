import { afterEach, describe, expect, it } from "vitest";
import { Editor } from "@tiptap/react";
import { checklist } from "../boardUtils";
import { isSafeHref, isTickOnly, notesBaseExtensions, notesToMarkdown, NotesText, parseNotes, pasteNotesText, tickNotes } from "../notesMarkdown";

let editors: Editor[] = [];

function editorWith(note: string): Editor {
  const editor = new Editor({ extensions: notesBaseExtensions(), content: parseNotes(note) });
  editors.push(editor);
  return editor;
}

afterEach(() => {
  for (const e of editors) e.destroy();
  editors = [];
});

/** What the editor stores for a note opened and left alone. */
function opened(note: string): string {
  const editor = editorWith(note);
  const text = new NotesText();
  text.load(note, editor.getJSON());
  // The editor adds an empty line to type in after a list: still unchanged.
  editor.commands.setTextSelection(editor.state.doc.content.size);
  return text.next(editor.getJSON());
}

/** Plain notes as other apps write them: no Markdown meant. */
const PLAIN = [
  "Buy milk",
  "Call Anna & Bob about the 2nd floor <door>\nKey under the mat",
  "file_name_v2.txt costs 5 * 3 = 15, 50% off\n\nA blank line above\n\n\n\nThree blank lines above",
  "  Indented line\n\tTabbed line",
  "See https://example.com/a_b?x=1&y=2 or write to anna@example.com",
  "Price: $5 [approx] ~ maybe",
];

describe("task notes as Markdown", () => {
  it("leaves a note opened without changes exactly as it was", () => {
    for (const note of [
      ...PLAIN,
      "",
      "Ends with a line break\n",
      "Two blank lines\n\n\nbetween",
      "Windows\r\nline breaks\r\n",
      "Agenda:\n1) intro\n2) budget",
      "&amp; already an entity, \\*escaped\\* and *emphasis*",
      "* star list\n+ plus list",
      "<b>not bold</b> <script>alert(1)</script>",
      "Heading\n=======\ntext",
      "- [ ] one\n- [X] two",
    ]) {
      expect(opened(note)).toBe(note);
    }
  });

  it("writes plain text back as it is when a note is edited (no escaping, lines kept)", () => {
    for (const note of PLAIN) {
      expect(notesToMarkdown(editorWith(note).getJSON())).toBe(note);
    }
    const editor = editorWith(PLAIN[1]);
    const text = new NotesText();
    text.load(PLAIN[1], editor.getJSON());
    editor.commands.insertContentAt(editor.state.doc.content.size - 1, " today");
    expect(text.next(editor.getJSON())).toBe(`${PLAIN[1]} today`);
  });

  it("keeps a line break as one, and paragraphs a blank line apart", () => {
    const doc = parseNotes("one\ntwo\n\nthree");
    expect(doc.content?.map((n) => n.type)).toEqual(["paragraph", "paragraph"]);
    expect(doc.content?.[0].content?.map((n) => n.type)).toEqual(["text", "hardBreak", "text"]);
  });

  it("reads checklists, writes ticks back, and counts them", () => {
    const note = "Packing:\n\n- [ ] tent\n- [x] stove\n  - [ ] gas\n\n```\n- [ ] not an item\n```";
    const editor = editorWith(note);
    const items: boolean[] = [];
    editor.state.doc.descendants((n) => {
      if (n.type.name === "taskItem") items.push(n.attrs.checked);
    });
    expect(items).toEqual([false, true, false]);
    expect(checklist(note)).toEqual({ done: 1, total: 3 });

    let pos = -1;
    editor.state.doc.descendants((n, p) => {
      if (pos < 0 && n.type.name === "taskItem") pos = p;
    });
    const before = editor.state.doc;
    editor.view.dispatch(editor.state.tr.setNodeMarkup(pos, undefined, { checked: true }));
    expect(isTickOnly(before, editor.state.doc)).toBe(true);
    const ticked = notesToMarkdown(editor.getJSON());
    expect(ticked).toBe("Packing:\n\n- [x] tent\n- [x] stove\n  - [ ] gas\n\n```\n- [ ] not an item\n```");
    expect(checklist(ticked)).toEqual({ done: 2, total: 3 });

    const typed = editor.state.doc;
    editor.commands.insertContentAt(1, "Before ");
    expect(isTickOnly(typed, editor.state.doc)).toBe(false);
  });

  it("ticks a box in the text itself, keeping what the editor cannot hold (tables, images)", () => {
    const note =
      "Trip\r\n\n| Day | Where |\n|-----|-------|\n| 1   | Oslo  |\n\n![map](https://example.com/map.png)\n\n" +
      "* [ ] tent\n*   [X] stove\n    - [ ] gas\n\n```\n- [ ] not an item\n```\n";
    const editor = editorWith(note);
    const boxes: number[] = [];
    editor.state.doc.descendants((n, p) => {
      if (n.type.name === "taskItem") boxes.push(p);
    });
    expect(boxes).toHaveLength(3);
    const tick = (i: number, checked: boolean) =>
      editor.view.dispatch(editor.state.tr.setNodeMarkup(boxes[i], undefined, { ...editor.state.doc.nodeAt(boxes[i])!.attrs, checked }));

    tick(0, true);
    // Written out, the table and the image would not come back as they were.
    expect(notesToMarkdown(editor.getJSON())).not.toContain("|-----|");
    const ticked = tickNotes(note, editor.getJSON());
    expect(ticked).toBe(note.replace("* [ ] tent", "* [x] tent"));

    tick(1, false);
    tick(2, true);
    expect(tickNotes(ticked!, editor.getJSON())).toBe(
      note.replace("* [ ] tent", "* [x] tent").replace("*   [X] stove", "*   [ ] stove").replace("    - [ ] gas", "    - [x] gas"),
    );
    expect(checklist(tickNotes(ticked!, editor.getJSON())!)).toEqual({ done: 2, total: 3 });
  });

  it("writes the content out when the text's boxes do not match the editor's", () => {
    const editor = editorWith("- [ ] one\n- [ ] two");
    editor.view.dispatch(editor.state.tr.setNodeMarkup(1, undefined, { checked: true }));
    // Another text than the one the content was read from: no match, so null.
    expect(tickNotes("- [ ] one", editor.getJSON())).toBeNull();
    expect(tickNotes("no list here", editor.getJSON())).toBeNull();
    // Same count, other items: the result would not read back as the content.
    expect(tickNotes("- [ ] uno\n- [ ] dos", editor.getJSON())).toBeNull();
  });

  it("counts checklists the way they are read", () => {
    expect(checklist("- [ ] one\n* [x] two\n  - [X] three\nnot - [ ] this\n1. [x] numbered")).toEqual({ done: 3, total: 4 });
    expect(checklist("~~~\n- [ ] code\n~~~\nno list")).toBeNull();
    expect(checklist("")).toBeNull();
  });

  it("shows HTML in notes as text and keeps only web and mail links", () => {
    const editor = editorWith(
      '<img src="https://example.com/x.png" onerror="alert(1)"> <script>alert(1)</script>\n\n' +
        "[bad](javascript:alert(1)) [data](data:text/html,x) [ok](https://example.com) [mail](mailto:anna@example.com)\n\n" +
        "![tracker](https://example.com/pixel.gif)",
    );
    const html = editor.getHTML();
    expect(html).not.toMatch(/<img|<script|javascript:|data:text/);
    expect(html).toContain("&lt;script&gt;");
    const links = [...html.matchAll(/<a [^>]*>/g)].map((m) => m[0]);
    expect(links).toHaveLength(2);
    for (const a of links) {
      expect(a).toContain('target="_blank"');
      expect(a).toMatch(/rel="noopener noreferrer/);
    }
    expect(links[0]).toContain('href="https://example.com"');
    expect(links[1]).toContain('href="mailto:anna@example.com"');
    expect(isSafeHref("HTTPS://example.com")).toBe(true);
    expect(isSafeHref(" javascript:alert(1)")).toBe(false);
    expect(isSafeHref("ftp://example.com")).toBe(false);
  });

  it("turns pasted HTML into Markdown, keeping what notes can hold", () => {
    const editor = editorWith("");
    editor.commands.setContent(
      '<p>Hi <strong>there</strong>, <em>see</em> <a href="https://example.com/page">the page</a> ' +
        '<a href="javascript:alert(1)">and this</a></p><ul><li>one</li><li>two</li></ul>' +
        '<img src="https://example.com/x.png"><script>alert(1)</script><p><code>a_b</code></p>',
    );
    expect(notesToMarkdown(editor.getJSON())).toBe("Hi **there**, *see* [the page](https://example.com/page) and this\n\n- one\n- two\n\n`a_b`");
  });

  it("reads pasted plain text as Markdown, and leaves HTML to the editor", () => {
    const editor = editorWith("Start: ");
    editor.commands.setTextSelection(editor.state.doc.content.size - 1);
    const paste = (types: Record<string, string>) =>
      pasteNotesText(editor.view, {
        clipboardData: { types: Object.keys(types), files: [], getData: (type: string) => types[type] ?? "" },
      } as unknown as ClipboardEvent);
    expect(paste({ "text/plain": "**bold** line\nnext\n\n- [ ] item" })).toBe(true);
    expect(notesToMarkdown(editor.getJSON())).toBe("Start: **bold** line\nnext\n\n- [ ] item");
    expect(paste({ "text/plain": "x", "text/html": "<b>x</b>" })).toBe(false);
  });
});
