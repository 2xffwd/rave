import { describe, expect, it, vi } from "vitest";
// rave-office's bridge module (deploy/office): served beside bridge.html, tested here.
import { guardLinks, isBlocked } from "../../../../deploy/office/link-guard.mjs";

/** A same-document frame standing in for an ArtCraft app frame, with window.open stubbed. */
function appFrame() {
  const f = document.createElement("iframe");
  document.body.appendChild(f);
  const win = f.contentWindow as Window & typeof globalThis;
  const open = vi.fn(() => null);
  win.open = open as unknown as typeof win.open;
  const blocked: string[] = [];
  guardLinks(win, (url: string) => blocked.push(url));
  return { win, open, blocked };
}

describe("rave-office's link guard (upstream workaround W2)", () => {
  it("knows the community hosts, not others", () => {
    for (const u of ["https://discord.gg/artcraft", "https://discord.com/invite/x", "https://www.discord.com/", "https://cdn.discordapp.com/a"]) expect(isBlocked(u, "https://office.example.com/")).toBe(true);
    for (const u of ["https://getartcraft.com/apps/deckcraft", "https://github.com/storytold/pdfcraft", "https://docs.example.com/discord.gg", "/help", "not a url ::"]) expect(isBlocked(u, "https://office.example.com/")).toBe(false);
  });

  it("blocks window.open to Discord and lets other links open", () => {
    const { win, open, blocked } = appFrame();
    expect(win.open("https://discord.gg/artcraft", "_blank")).toBeNull();
    expect(open).not.toHaveBeenCalled();
    expect(blocked).toEqual(["https://discord.gg/artcraft"]);
    win.open("https://getartcraft.com/apps/pdfcraft", "_blank");
    expect(open).toHaveBeenCalledWith("https://getartcraft.com/apps/pdfcraft", "_blank");
  });

  it("blocks link clicks and anchor.click() to Discord", () => {
    const { win, blocked } = appFrame();
    const a = win.document.createElement("a");
    a.href = "https://discord.com/invite/artcraft";
    win.document.body.appendChild(a);
    const ev = new win.MouseEvent("click", { bubbles: true, cancelable: true });
    a.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    a.click();
    expect(blocked).toEqual(["https://discord.com/invite/artcraft", "https://discord.com/invite/artcraft"]);
    const help = win.document.createElement("a");
    help.href = "https://github.com/storytold/wordcraft";
    win.document.body.appendChild(help);
    const ok = new win.MouseEvent("click", { bubbles: true, cancelable: true });
    help.addEventListener("click", (e) => e.preventDefault()); // jsdom would navigate otherwise
    help.dispatchEvent(ok);
    expect(blocked).toHaveLength(2);
  });

  it("guards a frame once", () => {
    const { win, open, blocked } = appFrame();
    guardLinks(win, (url: string) => blocked.push(`again ${url}`));
    win.open("https://discord.gg/x");
    expect(blocked).toEqual(["https://discord.gg/x"]);
    expect(open).not.toHaveBeenCalled();
  });
});
