import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiRequestError } from "@/lib/apiErrors";
import { TakeoutAborted, takeoutUrl, uploadTakeout } from "../takeoutUpload";

/** An XMLHttpRequest that answers what the test says. */
class FakeXhr {
  static last: FakeXhr;
  static answer = { status: 201, body: "{}" };
  method = "";
  url = "";
  headers: Record<string, string> = {};
  sent: unknown;
  status = 0;
  responseText = "";
  withCredentials = false;
  upload: { onprogress?: (e: { loaded: number; total: number; lengthComputable: boolean }) => void } = {};
  onload?: () => void;
  onerror?: () => void;
  onabort?: () => void;
  constructor() {
    FakeXhr.last = this;
  }
  open(method: string, url: string) {
    this.method = method;
    this.url = url;
  }
  setRequestHeader(k: string, v: string) {
    this.headers[k] = v;
  }
  send(body: unknown) {
    this.sent = body;
    this.upload.onprogress?.({ loaded: 5, total: 10, lengthComputable: true });
    queueMicrotask(() => {
      this.status = FakeXhr.answer.status;
      this.responseText = FakeXhr.answer.body;
      this.onload?.();
    });
  }
  abort() {
    this.onabort?.();
  }
}

describe("uploading a Takeout archive", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("sends the file as the raw body with its name and the folder's", async () => {
    vi.stubGlobal("XMLHttpRequest", FakeXhr);
    FakeXhr.answer = { status: 201, body: JSON.stringify({ id: 7, kind: "takeout" }) };
    const file = new File(["PK"], "takeout-001.zip", { type: "application/zip" });
    const progress = vi.fn();
    const job = await uploadTakeout(file, "Google Drive (imported 2026-12-14)", progress);
    expect(job.id).toBe(7);
    expect(FakeXhr.last.method).toBe("POST");
    expect(FakeXhr.last.url).toBe(takeoutUrl("takeout-001.zip", "Google Drive (imported 2026-12-14)"));
    expect(FakeXhr.last.url).toContain("/api/files/import/takeout?name=takeout-001.zip&folder=Google+Drive");
    expect(FakeXhr.last.headers["X-Requested-With"]).toBe("XMLHttpRequest");
    expect(FakeXhr.last.sent).toBe(file);
    expect(progress).toHaveBeenCalledWith(5, 10);
  });

  it("gives the server's error, and 413 from a proxy as too large", async () => {
    vi.stubGlobal("XMLHttpRequest", FakeXhr);
    FakeXhr.answer = { status: 409, body: JSON.stringify({ error: { code: "FILES_IMPORT_BUSY" } }) };
    const file = new File(["PK"], "a.zip");
    await expect(uploadTakeout(file, "x", () => {})).rejects.toMatchObject({ status: 409 });
    FakeXhr.answer = { status: 413, body: "<html>too large</html>" };
    const e = await uploadTakeout(file, "x", () => {}).catch((e) => e);
    expect(e).toBeInstanceOf(ApiRequestError);
    expect((e as ApiRequestError).code).toBe("FILES_TOO_LARGE");
  });

  it("can be cancelled", async () => {
    vi.stubGlobal("XMLHttpRequest", FakeXhr);
    const abort = new AbortController();
    const p = uploadTakeout(new File(["PK"], "a.zip"), "x", () => {}, abort.signal);
    abort.abort();
    await expect(p).rejects.toBeInstanceOf(TakeoutAborted);
  });
});
