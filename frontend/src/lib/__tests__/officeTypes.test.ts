import { describe, expect, it } from "vitest";
import { officeKind } from "../officeTypes";

const DOCX = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

describe("officeKind", () => {
  it("needs content type and file name to agree, as the server does", () => {
    expect(officeKind(DOCX, "Report.DOCX")).toBe("document");
    expect(officeKind(DOCX, null)).toBe("document");
    expect(officeKind("application/msword", "sheet.xlsx")).toBe("spreadsheet");
    expect(officeKind(DOCX, "setup.exe")).toBeNull();
    expect(officeKind("application/octet-stream", "slides.pptx")).toBe("presentation");
    expect(officeKind("application/octet-stream; name=x", "deck.odp")).toBe("presentation");
    expect(officeKind("application/octet-stream", "tool.exe")).toBeNull();
    expect(officeKind("application/octet-stream", null)).toBeNull();
    expect(officeKind("application/vnd.ms-excel.sheet.macroEnabled.12", "Model.xlsm")).toBe("spreadsheet");
    expect(officeKind("application/octet-stream", "form.xltx")).toBe("spreadsheet");
    expect(officeKind("application/vnd.ms-excel.template.macroEnabled.12", null)).toBe("spreadsheet");
    expect(officeKind("image/png", "photo.docx")).toBeNull();
    expect(officeKind("text/csv", "data.csv")).toBeNull();
    expect(officeKind("text/rtf", "letter.rtf")).toBe("document");
    expect(officeKind("application/vnd.ms-excel", "old.xls")).toBe("spreadsheet");
  });
});
