import { describe, expect, it } from "vitest";
import { dropIndex, isUnrenderedType, noteBlocks, safeNoteHref } from "../notebook";
import { notesPlaceFromPath, parseNotesPlace } from "../notesPlace";
import { canEditFormatted, docToNote, noteToDoc, NoteText } from "../notebookMarkdown";

const html = (md: string) =>
  noteBlocks(md)
    .map((b) => (b.kind === "html" ? b.html : `[mermaid]`))
    .join("");

describe("safeNoteHref", () => {
  it("keeps the web, mail, notes, attachments and anchors", () => {
    expect(safeNoteHref("https://example.com/a")).toBe("https://example.com/a");
    expect(safeNoteHref("mailto:alice@example.com")).toBe("mailto:alice@example.com");
    expect(safeNoteHref("note:abc123DEF456")).toBe("note:abc123DEF456");
    expect(safeNoteHref("attachment:x1")).toBe("attachment:x1");
    expect(safeNoteHref("#part")).toBe("#part");
  });

  it("refuses script, data and hidden schemes", () => {
    for (const bad of [
      "javascript:alert(1)",
      "JavaScript:alert(1)",
      " javascript:alert(1)",
      "java\tscript:alert(1)",
      "java\nscript:alert(1)",
      "\u0001javascript:alert(1)",
      "vbscript:x",
      "data:text/html,<script>alert(1)</script>",
      "//evil.example/x",
      "relative/page.html",
      "note:../../x",
      "https:/evil",
      "",
      null,
    ]) {
      expect(safeNoteHref(bad), String(bad)).toBeNull();
    }
  });
});

