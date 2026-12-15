import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";
// rave-office's bridge module (deploy/office): served beside bridge.html, tested here.
import { FONT_APPS, feedFonts, filesToAdd, fontFiles } from "../../../../deploy/office/font-feed.mjs";

const office = (name: string) => readFileSync(path.join(__dirname, "../../../../deploy/office", name), "utf8");
const MANIFEST = JSON.parse(office("fonts.json"));

describe("rave-office's bundled fonts (font-feed.mjs, W8)", () => {
  it("lists every face of fonts.json once, plain file names only", () => {
    const files = fontFiles(MANIFEST);
    expect(files).toContain("LiberationSans-Regular.ttf");
    expect(files).toContain("Carlito-BoldItalic.ttf");
    expect(files).toHaveLength(28);
    expect(new Set(files).size).toBe(files.length);
    expect(fontFiles({ families: [{ faces: ["../etc/passwd.ttf", "a/b.ttf", "ok.ttf", "ok.ttf", "x.woff"] }] })).toEqual(["ok.ttf"]);
    expect(fontFiles(null)).toEqual([]);
  });

  it("is for the apps that take fonts through font.add", () => {
    expect(Object.keys(FONT_APPS).sort()).toEqual(["deckcraft", "wordcraft"]);
    expect(filesToAdd("gridcraft", MANIFEST, null)).toEqual([]);
    expect(filesToAdd("photocraft", MANIFEST, null)).toEqual([]);
  });

  it("does not send WordCraft the fonts it already keeps", () => {
    const listed = { fonts: [{ file: "Carlito-Regular.ttf" }, { file: "Other.ttf" }] };
    const left = filesToAdd("wordcraft", MANIFEST, listed);
    expect(left).toHaveLength(27);
    expect(left).not.toContain("Carlito-Regular.ttf");
    // A family it knows already (loaded from its store): none of its faces.
    const known = filesToAdd("wordcraft", MANIFEST, { fonts: [], families: ["Inter", "liberation sans"] });
    expect(known).toHaveLength(24);
    expect(known.some((f) => f.startsWith("LiberationSans-"))).toBe(false);
    // DeckCraft keeps them for the session only: always all of them.
    expect(filesToAdd("deckcraft", MANIFEST, { ...listed, families: ["Carlito"] })).toHaveLength(28);
  });

  it("adds each face through the app's command, and goes on past one that fails", async () => {
    const manifest = { families: [{ family: "A", faces: ["A-Regular.ttf", "A-Bold.ttf", "Gone.ttf", "Kept.ttf"] }] };
    const fetchImpl = vi.fn(async (url: string) => {
      if (url.endsWith("fonts.json")) return new Response(JSON.stringify(manifest));
      if (url.endsWith("Gone.ttf")) return new Response("", { status: 404 });
      return new Response(new Uint8Array([1, 2, 3]));
    });
    const run = vi.fn(async (cmd: string, prm: { name?: string; data?: string }) => {
      if (cmd === "font.list") return { fonts: [], families: ["Inter"] };
      if (prm.name === "Kept.ttf") throw new Error("already available: A");
      return { families: ["A"] };
    });
    const result = await feedFonts("wordcraft", run, "./fonts/abc/", fetchImpl as unknown as typeof fetch);
    expect(fetchImpl).toHaveBeenCalledWith("./fonts/abc/fonts.json");
    expect(fetchImpl).toHaveBeenCalledWith("./fonts/abc/A-Bold.ttf");
    expect(run).toHaveBeenCalledWith("font.add", { name: "A-Regular.ttf", data: "AQID" });
    expect(result.added).toEqual(["A-Regular.ttf", "A-Bold.ttf"]);
    expect(result.skipped).toBe(1);
    expect(result.failed).toEqual(["Gone.ttf: HTTP 404"]);
  });

  it("sends DeckCraft the bytes alone, and nothing without a fonts directory", async () => {
    const fetchImpl = vi.fn(async (url: string) =>
      url.endsWith("fonts.json") ? new Response(JSON.stringify({ families: [{ faces: ["B.ttf"] }] })) : new Response(new Uint8Array([255])),
    );
    const run = vi.fn(async () => ({ faces: 1 }));
    expect((await feedFonts("deckcraft", run, "./fonts/abc/", fetchImpl as unknown as typeof fetch)).added).toEqual(["B.ttf"]);
    expect(run).toHaveBeenCalledWith("font.add", { data: "/w==" });
    expect(run).not.toHaveBeenCalledWith("font.list", expect.anything());
    expect((await feedFonts("deckcraft", run, "", fetchImpl as unknown as typeof fetch)).added).toEqual([]);
  });
});

describe("rave-office's frames and headers for local fonts", () => {
  it("passes local-fonts from the bridge to the app frame", () => {
    const allow = office("bridge.html").match(/editor\.allow = '([^']*)'/)?.[1] ?? "";
    expect(allow.split(";").map((t) => t.trim())).toEqual(
      expect.arrayContaining(["clipboard-read", "clipboard-write", "fullscreen", "focus-without-user-activation", "local-fonts"]),
    );
  });

  it("lets only its own origin use local fonts, and serves the fonts as fonts", () => {
    const conf = office("default.conf.template");
    expect(conf).toMatch(/add_header Permissions-Policy "local-fonts=\(self\)" always;/);
    expect(conf).toMatch(/font\/ttf ttf;/);
    // Nothing from elsewhere: the fonts come from this origin.
    expect(conf).toMatch(/connect-src 'self' data: blob:;/);
    expect(conf).toMatch(/font-src 'self' data: blob:;/);
  });

  it("names a licence for every bundled family, and the image fills in the fonts directory", () => {
    for (const f of MANIFEST.families) expect(["OFL-1.1", "Apache-2.0"], f.family).toContain(f.licence);
    const notice = office("NOTICE.txt");
    for (const f of MANIFEST.families) expect(notice, f.family).toContain(f.family);
    expect(office("bridge.html")).toContain("const FONTS_DIR = '@FONTS_DIR@';");
    expect(office("Dockerfile")).toContain('s#@FONTS_DIR@#./fonts/$hash/#');
  });
});
