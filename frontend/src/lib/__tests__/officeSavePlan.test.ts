import { describe, expect, it } from "vitest";
// rave-office's bridge module (deploy/office): served beside bridge.html, tested here.
import { bytesOf, kindOfSave, savePlan } from "../../../../deploy/office/save-plan.mjs";
import { FORMATS } from "@/lib/editorFormats";

describe("rave-office's save plan (bridge.html)", () => {
  it("saves each app's formats the way the app can write them", () => {
    expect(savePlan("wordcraft", "Letter.odt", "odt")).toEqual({ via: "command", params: { path: "Letter.odt" }, name: "Letter.odt" });
    expect(savePlan("wordcraft", "old.doc", "docx")).toEqual({ via: "command", params: { path: "old.docx" }, name: "old.docx" });
    expect(savePlan("gridcraft", "b.xlsx", "xlsx")).toMatchObject({ via: "command", name: "b.xlsx" });
    expect(savePlan("gridcraft", "b.xls", "xlsx")).toMatchObject({ via: "command", name: "b.xlsx" });
    expect(savePlan("gridcraft", "data.csv", "csv")).toEqual({ via: "bytes", format: "csv", name: "data.csv" });
    expect(savePlan("gridcraft", "m.xlsm", "xlsm")).toEqual({ via: "bytes", format: "xlsm", name: "m.xlsm" });
    expect(savePlan("deckcraft", "d.pptx", "pptx")).toMatchObject({ via: "command", name: "d.pptx" });
    expect(savePlan("deckcraft", "d.potx", "potx")).toMatchObject({ via: "command" });
    expect(savePlan("deckcraft", "d.ppt", "pptx")).toEqual({ via: "bytes", format: "pptx", name: "d.pptx" });
    expect(savePlan("pdfcraft", "s.pdf", "pdf")).toMatchObject({ via: "command" });
    expect(savePlan("photocraft", "p.png", "png")).toEqual({ via: "quickExport", name: "p.png" });
    expect(savePlan("photocraft", "p.jpg", "jpg")).toEqual({ via: "quickExport", name: "p.jpg" });
    expect(savePlan("photocraft", "p.heic", "png")).toEqual({ via: "quickExport", name: "p.png" });
    expect(savePlan("photocraft", "art.psd", "psd")).toEqual({ via: "fileSave", name: "art.psd" });
    expect(savePlan("photocraft", "scan.tiff", "psd")).toEqual({ via: "fileSave", name: "scan.psd" });
  });

  it("has a plan for every format of the table", () => {
    for (const [ext, f] of Object.entries(FORMATS)) {
      if (f.save === null) continue;
      const plan = savePlan(f.app, `x.${ext}`, f.save);
      expect(plan.name, ext).toBe(`x.${f.save}`);
      // PhotoCraft's File > Save on the web writes only these (README, "Formats").
      if (plan.via === "fileSave") expect(["psd", "pcraft", "ora"], ext).toContain(f.save);
      if (plan.via === "quickExport") expect(["png", "jpg", "jpeg", "webp"], ext).toContain(f.save);
    }
  });

  it("tells the document from exports and from the app's own Save in another format", () => {
    // Without a format from Rave (an older Rave): as before.
    expect(kindOfSave("wordcraft", "a.doc", undefined, "a.docx")).toBe("document");
    expect(kindOfSave("gridcraft", "a.xlsx", undefined, "a.pdf")).toBe("export");
    expect(kindOfSave("deckcraft", "a.ppt", undefined, "a.deckcraft")).toBe("export");
    // The format asked for.
    expect(kindOfSave("wordcraft", "a.odt", "odt", "a.odt")).toBe("document");
    expect(kindOfSave("wordcraft", "a.odt", "odt", "a.pdf")).toBe("export");
    expect(kindOfSave("wordcraft", "notes.md", "docx", "notes.md")).toBe("reroute");
    expect(kindOfSave("gridcraft", "d.csv", "csv", "d.csv")).toBe("document");
    expect(kindOfSave("gridcraft", "d.csv", "csv", "d.xlsx")).toBe("reroute");
    expect(kindOfSave("gridcraft", "d.csv", "csv", "d.html")).toBe("export");
    expect(kindOfSave("gridcraft", "o.xls", "xlsx", "o (imported).xlsx")).toBe("document");
    expect(kindOfSave("deckcraft", "d.ppt", "pptx", "d.deckcraft")).toBe("reroute");
    expect(kindOfSave("deckcraft", "d.ppt", "pptx", "d.pptx")).toBe("document");
    expect(kindOfSave("deckcraft", "d.pptx", "pptx", "d.pdf")).toBe("export");
    expect(kindOfSave("pdfcraft", "s.pdf", "pdf", "s_Redacted.pdf")).toBe("document");
    expect(kindOfSave("pdfcraft", "s.pdf", "pdf", "s_page_1.png")).toBe("export");
    // PhotoCraft: by the whole download name.
    expect(kindOfSave("photocraft", "p.jpg", "jpg", "p.png")).toBe("document");
    expect(kindOfSave("photocraft", "p.jpg", "jpg", "p.psd")).toBe("export");
    expect(kindOfSave("photocraft", "art.psd", "psd", "art.psd")).toBe("document");
    expect(kindOfSave("photocraft", "art.psd", "psd", "ART.PSD")).toBe("document");
    expect(kindOfSave("photocraft", "art.psd", "psd", "art.png")).toBe("reroute");
    expect(kindOfSave("photocraft", "art.psd", "psd", "Layer 1.png")).toBe("export");
    expect(kindOfSave("photocraft", "scan.tiff", "psd", "scan.psd")).toBe("document");
  });

  it("reads file.saveBytes answers of GridCraft and DeckCraft", () => {
    expect(new TextDecoder().decode(bytesOf({ name: "d.csv", base64: btoa("a,b\r\n") }))).toBe("a,b\r\n");
    expect(new Uint8Array(bytesOf({ data: btoa("PK") }))).toEqual(new Uint8Array([80, 75]));
    expect(() => bytesOf({})).toThrow();
  });
});
