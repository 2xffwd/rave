import { vi } from "vitest";
import type { ChatFileGroup, ChatFileItem, FileEntry, ImmichAccountView, ImmichAlbum, ImmichAsset, ImmichProblem, MailAttachmentGroup, MailAttachmentItem } from "@/types/files";

/*
 * A small Files server for tests (backend routes/files.rs): folders and
 * files in memory behind fetch, enough for the Files view, Save to Files
 * and Attach from Files.
 */

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

let nextId = 100;

export function entry(p: Partial<FileEntry> & { id: number; name: string }): FileEntry {
  const folder = p.kind === "folder";
  return {
    parent_id: null,
    kind: "file",
    file_type: folder ? "folder" : "other",
    size: folder ? 0 : 1234,
    mime: folder ? "" : "application/octet-stream",
    created_at: 1765000000,
    modified_at: 1765000000,
    trashed_at: null,
    etag: `e${p.id}`,
    version_id: folder ? null : p.id * 10,
    source: "upload",
    source_message: null,
    source_chat: null,
    tags: [],
    ...p,
  };
}

export const TAGS = [
  { id: "t1", name: "Receipts", color: "#e11d48", keyword: "receipts" },
  { id: "t2", name: "Work", color: "#2563eb", keyword: "work" },
];

export function mailItem(p: Partial<MailAttachmentItem> & { attachment_id: string; filename: string }): MailAttachmentItem {
  return {
    folder_id: "f-inbox",
    uid: 7,
    content_type: "application/pdf",
    size: 2048,
    file_type: "pdf",
    date: 1765000000,
    subject: "Invoice",
    from_name: "Alice",
    from_address: "alice@example.com",
    account: null,
    tags: [],
    ...p,
  };
}

export function chatItem(p: Partial<ChatFileItem> & { event_id: string; filename: string }): ChatFileItem {
  return {
    account: "main",
    room_id: "!book:example.com",
    room_name: "Book club",
    network: "signal",
    sender: "@bob:example.com",
    sender_name: "Bob",
    own: false,
    date: 1765000000,
    content_type: "application/pdf",
    size: 2048,
    file_type: "pdf",
    msgtype: "m.file",
    thumbnail: false,
    ...p,
  };
}

/** `offset` and `limit` of a list (the server's default 200). */
function page<T>(url: URL, all: T[]): T[] {
  const offset = Number(url.searchParams.get("offset") ?? 0);
  const limit = Number(url.searchParams.get("limit") ?? 200);
  return all.slice(offset, offset + limit);
}

export interface FilesServerOptions {
  items?: FileEntry[];
  groups?: MailAttachmentGroup[];
  /** Chat files by chat; `undefined`: chat is not set up (`available: false`). */
  chatGroups?: ChatFileGroup[];
  capabilities?: string[];
  /** OFFICE_EDITOR_URL: the editors are on (capability `office_editor`). */
  editorUrl?: string;
  /** The text inside files, by id: the search finds words in it too, with a snippet. */
  texts?: Record<number, string>;
  /** Thumbnail addresses (after /api, with the query) the server has none for: 415. Every other thumbnail is a small PNG. */
  noThumbs?: (string | RegExp)[];
  /** An Immich server connected (capability `immich`): its photos, albums and what the key may do. */
  immich?: { assets: ImmichAsset[]; albums?: ImmichAlbum[]; account?: Partial<ImmichAccountView>; problem?: ImmichProblem };
}

export function immichAsset(p: Partial<ImmichAsset> & { id: string; filename: string }): ImmichAsset {
  return {
    content_type: "image/jpeg",
    file_type: "images",
    media: "image",
    date: 1765000000,
    width: 1600,
    height: 1200,
    size: 46057,
    favorite: false,
    version: "th1",
    ...p,
  };
}

/** A thumbnail request: Files and mail attachments (`.../thumb`), chat media (`?thumbnail=`). */
function isThumb(url: URL, path: string): boolean {
  return path.endsWith("/thumb") || url.searchParams.has("thumbnail");
}


