import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { addDownloadToDrag, downloadUrlEntry, dragOutHandler, dragOutName } from "@/lib/dragOut";
import { useAuthStore } from "@/stores/useAuthStore";

/** A drag's data as the browser keeps it (jsdom has no DataTransfer). */
function dataTransfer(effectAllowed = "uninitialized") {
  const data = new Map<string, string>();
  return {
    effectAllowed,
    setData: (k: string, v: string) => void data.set(k, v),
    getData: (k: string) => data.get(k) ?? "",
  } as unknown as DataTransfer;
}

describe("dragging a file out of the browser (#123)", () => {
  beforeEach(() => useAuthStore.setState({ activeAccountId: "a1" }));
  afterEach(() => useAuthStore.setState({ activeAccountId: null }));

  it("builds Chrome's DownloadURL entry: type, name and an absolute URL with the account", () => {
    expect(downloadUrlEntry("application/pdf", "report.pdf", "/files/9/content")).toBe(
      `application/pdf:report.pdf:${window.location.origin}/api/files/9/content?account_id=a1`,
    );
    // A query already in the path: the account joins it.
    expect(downloadUrlEntry("image/png", "a.png", "/chat/rooms/r/media/e?download=1&name=a.png")).toBe(
      `image/png:a.png:${window.location.origin}/api/chat/rooms/r/media/e?download=1&name=a.png&account_id=a1`,
    );
  });

  it("keeps a colon in the name from cutting the entry", () => {
    expect(dragOutName("Meeting 10:30: notes.txt")).toBe("Meeting 10_30_ notes.txt");
    const entry = downloadUrlEntry("text/plain", "Meeting 10:30.txt", "/files/1/content");
    // Chrome splits at the first two colons: type, name, and the URL whole.
    const [type, name] = entry.split(":", 2);
    expect(type).toBe("text/plain");
    expect(name).toBe("Meeting 10_30.txt");
    expect(entry.slice(type.length + name.length + 2)).toBe(`${window.location.origin}/api/files/1/content?account_id=a1`);
  });

  it("falls back to a generic type, drops parameters, and names a nameless file", () => {
    expect(downloadUrlEntry(null, "x", "/f").split(":")[0]).toBe("application/octet-stream");
    expect(downloadUrlEntry("", "x", "/f").split(":")[0]).toBe("application/octet-stream");
    expect(downloadUrlEntry("Text/Plain; charset=utf-8", "x", "/f").split(":")[0]).toBe("text/plain");
    expect(dragOutName(" ")).toBe("download");
  });

  it("lets the drag copy as well as move, and leaves an unset or wider one", () => {
    const move = dataTransfer("move");
    addDownloadToDrag(move, { mime: "text/plain", name: "a.txt", path: "/files/1/content" });
    expect(move.effectAllowed).toBe("copyMove");
    expect(move.getData("DownloadURL")).toContain(":a.txt:");
    const unset = dataTransfer();
    dragOutHandler({ mime: "text/plain", name: "a.txt", path: "/f" })({ dataTransfer: unset });
    expect(unset.effectAllowed).toBe("uninitialized");
    const all = dataTransfer("all");
    addDownloadToDrag(all, { mime: null, name: "a", path: "/f" });
    expect(all.effectAllowed).toBe("all");
  });
});
