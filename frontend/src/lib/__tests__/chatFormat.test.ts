import { describe, expect, it } from "vitest";
import {
  mentionTarget,
  allowedFormats,
  fromMatrix,
  codeBlock,
  insertLink,
  mentionAt,
  prefixLines,
  quoteBlock,
  roomSupports,
  toMatrix,
  wrapSelection,
  type FormatKind,
} from "../chatFormat";
import { sanitizeChatHtml } from "../sanitize";

describe("toMatrix", () => {
  it("sends plain text without HTML", () => {
    expect(toMatrix("  hello\nthere  ")).toEqual({ body: "hello\nthere", formatted: null, mentions: [] });
    expect(toMatrix("a < b & c").formatted).toBeNull();
    expect(toMatrix("snake_case_name and 2*3*4").formatted).toBeNull();
  });

  it("turns marks into HTML and keeps the text as typed in body", () => {
    const m = toMatrix("*bold* _italic_ ~gone~ `a*b*c` **also**");
    expect(m.body).toBe("*bold* _italic_ ~gone~ `a*b*c` **also**");
    expect(m.formatted).toBe("<strong>bold</strong> <em>italic</em> <del>gone</del> <code>a*b*c</code> <strong>also</strong>");
  });

  it("escapes HTML and keeps only web and mail links", () => {
    expect(toMatrix("*<b>x</b>*").formatted).toBe("<strong>&lt;b&gt;x&lt;/b&gt;</strong>");
    expect(toMatrix("[site](https://example.com/a?b=1&c=2)").formatted).toBe('<a href="https://example.com/a?b=1&amp;c=2">site</a>');
    expect(toMatrix("[x](javascript:alert(1))").formatted).toBeNull();
    expect(toMatrix('[x](https://example.com/"onmouseover=1)').formatted).toBeNull();
  });

  it("makes blocks: code, quotes, lists", () => {
    expect(toMatrix("```\nlet a = <b>;\n*x*\n```").formatted).toBe("<pre><code>let a = &lt;b&gt;;\n*x*</code></pre>");
    expect(toMatrix("> quoted *here*\n> more\nafter").formatted).toBe("<blockquote>quoted <strong>here</strong><br>more</blockquote>after");
    // The empty line after a quote only ends it; a second one is kept.
    expect(toMatrix("> quoted\n\nafter").formatted).toBe("<blockquote>quoted</blockquote>after");
    expect(toMatrix("> quoted\n\n\nafter").formatted).toBe("<blockquote>quoted</blockquote><br>after");
    expect(toMatrix("- one\n- two").formatted).toBe("<ul><li>one</li><li>two</li></ul>");
    expect(toMatrix("1. one\n2. two").formatted).toBe("<ol><li>one</li><li>two</li></ol>");
  });

  it("links picked mentions and lists them", () => {
    const m = toMatrix("Hi @Bob Smith and @Ann", {
      mentions: [
        { userId: "@bob:example.com", name: "Bob Smith" },
        { userId: "@ann:example.com", name: "Ann" },
        { userId: "@carl:example.com", name: "Carl" },
      ],
    });
    expect(m.formatted).toBe('Hi <a href="https://matrix.to/#/@bob:example.com">Bob Smith</a> and <a href="https://matrix.to/#/@ann:example.com">Ann</a>');
    expect(m.mentions.sort()).toEqual(["@ann:example.com", "@bob:example.com"]);
  });

  it("leaves marks a network does not take as typed", () => {
    const allowed = new Set<FormatKind>(["bold", "italic"]);
    const m = toMatrix("*b* ~s~ `c` @Bob", { allowed, mentions: [{ userId: "@bob:example.com", name: "Bob" }] });
    expect(m.formatted).toBe("<strong>b</strong> ~s~ `c` @Bob");
    // Still mentioned (m.mentions), only not linked.
    expect(m.mentions).toEqual(["@bob:example.com"]);
  });

  it("makes HTML the chat sanitizer keeps as it is", () => {
    const html = toMatrix("*a* _b_ ~c~ `d`\n> e\n- f\n1. g\n[h](https://example.com)").formatted!;
    expect(sanitizeChatHtml(html)).toBe(html.replace('href="https://example.com"', 'href="https://example.com" target="_blank" rel="noopener noreferrer"'));
  });
});

describe("room features", () => {
  it("allows everything without features, else what the network supports", () => {
    expect(allowedFormats(null).size).toBe(10);
    expect(allowedFormats({ file: {} }).size).toBe(10);
    const wa = allowedFormats({ formatting: { bold: 2, italic: 2, strikethrough: 2, inline_code: 2, code_block: 2, blockquote: 0, user_link: 2 } });
    expect([...wa].sort()).toEqual(["bold", "code", "codeBlock", "italic", "mention", "strike"]);
  });

  it("says whether replies and threads work", () => {
    expect(roomSupports(null, "thread")).toBe(true);
    expect(roomSupports({ reply: 2 }, "reply")).toBe(true);
    expect(roomSupports({ reply: 2 }, "thread")).toBe(false);
    expect(roomSupports({ thread: -1 }, "thread")).toBe(false);
  });
});

