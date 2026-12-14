import { act, render } from "@testing-library/react";
import { useState } from "react";
import { beforeAll, describe, expect, it } from "vitest";
import type { Editor } from "@tiptap/react";

import { RichTextEditor } from "../RichTextEditor";

// jsdom has no layout; ProseMirror asks for rects when scrolling the cursor into view.
beforeAll(() => {
  const noRects = () => [] as unknown as DOMRectList;
  const emptyRect = () => new DOMRect();
  Range.prototype.getClientRects = noRects;
  Range.prototype.getBoundingClientRect = emptyRect;
  Element.prototype.getClientRects = noRects;
});

const editorOf = () =>
  (document.querySelector(".ProseMirror") as unknown as { editor: Editor }).editor;

describe("RichTextEditor typing (#104)", () => {
  it("does not write its own edits back when they come back late, so text is not typed backwards", async () => {
    // The parent applies each change one step late, as a slow re-render (or an
    // Android keyboard's composing text) can make it: the editor already has
    // the next keystroke when the previous value comes back as `content`.
    let push: (html: string) => void = () => {};
    function Harness() {
      const [body, setBody] = useState("<p></p>");
      push = setBody;
      return <RichTextEditor content={body} onChange={() => {}} />;
    }
    render(<Harness />);
    await act(async () => {});
    const emittedValues: string[] = [];
    const editor = editorOf();
    editor.on("update", () => emittedValues.push(editor.getHTML()));

    for (const ch of ["h", "e", "j"]) {
      await act(async () => {
        editor.commands.insertContent(ch);
      });
      // The previous value arrives only now.
      const late = emittedValues[emittedValues.length - 2];
      if (late) await act(async () => push(late));
    }
    expect(editor.getText()).toBe("hej");
    expect(editor.state.selection.from).toBe(editor.state.doc.content.size - 1);
  });

  it("still takes content that comes from outside, such as an opened draft", async () => {
    let push: (html: string) => void = () => {};
    function Harness() {
      const [body, setBody] = useState("<p>first</p>");
      push = setBody;
      return <RichTextEditor content={body} onChange={setBody} />;
    }
    render(<Harness />);
    await act(async () => {});
    await act(async () => push("<p>an opened draft</p>"));
    expect(editorOf().getText()).toBe("an opened draft");
  });
});
