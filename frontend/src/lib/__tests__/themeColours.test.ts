import { describe, expect, it } from "vitest";
import { isThemeColour, stripThemeColoursFromHtml, stripThemeColoursFromStyle } from "../themeColours";

describe("theme colours", () => {
  it.each([
    // A code theme's plain text and backgrounds: dropped.
    ["#f8f8f2", true],
    ["#d4d4d4", true],
    ["#abb2bf", true],
    ["#e6e6e6", true],
    ["#ccc", true],
    ["#fff", true],
    ["#FFFFFF", true],
    ["#000", true],
    ["#1e1e1e", true],
    ["#282a36", true],
    ["rgb(248, 248, 242)", true],
    ["rgb(44,44,46)", true],
    ["rgba(255,255,255,0.08)", true],
    ["rgb(29 30 38)", true],
    ["hsl(0, 0%, 95%)", true],
    ["hsl(231 15% 18%)", true],
    ["white", true],
    ["black", true],
    ["whitesmoke", true],
    ["transparent", true],
    // Real colours and mid greys: kept.
    ["#e03131", false],
    ["red", false],
    ["#ffff00", false],
    ["#ffec99", false],
    ["#a6e22e", false],
    ["#9cdcfe", false],
    ["#e6f0ff", false],
    ["#808080", false],
    ["#868e96", false],
    ["gray", false],
    ["hsl(0,75%,60%)", false],
    ["rgb(198, 120, 221)", false],
    ["inherit", false],
    ["not a colour", false],
  ])("%s is a theme colour: %s", (colour, theme) => {
    expect(isThemeColour(colour)).toBe(theme);
  });

  it("drops them from styles and pasted HTML, nothing else", () => {
    expect(stripThemeColoursFromStyle("color: #f8f8f2; background-color: #272822; font-weight: bold")).toBe("font-weight: bold");
    expect(stripThemeColoursFromStyle("color:#a6e22e;background:#272822")).toBe("color:#a6e22e");
    const html = stripThemeColoursFromHtml('<pre><span style="color:#f8f8f2">plain</span> <span style="color:#f92672">key</span></pre><font color="#fff">x</font>');
    expect(html).toBe('<pre><span>plain</span> <span style="color:#f92672">key</span></pre><font>x</font>');
  });
});
