/*
 * Files sharing (#118): public links put into a message in place of
 * attachments ("Insert links" in Attach from Files).
 */

export interface InsertedLink {
  name: string;
  /** Already formatted ("12.4 MB"). */
  size: string;
  url: string;
}

function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&#39;");
}

/**
 * The links as the end of a body: HTML paragraphs with anchors (names and
 * URLs escaped), or plain lines. `note` (when the links expire) follows.
 */
export function linksBlock(links: InsertedLink[], html: boolean, note?: string): string {
  if (html) {
    const items = links.map((l) => `<p><a href="${escapeHtml(l.url)}">${escapeHtml(l.name)}</a> (${escapeHtml(l.size)})</p>`).join("");
    return items + (note ? `<p>${escapeHtml(note)}</p>` : "");
  }
  return ["", ...links.map((l) => `${l.name} (${l.size}): ${l.url}`), ...(note ? [note] : [])].join("\n") + "\n";
}

/** `body` with the block added at its end. */
export function appendLinks(body: string, block: string, html: boolean): string {
  if (!html) return body.replace(/\n*$/, "\n") + block;
  return body + block;
}
