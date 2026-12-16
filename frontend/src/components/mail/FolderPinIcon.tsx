import type { SVGProps } from "react";

/**
 * A folder with a pin in its lower right corner, drawn like the lucide icons
 * (24 grid, 2 wide round strokes). The folder outline stops short of the pin,
 * so the pin reads at the sidebar's 16 px. Lucide has no folder-pin.
 */
export function FolderPinIcon(props: SVGProps<SVGSVGElement>) {
  return (
    <svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" data-icon="folder-pin"
      stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" {...props}>
      <path d="M11 20H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H20a2 2 0 0 1 2 2" />
      <path d="M14.5 11.5h7" />
      <path d="M16 11.5v3l-2 2V18h8v-1.5l-2-2v-3" />
      <path d="M18 18v4" />
    </svg>
  );
}
