import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
// The table and its generator (deploy/office): editorFormats.ts is made from them.
import { APPS, problems, render } from "../../../../deploy/office/gen-formats.mjs";
import { FORMATS, REVIEWED } from "@/lib/editorFormats";

const here = dirname(fileURLToPath(import.meta.url));
const office = (f: string) => join(here, "../../../../deploy/office", f);
const table = JSON.parse(readFileSync(office("formats.json"), "utf8"));

describe("the editors' format table (deploy/office/formats.json)", () => {
  it("has nothing wrong with it", () => {
    expect(problems(table)).toEqual([]);
  });

  it("is what editorFormats.ts was generated from (run node deploy/office/gen-formats.mjs)", () => {
    expect(readFileSync(join(here, "../editorFormats.ts"), "utf8")).toBe(render(table));
  });

  it("was checked against the ArtCraft versions the Dockerfile pins", () => {
    // A new pin needs the table checked again (README.md, "Upgrading ArtCraft"), then
    // `reviewed` raised to it.
    const docker = readFileSync(office("Dockerfile"), "utf8");
    const pinned: Record<string, string> = {};
    for (const app of APPS) {
      const m = docker.match(new RegExp(`^ARG ${app.toUpperCase()}=v[^:]+:([^:]+):[0-9a-f]{64}$`, "m"));
      expect(m, `ARG ${app.toUpperCase()} in the Dockerfile`).not.toBeNull();
      pinned[app] = m![1];
    }
    expect(REVIEWED).toEqual(pinned);
  });

  it("finds problems in a bad table", () => {
    const bad = {
      reviewed: { wordcraft: "1" },
      formats: { Doc: { app: "wordcraft", type: "x/y", save: "docx" }, odp: { app: "impress", type: "", save: 3 }, ods: { app: "gridcraft", type: "a/b", save: "docx" } },
    };
    const p = problems(bad).join("\n");
    expect(p).toMatch(/no version for gridcraft/);
    expect(p).toMatch(/Doc: extensions are lower case/);
    expect(p).toMatch(/Doc: saves as docx, which is not in the table/);
    expect(p).toMatch(/odp: unknown app impress/);
    expect(p).toMatch(/odp: no MIME type/);
    expect(p).toMatch(/odp: save is an extension or null/);
    expect(p).toMatch(/ods: saves as docx, which is not in the table/);
    expect(() => render(bad)).toThrow(/formats\.json/);
  });

  it("saves every writable format as one its own app opens again", () => {
    for (const [ext, f] of Object.entries(FORMATS)) {
      if (f.save === null) continue;
      expect(FORMATS[f.save]?.app, `${ext} → ${f.save}`).toBe(f.app);
    }
  });
});
