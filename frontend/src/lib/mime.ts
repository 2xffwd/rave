/** Reading MIME messages in the browser: no server, no openpgp. */

/** A MIME entity: its headers (lower-case names, unfolded) and its body. */
function splitEntity(raw: string): { headers: Map<string, string>; body: string } {
  const m = /\r?\n\r?\n/.exec(raw);
  const head = m ? raw.slice(0, m.index) : raw;
  const body = m ? raw.slice(m.index + m[0].length) : "";
  const headers = new Map<string, string>();
  for (const line of head.replace(/\r?\n[ \t]+/g, " ").split(/\r?\n/)) {
    const colon = line.indexOf(":");
    if (colon > 0) {
      const name = line.slice(0, colon).trim().toLowerCase();
      if (!headers.has(name)) headers.set(name, line.slice(colon + 1).trim());
    }
  }
  return { headers, body };
}

/** A header parameter (`boundary`, `charset`), quoted or not. */
function param(value: string, name: string): string | null {
  const m = new RegExp(`(?:^|;)\\s*${name}\\s*=\\s*(?:"([^"]*)"|([^;\\s]*))`, "i").exec(value);
  return m ? (m[1] ?? m[2] ?? null) : null;
}

/** A leaf part's bytes: quoted-printable or base64 decoded (else as they are). */
function decodeBytes(body: string, encoding: string): Uint8Array {
  if (encoding === "base64") {
    const bin = atob(body.replace(/[^A-Za-z0-9+/=]/g, ""));
    return Uint8Array.from(bin, (c) => c.charCodeAt(0));
  }
  const enc = new TextEncoder();
  if (encoding === "quoted-printable") {
    const qp = body.replace(/=\r?\n/g, "");
    const out: number[] = [];
    for (let i = 0; i < qp.length; i++) {
      const hex = qp[i] === "=" ? qp.slice(i + 1, i + 3) : "";
      if (/^[0-9A-Fa-f]{2}$/.test(hex)) {
        out.push(parseInt(hex, 16));
        i += 2;
      } else out.push(...enc.encode(qp[i]));
    }
    return new Uint8Array(out);
  }
  return enc.encode(body);
}

function decodeText(bytes: Uint8Array, charset: string): string {
  try {
    return new TextDecoder(charset || "utf-8").decode(bytes);
  } catch {
    return new TextDecoder("utf-8").decode(bytes);
  }
}

/** A header word in RFC 2047 form (=?utf-8?B?...?= or ?Q?), decoded. */
export function decodeWords(value: string): string {
  // Space between two encoded words is not part of the text.
  return value
    .replace(/(\?=)\s+(?==\?)/g, "$1")
    .replace(/=\?([^?]+)\?([BbQq])\?([^?]*)\?=/g, (_, charset: string, kind: string, text: string) =>
      decodeText(
        kind.toUpperCase() === "B" ? decodeBytes(text, "base64") : decodeBytes(text.replace(/_/g, " "), "quoted-printable"),
        charset,
      ),
    );
}

