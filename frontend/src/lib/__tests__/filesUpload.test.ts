import { describe, expect, it } from "vitest";
import { collectDataTransfer, collectFileList, folderOf, baseName } from "../filesUpload";

/* Fake File System entries as browsers give them for a drop (webkitGetAsEntry). */
type FakeEntry = { isFile: boolean; isDirectory: boolean; name: string; file?: (ok: (f: File) => void) => void; createReader?: () => { readEntries: (ok: (e: FakeEntry[]) => void) => void } };

function fileEntry(name: string, text = name): FakeEntry {
  return { isFile: true, isDirectory: false, name, file: (ok) => ok(new File([text], name)) };
}

/** A directory whose reader gives its entries in batches of `batch` (Chrome: 100), then an empty one. */
function dirEntry(name: string, children: FakeEntry[], batch = 2): FakeEntry {
  return {
    isFile: false,
    isDirectory: true,
    name,
    createReader: () => {
      let at = 0;
      return {
        readEntries: (ok) => {
          const next = children.slice(at, at + batch);
          at += batch;
          setTimeout(() => ok(next), 0);
        },
      };
    },
  };
}

function transfer(entries: (FakeEntry | null)[], files: File[] = []): DataTransfer {
  return {
    items: entries.map((e, i) => ({ kind: "file", webkitGetAsEntry: () => e, getAsFile: () => files[i] ?? null })),
    files,
    types: ["Files"],
  } as unknown as DataTransfer;
}

describe("collecting what is dropped", () => {
  it("walks whole folders down, giving each file its path below the drop, and keeps empty folders", async () => {
    const tree = dirEntry("Project", [
      fileEntry("plan.docx"),
      dirEntry("Specs", [fileEntry("a.pdf"), fileEntry("b.pdf"), fileEntry("c.pdf")]),
      dirEntry("Empty", []),
    ]);
    const out = await collectDataTransfer(transfer([tree, fileEntry("loose.txt")]));
    expect(out.items.map((i) => i.path)).toEqual(["Project/plan.docx", "Project/Specs/a.pdf", "Project/Specs/b.pdf", "Project/Specs/c.pdf", "loose.txt"]);
    expect(out.items[1].file.name).toBe("a.pdf");
    expect(out.emptyFolders).toEqual(["Project/Empty"]);
  });

  it("reads every batch of a large folder (readEntries stops at an empty batch)", async () => {
    const many = Array.from({ length: 7 }, (_, i) => fileEntry(`f${i}.txt`));
    const out = await collectDataTransfer(transfer([dirEntry("Big", many, 3)]));
    expect(out.items).toHaveLength(7);
    expect(out.items.every((i) => i.path.startsWith("Big/"))).toBe(true);
  });

  it("uses the File System Access handles where there is no entry", async () => {
    const handle = {
      kind: "directory",
      name: "Photos",
      values: async function* () {
        yield { kind: "file", name: "a.jpg", getFile: async () => new File(["x"], "a.jpg") };
        yield { kind: "directory", name: "Old", values: async function* () {} };
      },
    };
    const dt = { items: [{ kind: "file", getAsFileSystemHandle: async () => handle, getAsFile: () => null }], files: [], types: ["Files"] } as unknown as DataTransfer;
    const out = await collectDataTransfer(dt);
    expect(out.items.map((i) => i.path)).toEqual(["Photos/a.jpg"]);
    expect(out.emptyFolders).toEqual(["Photos/Old"]);
  });

  it("falls back to the plain files of a drop without items", async () => {
    const f = new File(["x"], "only.txt");
    const out = await collectDataTransfer({ items: [], files: [f], types: ["Files"] } as unknown as DataTransfer);
    expect(out.items).toEqual([{ file: f, path: "only.txt" }]);
  });

  it("keeps the relative paths of a folder chosen in the file picker", () => {
    const a = new File(["x"], "a.txt");
    Object.defineProperty(a, "webkitRelativePath", { value: "Docs/sub/a.txt" });
    const b = new File(["y"], "b.txt");
    expect(collectFileList([a, b]).items.map((i) => i.path)).toEqual(["Docs/sub/a.txt", "b.txt"]);
  });

  it("splits paths", () => {
    expect(folderOf("a/b/c.txt")).toBe("a/b");
    expect(folderOf("c.txt")).toBe("");
    expect(baseName("a/b/c.txt")).toBe("c.txt");
  });
});
