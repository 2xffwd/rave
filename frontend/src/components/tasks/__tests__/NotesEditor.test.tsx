import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { NotesEditor } from "../NotesEditor";

describe("NotesEditor", () => {
  it("ticks a box in someone else's note without rewriting the rest (a table, an image)", async () => {
    const note =
      "Shared plan\n\n| Day | Where |\n|-----|-------|\n| 1   | Oslo  |\n\n![map](https://example.com/map.png)\n\n" +
      "* [ ] tent\n* [x] stove\n";
    const onTick = vi.fn();
    renderWithIntl(<NotesEditor id="notes" labelId="notes-label" value={note} readOnly plain tickable onChange={() => {}} onTick={onTick} />);
    fireEvent.click(await screen.findByRole("checkbox", { name: "Done: tent" }));
    await waitFor(() => expect(onTick).toHaveBeenCalledWith(note.replace("* [ ] tent", "* [x] tent")));
  });
});
