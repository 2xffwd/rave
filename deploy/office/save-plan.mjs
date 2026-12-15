// How the bridge gets an edited document out of an ArtCraft app in the format
// Rave asked for (README.md, "Formats"). Served beside bridge.html and tested
// in the frontend (src/lib/__tests__/officeSavePlan.test.ts).
//
// Upstream workarounds W6 (GridCraft and DeckCraft save one format only in
// host mode) and W7 (PhotoCraft's File > Save on the web is always a PSD),
// README.md, "Upstream workarounds".
//
// Rave's `open` message names the format to save in (`format`, from
// deploy/office/formats.json). Each app has one way of its own to write each
// format, found in its code for the pinned version:
//
//   wordcraft   its Save with a file name ({ path }): the name's extension
//               picks the writer (docx, docm, dotx, dotm, odt, ott, fodt, rtf)
//   gridcraft   Save writes only <title>.xlsx; anything else (xlsm, xltx,
//               xltm, csv, tsv) comes from file.saveBytes { format }, and Save
//               is run after it, its file dropped, so the app counts the
//               document as saved and signals the next change
//   deckcraft   Save keeps pptx, potx and ppsx; an opened .ppt would come
//               back as <title>.deckcraft, so pptx comes from file.saveBytes
//               { format: "pptx" }, as for GridCraft
//   pdfcraft    Save (always a PDF)
//   photocraft  no command API (W4): Quick Export (PNG, re-encoded as JPEG or
//               WebP in the bridge) for flat pictures, and File > Save for
//               the rest, which on the web downloads <name>.psd (.pcraft for
//               Paint.NET, .ora for Krita files) with the layers kept

const ext = (n) => ((n || "").match(/\.([^.]+)$/) || ["", ""])[1].toLowerCase();
const stem = (n) => (n || "").replace(/\.[^.]+$/, "");

/** The formats PhotoCraft's Quick Export gives (PNG, re-encoded for JPEG and WebP). */
const QUICK = new Set(["png", "jpg", "jpeg", "webp"]);
/** DeckCraft's Save writes these back under the opened name. */
const DECK_OWN = new Set(["pptx", "potx", "ppsx", "deckcraft"]);

/**
 * How to save the document opened as `opened` in format `to`:
 *   { via: "command", params, name }  the app's Save command, with params
 *   { via: "bytes", format, name }    file.saveBytes { format }, then Save to mark it saved
 *   { via: "quickExport", name }      PhotoCraft's Quick Export (key)
 *   { via: "fileSave", name }         PhotoCraft's File > Save (key)
 * `name` is the name of what Rave gets.
 */
export function savePlan(app, opened, to) {
  const from = ext(opened);
  const name = `${stem(opened) || "document"}.${to}`;
  switch (app) {
    case "wordcraft":
      return { via: "command", params: { path: name }, name };
    case "gridcraft":
      return to === "xlsx" ? { via: "command", params: {}, name } : { via: "bytes", format: to, name };
    case "deckcraft":
      return to === from && DECK_OWN.has(to) ? { via: "command", params: {}, name } : { via: "bytes", format: to, name };
    case "photocraft":
      return QUICK.has(to) ? { via: "quickExport", name } : { via: "fileSave", name };
    default:
      return { via: "command", params: {}, name };
  }
}

// An old binary file comes back in its OOXML successor (Rave before formats).
const SUCCESSOR = { doc: "docx", xls: "xlsx", ppt: "pptx" };

/**
 * What a file the app handed over (`name`) is, for a document opened as
 * `opened` to be saved as `to` (undefined: Rave did not say, as before):
 *   "document"  the document in the format Rave wants: to Rave
 *   "reroute"   the app's own Save in another format (GridCraft's xlsx for a
 *               CSV, DeckCraft's .deckcraft for a .ppt, WordCraft's lossy
 *               same-name Markdown, PhotoCraft's Quick Export PNG for a PSD):
 *               the bridge saves again by savePlan() and sends that
 *   "export"    anything else (PDF, PNG of a page, a copy): a download
 */
export function kindOfSave(app, opened, to, name) {
  const got = ext(name);
  const from = ext(opened);
  if (!to) return got === from || SUCCESSOR[from] === got ? "document" : "export";
  const plan = savePlan(app, opened, to);
  if (app === "photocraft") {
    // Downloads are matched by their whole name, the opened file's own.
    // Quick Export always names its file <name>.png (the bridge re-encodes it).
    const n = (name || "").toLowerCase();
    const png = `${stem(opened)}.png`.toLowerCase();
    if (plan.via === "quickExport") return n === png ? "document" : "export";
    if (n === plan.name.toLowerCase()) return "document";
    return n === png ? "reroute" : "export";
  }
  if (got === to) return "document";
  switch (app) {
    case "gridcraft":
      return got === "xlsx" ? "reroute" : "export";
    case "deckcraft":
      return got === "deckcraft" ? "reroute" : "export";
    case "wordcraft":
      return got === from ? "reroute" : "export";
    default:
      return "export";
  }
}

/** The bytes of a file.saveBytes answer (GridCraft: base64, DeckCraft: data). */
export function bytesOf(result) {
  const b64 = result && (typeof result.base64 === "string" ? result.base64 : typeof result.data === "string" ? result.data : null);
  if (b64 === null) throw new Error("the editor gave no file");
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out.buffer;
}
