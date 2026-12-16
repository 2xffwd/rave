import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { AccountColourPicker } from "../AccountColour";

function picker(value: Parameters<typeof AccountColourPicker>[0]["value"], onChange = vi.fn()) {
  render(
    <>
      <span id="l">Colour in the inbox</span>
      <AccountColourPicker labelledBy="l" value={value} auto="green" onChange={onChange} />
    </>,
  );
  return onChange;
}

describe("an account's colour in the inbox", () => {
  it("offers automatic, every colour and no dot, with the current one checked", () => {
    picker("auto");
    const group = screen.getByRole("radiogroup", { name: "Colour in the inbox" });
    const radios = screen.getAllByRole("radio");
    expect(group).toBeTruthy();
    expect(radios).toHaveLength(10);
    expect(screen.getByRole("radio", { name: "Automatic" }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("radio", { name: "Teal" }).getAttribute("aria-checked")).toBe("false");
  });

  it("picking a colour or no dot saves that", () => {
    const onChange = picker("teal");
    expect(screen.getByRole("radio", { name: "Teal" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByRole("radio", { name: "Purple" }));
    expect(onChange).toHaveBeenLastCalledWith("purple");
    fireEvent.click(screen.getByRole("radio", { name: "No dot" }));
    expect(onChange).toHaveBeenLastCalledWith("none");
    fireEvent.click(screen.getByRole("radio", { name: "Automatic" }));
    expect(onChange).toHaveBeenLastCalledWith("auto");
  });
});