describe("editing helpers", () => {
  it("wraps and unwraps the selection", () => {
    expect(wrapSelection("say hi now", 4, 6, "*")).toEqual({ text: "say *hi* now", start: 5, end: 7 });
    expect(wrapSelection("say *hi* now", 5, 7, "*")).toEqual({ text: "say hi now", start: 4, end: 6 });
    expect(wrapSelection("", 0, 0, "`")).toEqual({ text: "``", start: 1, end: 1 });
  });

  it("prefixes lines for lists and quotes, and takes them off again", () => {
    expect(prefixLines("a\nb", 0, 3, () => "- ").text).toBe("- a\n- b");
    expect(prefixLines("- a\n- b", 0, 7, () => "- ").text).toBe("a\nb");
    expect(prefixLines("a\nb", 0, 3, (n) => `${n}. `).text).toBe("1. a\n2. b");
  });

  it("makes code blocks and links", () => {
    expect(codeBlock("see x here", 4, 5).text).toBe("see \n```\nx\n```\n here");
    const l = insertLink("go there", 3, 8);
    expect(l.text).toBe("go [there](https://)");
    expect(l.text.slice(l.start, l.end)).toBe("https://");
  });

  it("finds the mention being typed", () => {
    expect(mentionAt("hi @bo", 6)).toEqual({ query: "bo", start: 3 });
    expect(mentionAt("@", 1)).toEqual({ query: "", start: 0 });
    expect(mentionAt("mail a@b", 8)).toBeNull();
    expect(mentionAt("hi @bob there", 13)).toBeNull();
  });
});

describe("fromMatrix (editing a sent message)", () => {
  it("turns the HTML back into the composer's marks and mentions", () => {
    const text = "hi *bold* _it_ ~gone~ `code` @Bob Smith [site](https://example.com)\n> quoted\n- one\n- two";
    const out = toMatrix(text, { mentions: [{ userId: "@bob:example.com", name: "Bob Smith" }] });
    const back = fromMatrix(out.body, out.formatted);
    expect(back.text).toBe(text);
    expect(back.mentions).toEqual([{ userId: "@bob:example.com", name: "Bob Smith" }]);
  });

  it("keeps plain text, code blocks and numbered lists, and drops the reply fallback", () => {
    expect(fromMatrix("plain", null)).toEqual({ text: "plain", mentions: [] });
    expect(fromMatrix("x", "<pre><code>a\nb\n</code></pre>").text).toBe("```\na\nb\n```");
    expect(fromMatrix("x", "<ol><li>a</li><li>b</li></ol>").text).toBe("1. a\n2. b");
    expect(fromMatrix("x", "<mx-reply><blockquote>old</blockquote></mx-reply>new").text).toBe("new");
    expect(fromMatrix("x", '<a href="https://example.com">https://example.com</a>').text).toBe("https://example.com");
  });
});

describe("mentionTarget", () => {
  it("finds the person a matrix.to link points at", () => {
    expect(mentionTarget("https://matrix.to/#/@bo:example.com")).toBe("@bo:example.com");
    expect(mentionTarget("https://matrix.to/#/%40bo%3Aexample.com")).toBe("@bo:example.com");
    expect(mentionTarget("https://matrix.to/#/@whatsapp_lid-123:chat.example.com?via=example.com")).toBe("@whatsapp_lid-123:chat.example.com");
  });

  it("is null for rooms, events, other links and broken ids", () => {
    for (const href of [
      null,
      "",
      "https://matrix.to/#/!room:example.com",
      "https://matrix.to/#/!room:example.com/$event",
      "https://matrix.to/#/@bo:example.com/$event",
      "https://example.com/#/@bo:example.com",
      "https://matrix.to/#/@bo",
      "https://matrix.to/#/%E0%A4%A",
    ]) {
      expect(mentionTarget(href)).toBeNull();
    }
  });
});

describe("quoteBlock", () => {
  it("prefixes each line, keeps one empty line between paragraphs and trims the ends", () => {
    expect(quoteBlock("noon")).toBe("> noon");
    expect(quoteBlock("\n one  \r\n\n\n\ntwo\n\n")).toBe(">  one\n>\n> two");
    expect(quoteBlock("a\u00a0b")).toBe("> a b");
    expect(quoteBlock(" \n \n")).toBe("");
  });
});
