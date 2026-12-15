import { afterEach, describe, expect, it, vi } from "vitest";
import { bodyImageOf, canCopyImages, copyImage, imageExtension, saveUrlAs } from "../bodyImage";

const ORIGIN = "https://mail.example.com";
const KEY = "0123456789abcdef0123456789abcdef";
/** base64url, as the server's sign_parts. */
const b64url = (s: string) => btoa(String.fromCharCode(...new TextEncoder().encode(s))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("bodyImageOf", () => {
  it("knows an inline (cid:) picture as the message's attachment, under a base path and with the account", () => {
    expect(bodyImageOf(`${ORIGIN}/rave/api/inline/${KEY}/3/sk%C3%A4rm%20bild.png?account_id=a%40b`, ORIGIN)).toEqual({
      src: `${ORIGIN}/rave/api/inline/${KEY}/3/sk%C3%A4rm%20bild.png?account_id=a%40b`,
      kind: "inline",
      part: "3",
      name: "skärm bild.png",
    });
    expect(bodyImageOf(`/api/inline/${KEY}/2/`, ORIGIN)).toMatchObject({ kind: "inline", part: "2", name: "image-2" });
  });

  it("names a proxied remote picture after the address it stands for", () => {
    const remote = "https://cdn.example.org/news/Katt%20%C3%A5.jpg?w=600";
    const src = `${ORIGIN}/api/img/abcdef/1800000000/0a1b2c/${b64url(remote)}`;
    expect(bodyImageOf(src, ORIGIN)).toEqual({ src, kind: "proxy", name: "Katt å.jpg" });
    // No name in the address: "image" (the server adds the type's extension).
    expect(bodyImageOf(`${ORIGIN}/api/img/abcdef/1800000000/0a1b2c/${b64url("https://cdn.example.org/")}`, ORIGIN)?.name).toBe("image");
    expect(bodyImageOf(`${ORIGIN}/api/img/abcdef/1800000000/0a1b2c/%%%`, ORIGIN)?.name).toBe("image");
  });

  it("takes data: pictures and pictures decrypted in this browser", () => {
    expect(bodyImageOf("data:image/jpeg;base64,/9j/AA==", ORIGIN)).toEqual({ src: "data:image/jpeg;base64,/9j/AA==", kind: "data", name: "image.jpg" });
    expect(bodyImageOf("data:image/svg+xml;base64,PHN2Zz4=", ORIGIN)?.name).toBe("image.svg");
    expect(bodyImageOf(`blob:${ORIGIN}/1234`, ORIGIN)).toMatchObject({ kind: "local" });
  });

  it("leaves another site's picture and other addresses to the browser", () => {
    expect(bodyImageOf("https://cdn.example.org/logo.png", ORIGIN)).toBeNull();
    expect(bodyImageOf(`https://evil.example/api/inline/${KEY}/1/x.png`, ORIGIN)).toBeNull();
    expect(bodyImageOf(`${ORIGIN}/api/files/3/content`, ORIGIN)).toBeNull();
    expect(bodyImageOf("data:text/html;base64,PGI+", ORIGIN)).toBeNull();
    expect(bodyImageOf("cid:logo@example.com", ORIGIN)).toBeNull();
  });

  it("gives each picture type its extension", () => {
    expect(["image/jpeg", "image/png", "image/gif", "image/webp", "image/x-unknown"].map(imageExtension)).toEqual(["jpg", "png", "gif", "webp", "png"]);
  });
});

describe("saving and copying", () => {
  it("Save as downloads the address under the name", () => {
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
      expect(this.getAttribute("href")).toBe("/api/inline/x/1/a.png");
      expect(this.download).toBe("a.png");
      expect(document.body.contains(this)).toBe(true);
    });
    saveUrlAs("/api/inline/x/1/a.png", "a.png");
    expect(click).toHaveBeenCalledTimes(1);
    expect(document.querySelector("a[download]")).toBeNull();
  });

  it("copies a picture as PNG where the clipboard takes pictures", async () => {
    expect(canCopyImages()).toBe(false);
    const write = vi.fn(async (items: ClipboardItem[]) => {
      const png = await (items[0] as unknown as { items: Record<string, Promise<Blob>> }).items["image/png"];
      expect(png.type).toBe("image/png");
    });
    vi.stubGlobal("ClipboardItem", class {
      constructor(readonly items: Record<string, Promise<Blob>>) {}
    });
    Object.defineProperty(navigator, "clipboard", { value: { write }, configurable: true });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(new Uint8Array([137, 80, 78, 71]), { headers: { "content-type": "image/png" } })));
    expect(canCopyImages()).toBe(true);
    await copyImage("/api/inline/x/1/a.png");
    expect(write).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledWith("/api/inline/x/1/a.png");

    // A picture that could not be fetched is not copied.
    vi.stubGlobal("fetch", vi.fn(async () => new Response("gone", { status: 404 })));
    write.mockImplementationOnce(async (items: ClipboardItem[]) => {
      await (items[0] as unknown as { items: Record<string, Promise<Blob>> }).items["image/png"];
    });
    await expect(copyImage("/api/inline/x/1/a.png")).rejects.toThrow("HTTP 404");
    Reflect.deleteProperty(navigator, "clipboard");
  });
});
