import { describe, expect, it } from "vitest";
import { EDITORS, SAVED_AS, editorFor, extOf, formatOf, isExperimental, isReadOnlyFormat, needsFormatsBridge, saveFormatOf, savedAs } from "@/lib/editors";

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
    for (const n of ["notes.txt", "page.html", "notes.md", "slides.odp", "deck.pptm", "noext", "archive.zip"]) expect(editorFor(n, false)).toBeNull();
  });

  it("open every format the apps open and save, as the table has it", () => {
    for (const n of ["a.odt", "a.rtf", "a.docm", "a.dotx"]) expect(editorFor(n, false)?.app).toBe("wordcraft");
    for (const n of ["a.csv", "a.tsv", "a.xlsm", "a.ods", "a.xlsb"]) expect(editorFor(n, false)?.app).toBe("gridcraft");
    for (const n of ["a.potx", "a.ppsx", "a.pps"]) expect(editorFor(n, false)?.app).toBe("deckcraft");
    for (const n of ["a.psd", "a.psb", "a.tif", "a.TIFF", "a.exr", "a.dng", "a.kra", "a.bmp", "a.afphoto"]) expect(editorFor(n, false)?.app).toBe("photocraft");
    // Opened by an app, but not offered (a lossy re-export, or not a document).
    expect(formatOf("notes.md")).toMatchObject({ app: "wordcraft", save: "docx", offer: false });
    expect(EDITORS.md).toBeUndefined();
  });

  it("know which formats are saved as themselves, as another, or not at all", () => {
    for (const n of ["a.docx", "a.odt", "a.rtf", "a.xlsx", "a.xlsm", "a.csv", "a.pptx", "a.potx", "a.pdf", "a.png", "a.jpg", "a.psd"]) {
      expect(saveFormatOf(n)).toBe(extOf(n));
    }
    expect(saveFormatOf("a.doc")).toBe("docx");
    expect(saveFormatOf("a.ods")).toBe("xlsx");
    expect(saveFormatOf("a.ppt")).toBe("pptx");
    expect(saveFormatOf("a.tiff")).toBe("psd");
    expect(saveFormatOf("a.psb")).toBe("psd");
    expect(saveFormatOf("a.pdn")).toBe("pcraft");
    expect(saveFormatOf("a.kra")).toBe("ora");
    expect(saveFormatOf("a.heic")).toBe("png");
    expect(saveFormatOf("a.afphoto")).toBeNull();
    expect(isReadOnlyFormat("a.afdesign")).toBe(true);
    expect(isReadOnlyFormat("a.psd")).toBe(false);
    expect(saveFormatOf("a.zip")).toBeUndefined();
    expect(SAVED_AS.doc).toEqual({ ext: "docx", type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document" });
    expect(SAVED_AS.docx).toBeUndefined();
    expect(SAVED_AS.afphoto).toBeUndefined();
  });

  it("need a rave-office with formats.json for anything beyond the first formats", () => {
    for (const n of ["a.docx", "a.doc", "a.xls", "a.ppt", "a.pdf", "a.png", "a.heic"]) expect(needsFormatsBridge(n)).toBe(false);
    for (const n of ["a.odt", "a.csv", "a.psd", "a.tiff"]) expect(needsFormatsBridge(n)).toBe(true);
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

  it("name the new formats' saves, before and after", () => {
    // Native: a new version under its own name and type.
    expect(savedAs("Letter.odt", "application/vnd.oasis.opendocument.text", "Letter.odt")).toEqual({ filename: "Letter.odt", contentType: "application/vnd.oasis.opendocument.text", changed: false });
    expect(savedAs("data.csv", "text/csv")).toEqual({ filename: "data.csv", contentType: "text/csv", changed: false });
    expect(savedAs("art.psd", "image/vnd.adobe.photoshop", "art.psd").changed).toBe(false);
    // Another format: the note before saving and the file after it agree.
    expect(savedAs("scan.tiff", "image/tiff")).toEqual({ filename: "scan.psd", contentType: "image/vnd.adobe.photoshop", changed: true });
    expect(savedAs("scan.tiff", "image/tiff", "scan.psd")).toEqual({ filename: "scan.psd", contentType: "image/vnd.adobe.photoshop", changed: true });
    expect(savedAs("budget.ods", "application/vnd.oasis.opendocument.spreadsheet")).toMatchObject({ filename: "budget.xlsx", changed: true });
    // GridCraft names an imported workbook "<name> (imported).xlsx": the extension counts, not the name.
    expect(savedAs("old.xls", "application/vnd.ms-excel", "old (imported).xlsx")).toMatchObject({ filename: "old.xlsx", changed: true });
    expect(savedAs("paint.pdn", "application/octet-stream", "paint.pcraft")).toMatchObject({ filename: "paint.pcraft", changed: true });
    // Read-only: nothing to rename (Rave does not save it).
    expect(savedAs("logo.afdesign", "application/octet-stream")).toMatchObject({ filename: "logo.afdesign", changed: false });
  });
});
