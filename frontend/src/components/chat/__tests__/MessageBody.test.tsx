import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { MentionContext, MessageBody } from "../MessageBody";

describe("MessageBody", () => {
  it("keeps a formatted message's text nodes over a re-render, so a selection in it stays", () => {
    const { container, rerender } = render(<MessageBody body="Hello there" formatted="<b>Hello</b> there" />);
    const node = container.querySelector("b")!.firstChild;
    rerender(<MessageBody body="Hello there" formatted="<b>Hello</b> there" />);
    expect(container.querySelector("b")!.firstChild).toBe(node);
  });

  it("links web addresses in plain bodies, leaving sentence punctuation out", () => {
    render(<MessageBody body={"See https://example.com/a?b=1. And (https://example.org/wiki/Foo_(bar))"} />);
    const links = screen.getAllByRole("link");
    expect(links.map((a) => a.getAttribute("href"))).toEqual(["https://example.com/a?b=1", "https://example.org/wiki/Foo_(bar)"]);
    expect(links[0].getAttribute("rel")).toBe("noopener noreferrer");
    expect(document.body.textContent).toContain("b=1. And (");
  });

  it("leaves text without addresses alone", () => {
    render(<MessageBody body="no links here" />);
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("opens the chat with a mentioned person instead of matrix.to, ctrl-clicks and other links aside", () => {
    const onMention = vi.fn();
    const html =
      'Hi <a href="https://matrix.to/#/@bo:example.com">Bo</a>, see <a href="https://example.com/x">this</a> and <a href="https://matrix.to/#/!room:example.com">a room</a>';
    render(
      <MentionContext.Provider value={onMention}>
        <MessageBody body="Hi Bo" formatted={html} />
      </MentionContext.Provider>,
    );
    const bo = screen.getByRole("link", { name: "Bo" });
    expect(fireEvent.click(bo)).toBe(false);
    expect(onMention).toHaveBeenCalledWith("@bo:example.com", "Bo");
    // Ctrl-click keeps the link's own behaviour.
    expect(fireEvent.click(bo, { ctrlKey: true })).toBe(true);
    expect(fireEvent.click(screen.getByRole("link", { name: "this" }))).toBe(true);
    expect(fireEvent.click(screen.getByRole("link", { name: "a room" }))).toBe(true);
    expect(onMention).toHaveBeenCalledTimes(1);
  });

  it("lets a link to a person whose text reads as an address open as a link", () => {
    const onMention = vi.fn();
    const html =
      '<a href="https://matrix.to/#/@mallory:evil.example">https://intranet.example/reset</a> <a href="https://matrix.to/#/@mallory:evil.example">www.bank.example</a> <a href="https://matrix.to/#/@mallory:evil.example">bank.example/login</a> <a href="https://matrix.to/#/@bo:example.com">@bo</a>';
    render(
      <MentionContext.Provider value={onMention}>
        <MessageBody body="x" formatted={html} />
      </MentionContext.Provider>,
    );
    // (The sanitizer also writes the real host after such text.)
    for (const name of ["https://intranet.example/reset (matrix.to)", "www.bank.example (matrix.to)", "bank.example/login (matrix.to)"]) {
      expect(fireEvent.click(screen.getByRole("link", { name }))).toBe(true);
    }
    expect(onMention).not.toHaveBeenCalled();
    expect(fireEvent.click(screen.getByRole("link", { name: "@bo" }))).toBe(false);
    expect(onMention).toHaveBeenCalledWith("@bo:example.com", "@bo");
  });

  it("links web addresses in formatted messages too, but not inside links or code", () => {
    render(
      <MessageBody
        body="x"
        formatted={'<p>Updated https://example.com/roadmap.</p><ul><li>One <a href="https://example.org/a">here</a></li><li><code>https://example.net/c</code></li></ul>'}
      />,
    );
    const links = screen.getAllByRole("link");
    expect(links.map((a) => a.getAttribute("href"))).toEqual(["https://example.com/roadmap", "https://example.org/a"]);
    expect(links[0].getAttribute("target")).toBe("_blank");
    expect(links[0].getAttribute("rel")).toBe("noopener noreferrer");
    expect(screen.getByText("https://example.net/c").tagName).toBe("CODE");
  });
  it("leaves mention links alone without a handler", () => {
    render(<MessageBody body="Hi" formatted={'<a href="https://matrix.to/#/@bo:example.com">Bo</a>'} />);
    expect(fireEvent.click(screen.getByRole("link", { name: "Bo" }))).toBe(true);
  });
});
