import { vi } from "vitest";
import type { NotebookChild } from "@/types/generated/NotebookChild";
import type { NoteDetail } from "@/types/generated/NoteDetail";

/*
 * A small Notes server for tests (backend routes/notebook.rs): enough of
 * /api/notebook behind fetch for the tree, the editor and the settings.
 * Each test adds the answers it needs in `routes`; everything is recorded
 * in `calls`.
 */

export const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

export function child(p: Partial<NotebookChild> & { entry_id: number; note_id: string; title: string }): NotebookChild {
  return {
    parent_id: null,
    position: 0,
    prefix: null,
    expanded: false,
    kind: "text",
    source_type: "text",
    children: 0,
    places: 1,
    hidden: false,
    modified_at: 1765000000,
    tags: [],
    icon: null,
    template: false,
    ...p,
  };
}

export function detail(p: Partial<NoteDetail> & { id: string; title: string }): NoteDetail {
  return {
    kind: "text",
    lang: null,
    source_type: "text",
    body: "",
    created_at: 1765000000,
    modified_at: 1765000000,
    created_by: "web",
    modified_by: "web",
    hidden: false,
    protected: false,
    trashed_at: null,
    etag: "e1",
    tags: [],
    places: [{ entry_id: 1, parent_id: null, prefix: null, path: [] }],
    attributes: [],
    attachments: [],
    backlinks: 0,
    day: null,
    icon: null,
    template: false,
    day_template: false,
    sanitized: false,
    ...p,
  };
}

export interface Call {
  method: string;
  path: string;
  headers: Record<string, string>;
  body?: unknown;
  /** Sent to outlive the page (`fetch`'s `keepalive`). */
  keepalive?: boolean;
}

/** An answer, or one that comes later (a promise), or nothing (the next route answers). */
type Route = (call: Call) => Response | Promise<Response> | undefined;

export function stubNotebookServer(routes: Route[]) {
  const calls: Call[] = [];
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input).replace(/^.*\/api/, "");
    const method = init?.method ?? "GET";
    const headers: Record<string, string> = {};
    new Headers(init?.headers).forEach((v, k) => (headers[k] = v));
    let body: unknown;
    if (typeof init?.body === "string") {
      try {
        body = JSON.parse(init.body);
      } catch {
        body = init.body;
      }
    }
    const call: Call = { method, path, headers, body, ...(init?.keepalive ? { keepalive: true } : {}) };
    calls.push(call);
    if (path === "/health") return json(200, { status: "ok", capabilities: ["notebook"] });
    for (const r of routes) {
      const res = r(call);
      if (res) return res;
    }
    return json(404, { error: { code: "NOT_FOUND" } });
  });
  vi.stubGlobal("fetch", fetchMock);
  return calls;
}
