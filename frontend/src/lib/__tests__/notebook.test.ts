import { describe, expect, it } from "vitest";
import { dropIndex, isUnrenderedType, noteBlocks, safeNoteHref, sanitizeNoteHtml } from "../notebook";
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
    // A mail by its Message-ID (a mail saved as a note links back so).
    expect(safeNoteHref("mid:abc%2F1@mail.example.com")).toBe("mid:abc%2F1@mail.example.com");
    expect(safeNoteHref("MID:a@b")).toBe("mid:a@b");
  });

  it("shows a link to a mail as one the click opens in Mail", () => {
    const html = noteBlocks("[Open the email](mid:offer-1@example.com)")
      .map((b) => (b.kind === "html" ? b.html : ""))
      .join("");
    const a = new DOMParser().parseFromString(html, "text/html").querySelector("a");
    expect(a?.getAttribute("data-mail-link")).toBe("mid:offer-1@example.com");
    expect(a?.getAttribute("target")).toBeNull();
  });

  it("keeps a link to a file of My files by its number only", () => {
    expect(safeNoteHref("files:42")).toBe("files:42");
    for (const bad of ["files:", "files:0", "files:-1", "files:4a", "files:../x", "file:42", "files://42"]) expect(safeNoteHref(bad), bad).toBeNull();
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
      "mid:",
      "mid:<x@y>",
      "https:/evil",
      "",
      null,
    ]) {
      expect(safeNoteHref(bad), String(bad)).toBeNull();
    }
  });
});

describe("links to files", () => {
  it("shows a file of My files as a link the app opens, and edits it back as files:<id>", () => {
    const out = html("The [report](files:42) and the [scan](attachment:att1).");
    expect(out).toContain('data-file-link="42"');
    expect(out).toContain('href="#files-42"');
    expect(out).not.toContain('href="files:');
    expect(canEditFormatted("The [report](files:42).")).toBe(true);
    expect(docToNote(noteToDoc("The [report](files:42) and the [scan](attachment:att1)."))).toBe("The [report](files:42) and the [scan](attachment:att1).");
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

  it("holds tables, colours, highlights, underline, sub- and superscript", () => {
    for (const md of [
      "| a | b |\n|---|---|\n| 1 | 2 |",
      'Some <span style="color:#e03131">red</span> and <span style="color:red;background-color:#ffec99">both</span> text',
      "A <mark>default</mark> and <mark style=\"background-color:#b2f2bb\">green</mark> highlight",
      "H<sub>2</sub>O, x<sup>2</sup> and <u>underlined</u>",
      '<table>\n<tbody>\n<tr><th colspan="2">Head</th></tr>\n<tr><td rowspan="2" style="background-color:#eee">a <strong>b</strong></td><td>c<br>d</td></tr>\n<tr><td><a href="https://example.com">l</a></td></tr>\n</tbody>\n</table>',
    ]) {
      expect(canEditFormatted(md), md).toBe(true);
    }
  });

  it("writes colours, highlights and tables as the server keeps them", () => {
    const md = 'Some <span style="color:#e03131;background-color:#ffec99">x</span> <mark style="background-color:#b2f2bb">y</mark> <u>u</u> H<sub>2</sub>O';
    expect(docToNote(noteToDoc(md))).toBe(md);
    const merged = '<table>\n<tbody>\n<tr><th colspan="2">Head</th></tr>\n<tr><td style="color:#e03131">a &amp; b</td><td>c<br>d</td></tr>\n</tbody>\n</table>';
    expect(docToNote(noteToDoc(merged))).toBe(merged);
    // A table a pipe table can hold is written as one.
    expect(docToNote(noteToDoc("| a | b |\n| --- | --- |\n| 1 \\| x | **2** |"))).toBe("| a | b |\n| --- | --- |\n| 1 \\| x | **2** |");
  });

  it("holds what imports have: escapes, code with spaces, lists, no-break spaces, [[links]]", () => {
    for (const md of [
      "Line\\\n\\# Not a heading \\\nmore",
      "Use `VIP: 192.168.1.50 ` here",
      "1. **Update DNS**: change `host.example.com ` to point\n2. Next\n   ```\n   sudo apt update\n   ```",
      "A\u00a0B and \u00a0lead",
      "See [[Other note]] and [[abc123DEF456|label]]",
      "- a\n  - b\n    - c\n- d",
      "Path C:\\\\Users\\\\me and a\\_b and 3 < 4",
      "```mermaid\ngraph TD; A-->B\n```",
    ]) {
      expect(canEditFormatted(md), md).toBe(true);
    }
    expect(docToNote(noteToDoc("See [[Other note]]"))).toBe("See [[Other note]]");
  });

  it("leaves what it cannot hold to the Markdown text", () => {
    // A picture from elsewhere (shown as its text), a refused link, a mixed checklist, a coloured highlight's text colour.
    expect(canEditFormatted("![x](https://example.com/a.png)")).toBe(false);
    expect(canEditFormatted("[x](javascript:alert(1))")).toBe(false);
    expect(canEditFormatted("- [ ] task\n- plain")).toBe(false);
    expect(canEditFormatted('<mark style="color:red">x</mark>')).toBe(false);
  });

  it("writes text that would read as mark-up escaped", () => {
    const doc = { type: "doc", content: [{ type: "paragraph", content: [{ type: "text", text: "# not *a* heading_ [x] <b>" }] }] };
    const md = docToNote(doc);
    expect(md).toBe("\\# not \\*a\\* heading\\_ \\[x\\] \\<b>");
    expect(docToNote(noteToDoc(md))).toBe(md);
  });

  it("writes formatting around spaces as HTML tags", () => {
    const doc = { type: "doc", content: [{ type: "paragraph", content: [{ type: "text", text: "a " , marks: [{ type: "bold" }] }, { type: "text", text: "b" }] }] };
    expect(docToNote(doc)).toBe("<strong>a </strong>b");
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

describe("notes the editor would change without showing it", () => {
  it("open as Markdown when a table column is aligned, a link has a title, or a fence has more than a language", () => {
    for (const md of [
      "| a | b |\n| :---: | ---: |\n| 1 | 2 |",
      '[site](https://example.com "The site")',
      '- a [note](note:abc123DEF456 "hint")',
      '![pic](attachment:img1 "A title")',
      "```js title=app.js\nlet x = 1;\n```",
      "```c#\nvar x = 1;\n```",
    ]) {
      expect(canEditFormatted(md), md).toBe(false);
    }
  });

  it("still opens plain tables, links and fences formatted", () => {
    for (const md of ["| a | b |\n| --- | --- |\n| 1 | 2 |", "[site](https://example.com)", "```js\nlet x = 1;\n```", "```\nplain\n```"]) {
      expect(canEditFormatted(md), md).toBe(true);
    }
  });
});

describe("a note's HTML", () => {
  it("drops click targets written into a link by hand, keeping those its href gives", () => {
    const web = sanitizeNoteHtml('<a href="https://example.com" data-file-link="5" data-mail-link="mid:x@y" data-note-link="abc123DEF456">x</a>');
    expect(web).not.toContain("data-file-link");
    expect(web).not.toContain("data-mail-link");
    expect(web).not.toContain("data-note-link");
    const file = sanitizeNoteHtml('<a href="files:5" data-mail-link="mid:x@y">x</a>');
    expect(file).toContain('data-file-link="5"');
    expect(file).not.toContain("data-mail-link");
  });
});