export function stubFilesServer({ items = [], groups = [], chatGroups, capabilities = ["files"], editorUrl, texts = {}, noThumbs = [], immich }: FilesServerOptions = {}) {
  if (immich && !capabilities.includes("immich")) capabilities = [...capabilities, "immich"];
  const state = { items: items.map((i) => ({ ...i, tags: [...i.tags] })), groups };
  const live = () => state.items.filter((i) => i.trashed_at === null);
  const pathOf = (id: number | null) => {
    const out: { id: number; name: string }[] = [];
    let at = id;
    while (at !== null) {
      const f = state.items.find((i) => i.id === at);
      if (!f) break;
      out.unshift({ id: f.id, name: f.name });
      at = f.parent_id;
    }
    return out;
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://localhost");
    const path = url.pathname.replace(/^.*\/api/, "");
    const method = init?.method ?? "GET";
    const body = init?.body && typeof init.body === "string" ? JSON.parse(init.body) : {};
    if (method === "GET" && isThumb(url, path)) {
      const at = path + url.search;
      if (noThumbs.some((n) => (typeof n === "string" ? at.includes(n) : n.test(at)))) {
        return json(415, { error: { code: "FILES_NO_THUMBNAIL", message: "This file has no thumbnail", status: 415 } });
      }
      return new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), { status: 200, headers: { "content-type": "image/png" } });
    }
    if (path === "/health") {
      return json(200, { status: "ok", capabilities: editorUrl ? [...capabilities, "office_editor"] : capabilities, ...(editorUrl ? { office_editor_url: editorUrl } : {}) });
    }
    if (path === "/files" && method === "POST") {
      // An upload (one file): renamed when the name is taken.
      const file = (init?.body as FormData).get("file") as File;
      const parent = url.searchParams.has("parent") ? Number(url.searchParams.get("parent")) : null;
      let name = file.name;
      for (let n = 2; live().some((i) => i.parent_id === parent && i.name === name); n++) name = file.name.replace(/(\.[^.]+)?$/, ` (${n})$1`);
      const f = entry({ id: nextId++, name, parent_id: parent, mime: file.type, size: file.size, source: url.searchParams.get("client") === "editor" ? "editor" : "upload" });
      state.items.push(f);
      return json(201, { files: [f], folders: [] });
    }
    if (path === "/tags") return json(200, { tags: TAGS });
    if (path === "/files" && method === "GET") {
      const parent = url.searchParams.has("parent") ? Number(url.searchParams.get("parent")) : null;
      const sort = url.searchParams.get("sort") ?? "name";
      const desc = url.searchParams.get("order") === "desc";
      const kids = live()
        .filter((i) => i.parent_id === parent)
        .sort((a, b) => {
          if (a.kind !== b.kind) return a.kind === "folder" ? -1 : 1;
          const c = sort === "size" ? a.size - b.size : sort === "modified" ? a.modified_at - b.modified_at : a.name.localeCompare(b.name);
          return desc ? -c : c;
        });
      return json(200, { folder: parent === null ? null : state.items.find((i) => i.id === parent), path: pathOf(parent), items: page(url, kids), total: kids.length });
    }
    if (path === "/files/folders" && method === "POST") {
      const f = entry({ id: nextId++, name: body.name, kind: "folder", parent_id: body.parent_id ?? null });
      state.items.push(f);
      return json(201, f);
    }
    if (path === "/files/new" && method === "POST") {
      // An empty document: the extension added once, numbered when the name is taken.
      const ext = ({ document: "docx", spreadsheet: "xlsx", presentation: "pptx" } as Record<string, string>)[body.type];
      if (!ext) return json(400, { error: { code: "BAD_REQUEST", message: "type", status: 400 } });
      const parent: number | null = body.parent_id ?? null;
      const want = body.name.toLowerCase().endsWith(`.${ext}`) ? body.name : `${body.name}.${ext}`;
      let name = want;
      for (let n = 2; live().some((i) => i.parent_id === parent && i.name === name); n++) name = want.replace(/(\.[^.]+)$/, ` (${n})$1`);
      const f = entry({ id: nextId++, name, parent_id: parent, source: "new", size: 1500 });
      state.items.push(f);
      return json(201, f);
    }
    if (path === "/files/trash") {
      const t = state.items.filter((i) => i.trashed_at !== null);
      return json(200, { items: t, total: t.length });
    }
    if (path === "/files/trash/empty") {
      const ids: number[] | undefined = body.ids;
      state.items = state.items.filter((i) => i.trashed_at === null || (ids && !ids.includes(i.id)));
      return json(200, { removed: 1 });
    }
    if (path === "/files/search") {
      const q = (url.searchParams.get("q") ?? "").toLowerCase();
      const words = q.split(/\s+/).filter((w) => w && !w.includes(":"));
      const inName = (i: FileEntry) => words.every((w) => i.name.toLowerCase().includes(w));
      const inText = (i: FileEntry) => words.length > 0 && words.every((w) => (texts[i.id] ?? "").toLowerCase().includes(w));
      // Name matches first, then text matches with a snippet (as the server).
      const hits = [...live().filter(inName), ...live().filter((i) => !inName(i) && inText(i))];
      const withText = (h: FileEntry) => {
        if (inName(h)) return h;
        const text = texts[h.id];
        const at = text.toLowerCase().indexOf(words[0]);
        return { ...h, snippet: text, snippet_highlights: [[at, at + words[0].length]] as [number, number][] };
      };
      return json(200, { items: page(url, hits).map((h) => ({ ...withText(h), path: pathOf(h.parent_id).map((c) => c.name).join("/") })), total: hits.length });
    }
    if (path === "/files/usage") {
      return json(200, { used_bytes: 1024 * 1024, quota_bytes: 5 * 1024 * 1024 * 1024, max_upload_bytes: 1 << 30, trash_bytes: 0, files: 2, folders: 1, versions: 3 });
    }
    if (path === "/files/sources/immich/account" && method === "GET") {
      const account: ImmichAccountView | null = immich
        ? { host: "https://photos.example.com", key_name: "Rave", permissions: ["asset.read", "asset.view", "asset.download", "album.read"], can_download: true, can_albums: true, broad: false, version: "3.4.2", smart_search: true, connected_at: 1765000000, ...immich.account }
        : null;
      return json(200, { available: capabilities.includes("immich"), allows_private: false, account, problem: immich?.problem ?? null });
    }
    if (path === "/files/sources/immich/assets" && method === "GET") {
      const q = (url.searchParams.get("q") ?? "").toLowerCase();
      const album = url.searchParams.get("album");
      let all = immich?.assets ?? [];
      if (q) all = all.filter((a) => a.filename.toLowerCase().includes(q));
      if (album) all = all.slice(0, 1);
      return json(200, { items: all, next: null, smart: !!q });
    }
    if (path === "/files/sources/immich/albums") return json(200, { items: immich?.albums ?? [] });
    if (/^\/files\/sources\/immich\/assets\/[^/]+\/original$/.test(path)) {
      return new Response(new Uint8Array([0xff, 0xd8, 0xff]), { status: 200, headers: { "content-type": "image/jpeg" } });
    }
    if (path === "/files/sources/immich/save" && method === "POST") {
      let parent: number | null = body.parent_id ?? null;
      if (parent === null) {
        let saved = live().find((i) => i.parent_id === null && i.name === "Saved from Immich");
        if (!saved) {
          saved = entry({ id: nextId++, name: "Saved from Immich", kind: "folder" });
          state.items.push(saved);
        }
        parent = saved.id;
      }
      const asset = immich?.assets.find((a) => a.id === body.asset_id);
      const f = entry({ id: nextId++, name: body.name ?? asset?.filename ?? "photo.jpg", parent_id: parent, source: "immich" });
      state.items.push(f);
      return json(201, f);
    }
    if (path === "/files/sources/chat-files" && method === "GET") {
      if (!chatGroups) return json(200, { available: false, items: [], groups: [], next_offset: null });
      const all = chatGroups.flatMap((g) => g.files);
      const offset = Number(url.searchParams.get("offset") ?? 0);
      const limit = Number(url.searchParams.get("limit") ?? 100);
      const shown = all.slice(offset, offset + limit);
      const next_offset = offset + limit < all.length ? offset + limit : null;
      if (url.searchParams.get("group") !== "chat") return json(200, { available: true, items: shown, groups: [], next_offset });
      const byRoom: ChatFileGroup[] = [];
      for (const f of shown) {
        const g = byRoom.find((x) => x.room_id === f.room_id);
        if (g) g.files.push(f);
        else byRoom.push({ account: f.account, room_id: f.room_id, room_name: f.room_name, network: f.network, date: f.date, files: [f] });
      }
      return json(200, { available: true, items: [], groups: byRoom, next_offset });
    }
    if (path === "/files/sources/chat-files/save" && method === "POST") {
      let parent: number | null = body.parent_id ?? null;
      if (parent === null) {
        let saved = live().find((i) => i.parent_id === null && i.name === "Saved from chat");
        if (!saved) {
          saved = entry({ id: nextId++, name: "Saved from chat", kind: "folder" });
          state.items.push(saved);
        }
        parent = saved.id;
      }
      const f = entry({ id: nextId++, name: body.name ?? "saved.pdf", parent_id: parent, source: "chat" });
      state.items.push(f);
      return json(201, f);
    }
    if (path === "/files/sources/mail-attachments") {
      const grouped = url.searchParams.get("group") === "message";
      return json(200, { items: grouped ? [] : state.groups.flatMap((g) => g.attachments), groups: grouped ? state.groups : [], next_offset: null });
    }
    let m = /^\/files\/(\d+)$/.exec(path);
    if (m) {
      const f = state.items.find((i) => i.id === Number(m![1]));
      if (!f) return json(404, { error: { code: "FILES_NOT_FOUND", message: "No such file", status: 404 } });
      if (method === "PATCH") {
        if (body.name !== undefined) f.name = body.name;
        if ("parent_id" in body) {
          // Not into itself or a folder below it (FilesError::Cycle).
          if (pathOf(body.parent_id).some((c) => c.id === f.id)) {
            return json(400, { error: { code: "FILES_MOVE_INTO_ITSELF", message: "A folder cannot go into itself", status: 400 } });
          }
          // A name is taken once in a folder (FilesError::NameTaken).
          const taken = state.items.some((i) => i.id !== f.id && i.parent_id === body.parent_id && i.trashed_at === null && i.name.toLowerCase() === f.name.toLowerCase());
          if (taken) return json(409, { error: { code: "FILES_NAME_TAKEN", message: "That name is taken", status: 409 } });
          f.parent_id = body.parent_id;
        }
        return json(200, f);
      }
      if (method === "DELETE") {
        f.trashed_at = 1765000100;
        return json(200, f);
      }
      return json(200, { file: f, path: pathOf(f.parent_id) });
    }
    m = /^\/files\/(\d+)\/restore$/.exec(path);
    if (m) {
      const f = state.items.find((i) => i.id === Number(m![1]))!;
      f.trashed_at = null;
      return json(200, f);
    }
    m = /^\/files\/(\d+)\/versions$/.exec(path);
    if (m) {
      const id = Number(m[1]);
      return json(200, {
        versions: [
          { id: id * 10, size: 1234, created_at: 1765000000, created_by: "web", note: null, pinned: false, conflict: false, current: true, base_version_id: null },
          { id: id * 10 - 1, size: 1200, created_at: 1764990000, created_by: "android", note: null, pinned: true, conflict: true, current: false, base_version_id: null },
        ],
      });
    }
    m = /^\/files\/(\d+)\/tags\/(\w+)$/.exec(path);
    if (m) {
      const f = state.items.find((i) => i.id === Number(m![1]))!;
      const tag = TAGS.find((t) => t.id === m![2])!;
      f.tags = method === "PUT" ? [...f.tags, tag] : f.tags.filter((t) => t.id !== tag.id);
      return json(200, f);
    }
    m = /^\/files\/(\d+)\/content$/.exec(path);
    if (m) {
      const f = state.items.find((i) => i.id === Number(m![1]))!;
      if (method === "PUT") {
        // A new version with If-Match; a stale one is kept as a conflict version (412).
        const expected = new Headers(init?.headers).get("If-Match")?.replace(/"/g, "");
        if (!expected) return json(428, { error: { code: "FILES_IF_MATCH_REQUIRED", message: "If-Match", status: 428 } });
        if (expected !== "*" && expected !== f.etag) {
          return json(412, { error: { code: "FILES_CONFLICT", message: "conflict", status: 412, detail: f.etag }, etag: f.etag, file: f, conflict_version_id: 999 });
        }
        f.version_id = (f.version_id ?? 0) + 1;
        f.etag = `e${f.id}v${f.version_id}`;
        return json(200, f);
      }
      return new Response(`bytes of ${f.name}`, {
        status: 200,
        headers: { "content-type": f.mime, "content-disposition": `attachment; filename="${f.name}"`, etag: `"${f.etag}"` },
      });
    }
    if (/^\/files\/\d+\/preview\.jpg$/.test(path)) {
      // A HEIC or Photoshop picture as JPEG (the OCR worker's conversion).
      return new Response(new Uint8Array([0xff, 0xd8, 0xff]), { status: 200, headers: { "content-type": "image/jpeg" } });
    }
    m = /^\/files\/(\d+)\/image-edit$/.exec(path);
    if (m && method === "POST") {
      // Quick edits of a picture (#107): a new version with If-Match, a GIF as a PNG beside it.
      const f = state.items.find((i) => i.id === Number(m![1]))!;
      const expected = new Headers(init?.headers).get("If-Match")?.replace(/"/g, "");
      if (!expected) return json(428, { error: { code: "FILES_IF_MATCH_REQUIRED", message: "If-Match", status: 428 } });
      if (expected !== "*" && expected !== f.etag) {
        return json(412, { error: { code: "FILES_CONFLICT", message: "conflict", status: 412, detail: f.etag }, etag: f.etag, file: f, conflict_version_id: 999 });
      }
      if (f.mime === "image/gif") {
        const png = entry({ id: nextId++, name: f.name.replace(/\.gif$/i, ".png"), parent_id: f.parent_id, mime: "image/png", source: "editor" });
        state.items.push(png);
        return json(201, png);
      }
      f.version_id = (f.version_id ?? 0) + 1;
      f.etag = `e${f.id}v${f.version_id}`;
      return json(200, f);
    }
    m = /^\/drafts\/([^/]+)\/attachments$/.exec(path);
    if (m && method === "POST") {
      const file = (init?.body as FormData).get("file") as File;
      return json(200, { attachments: [{ id: `att-${nextId++}`, filename: file.name, content_type: file.type, size: file.size }] });
    }
    m = /^\/messages\/([^/]+)\/(\d+)\/attachments\/([^/]+)$/.exec(path);
    if (m && method === "GET") return new Response(`attachment ${m[3]}`, { status: 200, headers: { "content-type": "application/octet-stream" } });
    m = /^\/messages\/([^/]+)\/(\d+)\/(?:attachments\/([^/]+)|images)\/save-to-files$/.exec(path);
    if (m) {
      let parent: number | null = body.parent_id ?? null;
      if (parent === null) {
        let saved = live().find((i) => i.parent_id === null && i.name === "Saved from mail");
        if (!saved) {
          saved = entry({ id: nextId++, name: "Saved from mail", kind: "folder" });
          state.items.push(saved);
        }
        parent = saved.id;
      }
      const f = entry({ id: nextId++, name: body.name ?? "saved.pdf", parent_id: parent, source: "attachment" });
      state.items.push(f);
      return json(201, f);
    }
    return json(404, { error: { code: "NOT_FOUND", message: `${method} ${path}`, status: 404 } });
  });
  vi.stubGlobal("fetch", fetchMock);
  return { fetchMock, state };
}

/** The requests made to `path` (after /api), with their method and JSON body. */
export function requests(fetchMock: ReturnType<typeof vi.fn>, method: string, path: string | RegExp) {
  return fetchMock.mock.calls
    .map(([input, init]) => ({ url: String(input).replace(/^.*\/api/, ""), method: (init as RequestInit | undefined)?.method ?? "GET", body: (init as RequestInit | undefined)?.body }))
    .filter((c) => c.method === method && (typeof path === "string" ? c.url.split("?")[0] === path : path.test(c.url)))
    .map((c) => ({ url: c.url, body: typeof c.body === "string" ? JSON.parse(c.body) : c.body }));
}
