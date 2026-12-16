import { Fragment } from "react";
import { cn } from "@/lib/utils";

/**
 * The places an e-mail address may wrap: after the `@`, and before each
 * dot (and after a hyphen) in the domain, as typographers break addresses.
 * Each piece ends at one of those places.
 */
export function addressPieces(address: string): string[] {
  const at = address.lastIndexOf("@");
  if (at <= 0) return [address];
  const local = address.slice(0, at + 1);
  const domain = address.slice(at + 1);
  // "harborfinch.example.com" -> ["harborfinch", ".example", ".com"]; a hyphen stays with what comes before.
  const parts = domain.split(/(?=\.)|(?<=-)/).filter(Boolean);
  return [local, ...parts];
}

/**
 * An e-mail address that wraps where an address should ([`addressPieces`])
 * instead of mid-word: `<wbr>` at those places, and only an address part
 * that is wider than the whole line on its own breaks anywhere.
 */
export function BreakableAddress({ address, className }: { address: string; className?: string }) {
  const pieces = addressPieces(address);
  return (
    <span className={cn("break-words", className)}>
      {pieces.map((p, i) => (
        <Fragment key={i}>
          {i > 0 && <wbr />}
          {p}
        </Fragment>
      ))}
    </span>
  );
}