/** A file name: `filename*` (RFC 2231, also split in pieces), `filename`, or `name`. */
function fileName(disposition: string, contentType: string): string | null {
  for (const header of [disposition, contentType]) {
    const key = header === disposition ? "filename" : "name";
    // name*=charset''text, name*0=..., name*1*=...: with a star (else plain).
    const pieces = [
      ...header.matchAll(new RegExp(`(?:^|;)\\s*${key}(?:\\*(\\d+))?(\\*)?\\s*=\\s*(?:"([^"]*)"|([^;\\s]*))`, "gi")),
    ].filter((m) => m[1] !== undefined || m[2] !== undefined);
    if (pieces.length > 0) {
      pieces.sort((a, b) => Number(a[1] ?? 0) - Number(b[1] ?? 0));
      let charset = "utf-8";
      const bytes: number[] = [];
      for (const [, , encoded, quoted, plain] of pieces) {
        let v = quoted ?? plain ?? "";
        const head = /^([^']*)'[^']*'/.exec(v);
        if (encoded && head) {
          charset = head[1] || charset;
          v = v.slice(head[0].length);
        }
        const raw = encoded ? decodeBytes(v.replace(/%([0-9A-Fa-f]{2})/g, "=$1"), "quoted-printable") : new TextEncoder().encode(v);
        bytes.push(...raw);
      }
      return decodeText(new Uint8Array(bytes), charset);
    }
    const v = param(header, key);
    if (v) return decodeWords(v);
  }
  return null;
}

/** A file in a message: an attachment, an inline image, a forwarded message. */
export type MimeFile = {
  filename: string;
  contentType: string;
  data: Uint8Array;
};

/** Bytes as base64. */
export function toBase64(data: Uint8Array): string {
  let bin = "";
  for (let i = 0; i < data.length; i += 0x8000) bin += String.fromCharCode(...data.subarray(i, i + 0x8000));
  return btoa(bin);
}

/**
 * A MIME body: a decrypted OpenPGP/MIME message (the entity inside the
 * encryption) or an attached message, as Rave and other mail programs send
 * it (a text part, or multipart with text, HTML and files; quoted-printable
 * and base64 decoded). Images the
 * HTML shows (cid:) are put in as data: URLs; other files, a forwarded
 * message too, come as attachments. Without MIME headers, the whole content
 * is the text.
 */
export function readMimeBody(raw: string): { text: string; html: string | null; attachments: MimeFile[] } {
  const found: { text: string | null; html: string | null } = { text: null, html: null };
  const files: (MimeFile & { contentId: string | null })[] = [];
  const walk = (entity: string, depth: number) => {
    const { headers, body } = splitEntity(entity);
    const ct = headers.get("content-type") ?? "text/plain";
    const type = ct.split(";")[0].trim().toLowerCase();
    if (type.startsWith("multipart/")) {
      const boundary = param(ct, "boundary");
      if (!boundary || depth > 8) return;
      // The parts between "--boundary" lines, up to "--boundary--".
      const parts: string[][] = [];
      let current: string[] | null = null;
      for (const line of body.split(/\r?\n/)) {
        const t = line.trimEnd();
        if (t === `--${boundary}--`) break;
        if (t === `--${boundary}`) {
          current = [];
          parts.push(current);
        } else current?.push(line);
      }
      for (const part of parts) walk(part.join("\r\n"), depth + 1);
      return;
    }
    const disposition = headers.get("content-disposition") ?? "";
    const encoding = (headers.get("content-transfer-encoding") ?? "").trim().toLowerCase();
    const bytes = decodeBytes(body, encoding);
    const isAttachment = /^attachment/i.test(disposition);
    if (!isAttachment && type === "text/plain" && found.text === null) {
      found.text = decodeText(bytes, param(ct, "charset") ?? "utf-8");
      return;
    }
    if (!isAttachment && type === "text/html" && found.html === null) {
      found.html = decodeText(bytes, param(ct, "charset") ?? "utf-8");
      return;
    }
    let filename = fileName(disposition, ct);
    if (!filename && type === "message/rfc822") {
      // A forwarded message: named after its subject.
      const subject = splitEntity(decodeText(bytes, "utf-8")).headers.get("subject");
      filename = `${(subject ? decodeWords(subject) : "message").replace(/[\\/:*?"<>|\x00-\x1f]+/g, "_").slice(0, 100)}.eml`;
    }
    const cid = headers.get("content-id")?.replace(/^<|>$/g, "") ?? null;
    files.push({ filename: filename ?? "attachment", contentType: type, data: bytes, contentId: cid });
  };
  if (!/^[\w-]+:/.test(raw)) return { text: raw, html: null, attachments: [] };
  walk(raw, 0);

  // Images the HTML shows by cid: in it, as data: URLs; not listed again.
  let html = found.html;
  const shown = new Set<(typeof files)[number]>();
  if (html !== null) {
    for (const f of files) {
      if (!f.contentId || !f.contentType.startsWith("image/")) continue;
      // The whole id: cid:logo is not in cid:logo2.
      const id = f.contentId.replace(/[.*+?^$()|[\]{}\\]/g, "\\$&");
      const ref = new RegExp(`cid:${id}(?=["'\\s)>]|$)`, "g");
      if (!ref.test(html)) continue;
      const dataUrl = `data:${f.contentType};base64,${toBase64(f.data)}`;
      html = html.replace(ref, () => dataUrl);
      shown.add(f);
    }
  }
  return {
    text: found.text ?? "",
    html,
    attachments: files.filter((f) => !shown.has(f)).map(({ filename, contentType, data }) => ({ filename, contentType, data })),
  };
}

/** An attached message (.eml): its headers as shown, and its body and files. */
export function readMessage(raw: string): {
  from: string | null;
  to: string | null;
  cc: string | null;
  date: string | null;
  subject: string | null;
  text: string;
  html: string | null;
  attachments: MimeFile[];
} {
  const { headers } = splitEntity(raw);
  const h = (name: string) => {
    const v = headers.get(name);
    return v ? decodeWords(v) : null;
  };
  // Without MIME headers its body is the text (readMimeBody wants headers first).
  const hasHeaders = /^[\w-]+:/.test(raw);
  const body = hasHeaders ? readMimeBody(raw) : { text: raw, html: null, attachments: [] };
  return { from: h("from"), to: h("to"), cc: h("cc"), date: h("date"), subject: h("subject"), ...body };
}
