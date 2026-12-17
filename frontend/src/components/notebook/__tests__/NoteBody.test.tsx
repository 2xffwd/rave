import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { NoteBody } from "../NoteBody";

const mermaid = vi.hoisted(() => ({ renderMermaid: vi.fn() }));
vi.mock("@/lib/mermaid", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/mermaid")>()),
  ...mermaid,
}));
const api = vi.hoisted(() => ({ apiGet: vi.fn() }));
vi.mock("@/lib/api", async (orig) => ({ ...(await orig<typeof import("@/lib/api")>()), apiGet: api.apiGet }));

describe("Notes → a note's text as shown", () => {
  it("drops unsafe link addresses and keeps safe ones", () => {
    const md = [
      "[run](javascript:alert(1)) [data](data:text/html,<b>x</b>) [vb](  JaVaScRiPt:alert(2))",
      "",
      "[site](https://example.com/page) [mail](mailto:alice@example.com) [other note](note:abc123)",
      "",
      '<a href="javascript:alert(3)" onclick="alert(4)">raw</a> <img src="https://tracker.example.com/p.gif" alt="pixel">',
    ].join("\n");
    const onOpenNote = vi.fn();
    render(<NoteBody markdown={md} onOpenNote={onOpenNote} />);
    const body = screen.getByTestId("note-body");
    for (const a of Array.from(body.querySelectorAll("a"))) {
      const href = a.getAttribute("href") ?? "";
      expect(href).not.toMatch(/^\s*(javascript|data|vbscript):/i);
      expect(a.getAttribute("onclick")).toBeNull();
    }
    expect(body.innerHTML).not.toMatch(/javascript:/i);
    // Pictures from elsewhere are not loaded: their description stays.
    expect(body.querySelector("img")).toBeNull();
    expect(body.textContent).toContain("pixel");
    const site = screen.getByText("site");
    expect(site.getAttribute("href")).toBe("https://example.com/page");
    expect(site.getAttribute("rel")).toContain("noopener");
    expect(screen.getByText("mail").getAttribute("href")).toBe("mailto:alice@example.com");
    // Unsafe links stay as their text.
    expect(screen.getByText("run").getAttribute("href")).toBeNull();

    fireEvent.click(screen.getByText("other note"));
    expect(onOpenNote).toHaveBeenCalledWith("abc123", "here");
    // Ctrl/⌘+click or a middle click: in a new tab.
    fireEvent.click(screen.getByText("other note"), { ctrlKey: true });
    expect(onOpenNote).toHaveBeenLastCalledWith("abc123", "background");
    fireEvent(screen.getByText("other note"), new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 1 }));
    expect(onOpenNote).toHaveBeenCalledTimes(3);
  });

  it("opens the note a [[title]] or [[id]] link names", async () => {
    api.apiGet.mockResolvedValue([
      { id: "abc123DEF456", title: "Shopping list", parent_id: null },
      { id: "xyz789XYZ789", title: "Ideas", parent_id: null },
    ]);
    const onOpenNote = vi.fn();
    render(<NoteBody markdown="See [[shopping LIST]] and [[xyz789XYZ789|those]]." onOpenNote={onOpenNote} />);
    fireEvent.click(screen.getByText("shopping LIST"));
    await waitFor(() => expect(onOpenNote).toHaveBeenCalledWith("abc123DEF456", "here"));
    fireEvent.click(screen.getByText("those"));
    await waitFor(() => expect(onOpenNote).toHaveBeenCalledWith("xyz789XYZ789", "here"));
    expect(api.apiGet).toHaveBeenCalledWith("/notebook/titles");
  });

  it("draws a diagram again in the new colours when the app switches light/dark", async () => {
    mermaid.renderMermaid.mockReset();
    mermaid.renderMermaid.mockImplementation(async (_source: string, dark: boolean) => `<svg><text>${dark ? "dark" : "light"}</text></svg>`);
    document.documentElement.classList.add("dark");
    try {
      render(<NoteBody markdown={"```mermaid\ngraph TD; A-->B\n```"} onOpenNote={() => {}} />);
      await waitFor(() => expect(screen.getByTestId("note-mermaid").textContent).toBe("dark"));
      document.documentElement.classList.remove("dark");
      await waitFor(() => expect(screen.getByTestId("note-mermaid").textContent).toBe("light"));
      expect(mermaid.renderMermaid).toHaveBeenLastCalledWith("graph TD; A-->B", false);
    } finally {
      document.documentElement.classList.remove("dark");
    }
  });

  it("draws a mermaid block as a diagram, read-only, and shows the source when it cannot", async () => {
    mermaid.renderMermaid.mockImplementation(async (source: string) => {
      if (source.includes("broken")) throw new Error("parse error");
      return '<svg aria-roledescription="flowchart"><text>A to B</text></svg>';
    });
    const md = "Before\n\n```mermaid\ngraph TD; A-->B\n```\n\nBetween\n\n```mermaid\nbroken diagram\n```\n\n```js\nconst x = 1;\n```";
    render(<NoteBody markdown={md} onOpenNote={() => {}} />);
    const diagram = await screen.findByTestId("note-mermaid");
    expect(diagram.querySelector("svg")).not.toBeNull();
    expect(diagram.textContent).toContain("A to B");
    expect(mermaid.renderMermaid).toHaveBeenCalledWith("graph TD; A-->B", false);
    await waitFor(() => expect(screen.getByTestId("note-mermaid-source").textContent).toMatch(/could not|failed/i));
    expect(screen.getByTestId("note-mermaid-source").textContent).toContain("broken diagram");
    // Other code blocks stay code.
    const code = Array.from(screen.getByTestId("note-body").querySelectorAll("pre code")).map((c) => c.textContent);
    expect(code.at(-1)).toContain("const x = 1;");
    expect(screen.getByText("Before")).toBeTruthy();
    expect(screen.getByText("Between")).toBeTruthy();
  });

  it("opens attachments and files of My files in the viewer", () => {
    const onOpenFile = vi.fn();
    render(<NoteBody markdown="The [report](files:42) and the [scan](attachment:att1)." onOpenNote={() => {}} onOpenFile={onOpenFile} />);
    fireEvent.click(screen.getByText("report"));
    expect(onOpenFile).toHaveBeenLastCalledWith({ file: 42 });
    const scan = screen.getByText("scan");
    expect(fireEvent.click(scan)).toBe(false);
    expect(onOpenFile).toHaveBeenLastCalledWith({ attachment: "att1" });
    // Ctrl+click: the browser's own (a new tab with the attachment).
    expect(fireEvent.click(scan, { ctrlKey: true })).toBe(true);
    expect(onOpenFile).toHaveBeenCalledTimes(2);
  });
});