describe("noteBlocks", () => {
  it("drops unsafe links but keeps their text", () => {
    const out = html("[click](javascript:alert(1)) and <javascript:alert(2)> and [ok](https://example.com)");
    expect(out).not.toMatch(/href="\s*javascript/i);
    expect(out).toContain("<a>click</a>");
    expect(out).toContain('href="https://example.com"');
    expect(out).toContain('rel="noopener noreferrer nofollow"');
  });

  it("drops script, event handlers and styles other than colours", () => {
    const out = html('<span style="color: red; position: fixed" onclick="x()">red</span><script>alert(1)</script><img src=x onerror=alert(1)>');
    expect(out).toContain('style="color: red"');
    expect(out).not.toMatch(/onclick|onerror|script|position/);
  });

  it("links notes and attachments, and shows only attached pictures", () => {
    const out = html("[next](note:abc123) ![pic](attachment:img1) ![remote](https://example.com/t.png)");
    expect(out).toContain('data-note-link="abc123"');
    expect(out).toMatch(/src="\/api\/notebook\/attachments\/img1/);
    expect(out).not.toContain("https://example.com/t.png");
  });

  it("shows checklists, merged cells and a list's first number", () => {
    const out = html('- [ ] todo\n- [x] done\n\n3. three\n\n<table><tr><td colspan="2" rowspan="3">a</td></tr></table>');
    expect(out).toMatch(/<input[^>]*type="checkbox"/);
    expect(out).toMatch(/<input[^>]*checked=""[^>]*>\s*done/);
    expect(out).toContain('<ol start="3">');
    expect(out).toContain('colspan="2" rowspan="3"');
  });

  it("links a bare address without the escapes the editor writes in it", () => {
    const out = html("See https://example.com/some\\_path/x\\_y and more");
    expect(out).toContain('href="https://example.com/some_path/x_y"');
    expect(out).toContain(">https://example.com/some_path/x_y</a>");
  });

  it("links notes by [[title]] and [[id]]", () => {
    const out = html("See [[Shopping list]], [[abc123DEF456|that one]] and `[[code]]`, not \\[[escaped]].");
    expect(out).toContain('<a href="#" data-note-ref="Shopping list">Shopping list</a>');
    expect(out).toContain('<a href="#" data-note-ref="abc123DEF456">that one</a>');
    expect(out).toContain("<code>[[code]]</code>");
    expect(out).not.toContain('data-note-ref="escaped"');
    expect(canEditFormatted("A link to [[Shopping list]].")).toBe(true);
  });

  it("keeps Mermaid blocks apart for the diagram", () => {
    const blocks = noteBlocks("# Plan\n\n```mermaid\ngraph TD; A-->B\n```\n\nAfter");
    expect(blocks.map((b) => b.kind)).toEqual(["html", "mermaid", "html"]);
    expect(blocks[1]).toEqual({ kind: "mermaid", source: "graph TD; A-->B" });
  });
});

describe("places and types", () => {
  it("reads places from the store and the URL", () => {
    expect(parseNotesPlace("abc123")).toEqual({ kind: "note", id: "abc123" });
    expect(parseNotesPlace("trash")).toEqual({ kind: "trash" });
    expect(parseNotesPlace("search:tag:work")).toEqual({ kind: "search", query: "tag:work" });
    expect(parseNotesPlace("bad id!")).toEqual({ kind: "home" });
    expect(notesPlaceFromPath("search", "x")).toBe("search:x");
    expect(notesPlaceFromPath("../x", null)).toBeNull();
  });

  it("knows which imported types are not shown yet", () => {
    expect(isUnrenderedType("canvas")).toBe(true);
    expect(isUnrenderedType("mindMap")).toBe(true);
    expect(isUnrenderedType("mermaid")).toBe(false);
    expect(isUnrenderedType("text")).toBe(false);
  });

  it("counts a drop's index without the dragged entry", () => {
    expect(dropIndex([1, 2, 3, 4], 1, 3, "after")).toBe(2);
    expect(dropIndex([1, 2, 3, 4], 4, 2, "before")).toBe(1);
    expect(dropIndex([5, 6], 9, 6, "after")).toBe(2);
  });
});

describe("notes in the formatted editor", () => {
  it("reads and writes Markdown the editor holds", () => {
    const md = "# Title\n\nSome **bold** and a [link](note:abc123).\n\n- [ ] todo\n- [x] done\n\n```mermaid\ngraph TD; A-->B\n```";
    expect(canEditFormatted(md)).toBe(true);
    expect(docToNote(noteToDoc(md))).toContain("```mermaid\ngraph TD; A-->B\n```");
    expect(docToNote(noteToDoc(md))).toContain("[link](note:abc123)");
  });

  it("keeps pictures as attachments", () => {
    const doc = noteToDoc("![pic](attachment:img1)");
    expect(JSON.stringify(doc)).toContain("/api/notebook/attachments/img1");
    expect(docToNote(doc)).toBe("![pic](attachment:img1)");
  });

  it("leaves tables and HTML to the Markdown text", () => {
    expect(canEditFormatted("| a | b |\n|---|---|\n| 1 | 2 |")).toBe(false);
    expect(canEditFormatted('Some <span style="color: red">red</span> text')).toBe(false);
  });

  it("holds line breaks, also several in a row or at a paragraph's start", () => {
    for (const md of ["a\\\nb", "Hello\\\n\\\nworld", "x\n\n\\\nY", "- a\\\n  b"]) {
      expect(canEditFormatted(md), md).toBe(true);
    }
    expect(docToNote(noteToDoc("Hello\\\n\\\nworld"))).toBe("Hello\\\n\\\nworld");
    // One at the end of a paragraph (Shift+Enter, then nothing) is not written: it would show as a backslash.
    const doc = { type: "doc", content: [{ type: "paragraph", content: [{ type: "text", text: "end" }, { type: "hardBreak" }] }] };
    expect(docToNote(doc)).toBe("end");
  });

  it("does not rewrite a note whose content did not change", () => {
    const md = "Some  text   with spacing\n\n* star list";
    const text = new NoteText(md);
    expect(text.next(noteToDoc(md))).toBe(md);
  });
});
