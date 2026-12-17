import { describe, expect, it, vi } from "vitest";

const fake = vi.hoisted(() => ({
  initialize: vi.fn(),
  parse: vi.fn(async (source: string) => {
    if (source.trim() === "ddsds") throw new Error("Parse error");
    return { diagramType: "flowchart" };
  }),
  // Like Mermaid: a work area in the page, left behind when drawing fails.
  render: vi.fn(async (id: string) => {
    const area = document.createElement("div");
    area.id = `d${id}`;
    area.innerHTML = `<svg id="${id}"><text>Syntax error in text</text></svg>`;
    document.body.appendChild(area);
    throw new Error("render failed");
  }),
}));
vi.mock("mermaid", () => ({ default: fake }));

import { renderMermaid } from "../mermaid";

describe("renderMermaid", () => {
  it("rejects a source Mermaid cannot read without drawing anything into the page", async () => {
    await expect(renderMermaid("ddsds", false)).rejects.toThrow();
    expect(fake.render).not.toHaveBeenCalled();
    expect(document.body.textContent).not.toContain("Syntax error");
  });

  it("removes what a failed drawing left in the page", async () => {
    await expect(renderMermaid("graph TD; A-->B", false)).rejects.toThrow();
    expect(document.querySelector('[id^="dnote-mermaid-"]')).toBeNull();
    expect(document.body.textContent).not.toContain("Syntax error");
  });
});
