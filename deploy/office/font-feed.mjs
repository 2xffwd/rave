// rave-office's bundled fonts for the editors (W8, README "Upstream
// workarounds"). WordCraft and DeckCraft on the web know only the fonts built
// into them and what the user adds; Arial, Times New Roman, Calibri and the
// like are drawn in other faces with other metrics, so lines break elsewhere.
// The image serves free metric-compatible fonts from this origin
// (/fonts/<hash>/, fonts.json lists them) and the bridge hands them to the app
// through its font.add command before the document opens.
//
// WordCraft keeps added fonts in its own IndexedDB and loads them again on
// the next start, so faces it lists already are not sent twice. DeckCraft
// keeps them for the session only.

// The apps that take fonts, and how.
export const FONT_APPS = {
  wordcraft: { persists: true, params: (file, data) => ({ name: file, data }) },
  deckcraft: { persists: false, params: (_file, data) => ({ data }) },
};

// The face files of fonts.json ({ families: [{ family, faces: [file, ...] }] }).
export function fontFiles(manifest) {
  const out = [];
  for (const f of (manifest && Array.isArray(manifest.families) ? manifest.families : [])) {
    for (const file of (Array.isArray(f.faces) ? f.faces : [])) {
      // Plain file names in the same directory only.
      if (typeof file === 'string' && /^[A-Za-z0-9._-]+\.(ttf|otf)$/.test(file) && !out.includes(file)) out.push(file);
    }
  }
  return out;
}

// The files `app` still needs: all of them, less those WordCraft has already
// (its font.list { all: true } answer: { fonts: [{ file }], families: [name] }):
// a file it lists as added, or every face of a family it knows.
export function filesToAdd(app, manifest, listed) {
  if (!FONT_APPS[app]) return [];
  const keeps = FONT_APPS[app].persists && listed;
  const strings = (a) => (Array.isArray(a) ? a.filter((x) => typeof x === 'string') : []);
  const haveFiles = new Set(keeps ? strings((listed.fonts || []).map((f) => f && f.file)) : []);
  const haveFamilies = new Set(keeps ? strings(listed.families).map((f) => f.toLowerCase()) : []);
  const skip = new Set();
  for (const f of (manifest && Array.isArray(manifest.families) ? manifest.families : [])) {
    if (typeof f.family === 'string' && haveFamilies.has(f.family.toLowerCase())) fontFiles({ families: [f] }).forEach((x) => skip.add(x));
  }
  return fontFiles(manifest).filter((f) => !haveFiles.has(f) && !skip.has(f));
}

const base64 = (blob) => new Promise((resolve, reject) => {
  const r = new FileReader();
  r.onload = () => resolve(String(r.result).slice(String(r.result).indexOf(',') + 1));
  r.onerror = () => reject(r.error);
  r.readAsDataURL(blob);
});

// Hand the bundled fonts to the app: `run(cmd, params)` runs one of its
// commands, `base` is the fonts' directory (ending in /). A font that fails
// is skipped; the rest still go. Answers { added, skipped, failed }.
export async function feedFonts(app, run, base, fetchImpl = fetch) {
  const how = FONT_APPS[app];
  const result = { added: [], skipped: 0, failed: [] };
  if (!how || !base) return result;
  const manifest = await (await fetchImpl(`${base}fonts.json`)).json();
  let listed = null;
  if (how.persists) {
    try { listed = await run('font.list', { all: true }); } catch { listed = null; }
  }
  const files = filesToAdd(app, manifest, listed);
  result.skipped = fontFiles(manifest).length - files.length;
  // Fetched together, added one by one (each add lays the document out again).
  const bodies = files.map((file) => fetchImpl(`${base}${file}`).then((r) => {
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    return r.blob();
  }));
  for (const b of bodies) b.catch(() => {}); // awaited below; no "unhandled" note meanwhile
  for (let i = 0; i < files.length; i++) {
    try {
      await run('font.add', how.params(files[i], await base64(await bodies[i])));
      result.added.push(files[i]);
    } catch (err) {
      const why = String((err && err.message) || err);
      // Kept from an earlier visit (WordCraft loads its stored fonts as it
      // starts, so font.list may not show them yet) or built in.
      if (/already (available|added)/i.test(why)) result.skipped += 1;
      else result.failed.push(`${files[i]}: ${why}`);
    }
  }
  return result;
}
