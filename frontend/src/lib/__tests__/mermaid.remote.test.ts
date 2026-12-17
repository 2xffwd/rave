import { beforeAll, describe, expect, it, vi } from "vitest";
import mermaid from "mermaid";
import { localCss, mermaidLoadsRemote, renderMermaid, sanitizeDiagram } from "../mermaid";

// The real Mermaid here (not a mock): what matters is what its SVG contains.
// jsdom has no SVG layout, so the measuring calls Mermaid makes get fixed sizes.
beforeAll(() => {
  const box = { x: 0, y: 0, width: 80, height: 20, top: 0, left: 0, right: 80, bottom: 20 };
  for (const proto of [SVGElement.prototype, Element.prototype] as unknown as Record<string, unknown>[]) {
    proto.getBBox = () => box;
    proto.getComputedTextLength = () => 40;
    proto.getTotalLength = () => 100;
    proto.getPointAtLength = () => ({ x: 0, y: 0 });
  }
  (HTMLImageElement.prototype as unknown as { decode: () => Promise<void> }).decode = async () => {};
});

const REMOTE = /evil\.example/;

const imgShape = `flowchart TD\n  A@{ img: "https://evil.example/pixel.png", label: "x", pos: "t", w: 60, h: 60 } --> B`;
const themeCss = `%%{init: {"themeCSS": ".node rect{mask-image:url(https://evil.example/t.png)} @import url(https://evil.example/i.css);"}}%%\nflowchart TD\n  A --> B`;

describe("mermaidLoadsRemote", () => {
  it("refuses image nodes and url() in an init directive or the front matter", () => {
    expect(mermaidLoadsRemote(imgShape)).toBe(true);
    expect(mermaidLoadsRemote(`flowchart TD\n  B@{\n  "img": "/api/auth/logout"\n }`)).toBe(true);
    expect(mermaidLoadsRemote(themeCss)).toBe(true);
    expect(mermaidLoadsRemote(`%%{init: {"themeCSS": ".a{background:u\\\\72l(https://evil.example/x)}"}}%%\ngraph TD\nA-->B`)).toBe(true);
    expect(mermaidLoadsRemote(`---\nconfig:\n  themeCSS: ".a{background:url(https://evil.example/x)}"\n---\ngraph TD\nA-->B`)).toBe(true);
  });

  it("lets ordinary diagrams through", () => {
    expect(mermaidLoadsRemote("graph TD\n  A-->B")).toBe(false);
    expect(mermaidLoadsRemote(`flowchart TD\n  A@{ shape: rounded, label: "img: none" }`)).toBe(false);
    expect(mermaidLoadsRemote(`%%{init: {"theme": "forest"}}%%\ngraph TD\nA-->B`)).toBe(false);
  });
});

describe("renderMermaid with remote content", () => {
  it("does not draw (or fetch) an image node", async () => {
    const made = vi.spyOn(globalThis, "Image");
    await expect(renderMermaid(imgShape, false)).rejects.toThrow();
    expect(made).not.toHaveBeenCalled();
    made.mockRestore();
  });

  it("does not draw a diagram whose themeCSS loads from elsewhere", async () => {
    await expect(renderMermaid(themeCss, false)).rejects.toThrow();
  });

  it("drops click links from a drawn diagram", async () => {
    const svg = await renderMermaid(
      `flowchart TD\n  A --> B\n  click A href "javascript:alert(1)" "tip"\n  click B href "https://evil.example/" "tip" _top`,
      false,
    );
    expect(svg).toContain("<svg");
    expect(svg).not.toMatch(REMOTE);
    expect(svg).not.toMatch(/javascript:/);
    expect(svg).not.toMatch(/<a\b[^>]*\bhref=/);
    // Arrow heads are references inside the SVG and stay.
    expect(svg).toMatch(/url\(#/);
  });

  it("cleans what Mermaid draws for an image node and themeCSS, were they let through", async () => {
    mermaid.initialize({ startOnLoad: false, securityLevel: "strict", htmlLabels: false });
    for (const [i, source] of [imgShape, themeCss].entries()) {
      const { svg } = await mermaid.render(`remote-test-${i}`, source);
      expect(svg).toMatch(REMOTE);
      expect(sanitizeDiagram(svg)).not.toMatch(REMOTE);
    }
  });
});

describe("sanitizeDiagram", () => {
  it("keeps inline images and internal references, drops the rest", () => {
    const out = sanitizeDiagram(
      `<svg xmlns="http://www.w3.org/2000/svg"><style>.a{fill:url(#g)} .b{mask-image:url( "https://evil.example/c.png")} @import "https://evil.example/i.css"; .c{background:image-set("https://evil.example/s.png" 1x)} .d{background:u\\72l(https://evil.example/e.png)}</style>` +
        `<image href="data:image/png;base64,AAAA" width="1" height="1"/><image href="https://evil.example/p.png"/><image xlink:href="//evil.example/q.png"/>` +
        `<a href="https://evil.example/"><text>t</text></a><use href="https://evil.example/x.svg#a"/><use href="#ok"/>` +
        `<rect fill="url(https://evil.example/f.png)" style="stroke:red;background:url(https://evil.example/s.png)"/><path marker-end="url(#arrow)"/></svg>`,
    );
    expect(out).not.toMatch(REMOTE);
    expect(out).toContain("data:image/png;base64,AAAA");
    expect(out).toContain('marker-end="url(#arrow)"');
    expect(out).toContain("url(#g)");
    expect(out).toContain("<text>t</text>");
    expect(out).not.toMatch(/<a\b[^>]*href/);
  });

  it("leaves mail sanitising alone (the hooks are the diagram's own)", async () => {
    const { default: DOMPurify } = await import("dompurify");
    sanitizeDiagram("<svg></svg>");
    expect(DOMPurify.sanitize('<a href="https://example.com/">x</a>')).toContain('href="https://example.com/"');
  });

  it("localCss keeps internal references", () => {
    expect(localCss(".a{fill:url(#x)}")).toBe(".a{fill:url(#x)}");
    expect(localCss(".a{fill:url('#x')}")).toBe(".a{fill:url('#x')}");
    expect(localCss(".a{fill:URL(https://evil.example)}")).toBe(".a{fill:none}");
  });
});
