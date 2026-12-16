import { describe, expect, it } from "vitest";
import { render } from "@testing-library/react";
import { BreakableAddress, addressPieces } from "../BreakableAddress";

describe("BreakableAddress", () => {
  it("breaks after the @ and before each dot of the domain", () => {
    expect(addressPieces("eleanor@harborfinch.example")).toEqual(["eleanor@", "harborfinch", ".example"]);
    expect(addressPieces("a.b@mail.harbor-finch.example.com")).toEqual(["a.b@", "mail", ".harbor-", "finch", ".example", ".com"]);
  });

  it("leaves what is no address whole", () => {
    expect(addressPieces("Eleanor Harbor")).toEqual(["Eleanor Harbor"]);
    expect(addressPieces("@example")).toEqual(["@example"]);
    expect(addressPieces("")).toEqual([""]);
  });

  it("renders the address unchanged, with <wbr> at the break places and break-words as the last resort", () => {
    const { container } = render(<BreakableAddress address="eleanor@harborfinch.example" className="font-medium" />);
    const span = container.firstElementChild as HTMLElement;
    expect(span.textContent).toBe("eleanor@harborfinch.example");
    expect(span.querySelectorAll("wbr")).toHaveLength(2);
    expect(span.className).toContain("break-words");
    expect(span.className).not.toContain("break-all");
    expect(span.className).toContain("font-medium");
  });
});
