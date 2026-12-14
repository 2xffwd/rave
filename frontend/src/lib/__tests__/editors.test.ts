import { describe, expect, it } from "vitest";
import { editorFor, isExperimental, savedAs } from "@/lib/editors";

describe("the editors of Files", () => {
  it("open Word, Excel, PowerPoint, PDF and pictures, not other files", () => {
    expect(editorFor("Report.DOCX", false)?.app).toBe("wordcraft");
    expect(editorFor("old.doc", false)?.app).toBe("wordcraft");
    expect(editorFor("budget.xlsx", false)?.app).toBe("gridcraft");
    expect(editorFor("budget.xls", false)?.app).toBe("gridcraft");
    expect(editorFor("deck.pptx", false)?.app).toBe("deckcraft");
    expect(editorFor("deck.ppt", false)?.app).toBe("deckcraft");
    expect(editorFor("scan.pdf", false)?.app).toBe("pdfcraft");
    for (const n of ["a.png", "a.jpg", "a.jpeg", "a.webp", "a.gif", "a.heic"]) expect(editorFor(n, false)?.app).toBe("photocraft");
    for (const n of ["notes.txt", "page.html", "data.csv", "slides.odp", "noext", "archive.zip"]) expect(editorFor(n, false)).toBeNull();
  });

  it("leave PDFs to the preview on a phone", () => {
    expect(editorFor("scan.pdf", true)).toBeNull();
    expect(editorFor("Report.docx", true)?.app).toBe("wordcraft");
    expect(editorFor("photo.jpg", true)?.app).toBe("photocraft");
  });

  it("call picture editing experimental (no unsaved-changes signal)", () => {
    expect(isExperimental(editorFor("a.png", false)!)).toBe(true);
    expect(isExperimental(editorFor("a.docx", false)!)).toBe(false);
  });

  it("save old formats as their successor, as a change of format", () => {
    expect(savedAs("Report.doc", "application/msword")).toEqual({
      filename: "Report.docx",
      contentType: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      changed: true,
    });
    expect(savedAs("b.xls", "application/vnd.ms-excel").filename).toBe("b.xlsx");
    expect(savedAs("c.ppt", "application/vnd.ms-powerpoint", "c.pptx").filename).toBe("c.pptx");
    expect(savedAs("Photo.heic", "image/heic")).toMatchObject({ filename: "Photo.png", contentType: "image/png", changed: true });
    // Same format: same name, not a change.
    expect(savedAs("Report.docx", "x", "Report.docx")).toEqual({ filename: "Report.docx", contentType: "x", changed: false });
    // The bridge's name wins on the extension (a browser that cannot write WebP gives PNG).
    expect(savedAs("pic.webp", "image/webp", "pic.png")).toMatchObject({ filename: "pic.png", changed: true });
    expect(savedAs("pic.jpg", "image/jpeg", "pic.jpg").changed).toBe(false);
  });
});
