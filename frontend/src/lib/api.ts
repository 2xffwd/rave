import { toast } from "sonner";

import { useAuthStore } from "@/stores/useAuthStore";
import { dropCache } from "@/lib/persistCache";
import { translate } from "@/lib/i18n/runtime";
import { ApiRequestError, type ApiErrorBody } from "@/lib/apiErrors";

const API_BASE = (process.env.NEXT_PUBLIC_BASE_PATH || "") + "/api";

type ApiError = ApiErrorBody;

interface ErrorResponse {
  error?: ApiError;
}

interface AccountsResponse {
  accounts: Array<{
    id: string;
    email: string;
    imapHost: string;
    smtpHost: string;
    isAdmin?: boolean;
    mustChangePassword?: boolean;
  }>;
  browserSessionExpired?: boolean;
}

function handleAccountSessionExpired(error: ApiError): void {
  if (error.code === "ACCOUNT_SESSION_EXPIRED" && error.accountId) {
    useAuthStore.getState().removeAccount(error.accountId);
    void dropCache(error.accountId);
    toast.error(translate("errors")("accountSessionExpired"));
    fetch(`${API_BASE}/auth/accounts/${error.accountId}`, {
      method: "DELETE",
      headers: { "X-Requested-With": "XMLHttpRequest" },
      credentials: "same-origin",
    }).catch(() => {});
  }
}

let checkingSession = false;

/**
 * Leave a page whose login is gone for the login page.
 *
 * The server keeps sessions in memory, so a restart (e.g. a deploy) ends
 * them all and every request then fails with 401: ACCOUNT_SESSION_EXPIRED
 * while the browser still sends its session cookies, UNAUTHORIZED once they
 * are gone. A 401 can also mean a wrong password (adding an account,
 * changing the password), and an expired account may leave others that
 * still work, so ask the server whether this browser still has a session
 * before leaving. The full page load also picks up a newly deployed frontend.
 *
 * `wasLoggedIn` is taken before `handleAccountSessionExpired` removes the
 * account: on the login page a 401 is a normal answer.
 */
function handleUnauthorized(status: number, wasLoggedIn: boolean): void {
  if (status !== 401 || !wasLoggedIn || checkingSession) return;
  checkingSession = true;
  fetchAccounts()
    .then((data) => {
      if (data.accounts.length === 0) {
        window.location.assign(`${process.env.NEXT_PUBLIC_BASE_PATH || ""}/`);
      }
    })
    .catch(() => {})
    .finally(() => {
      checkingSession = false;
    });
}

/**
 * The error a failed request throws: its message is the server's error in the
 * language shown (lib/apiErrors.ts), with the code kept on the error.
 */
async function parseErrorResponse(res: Response): Promise<ApiRequestError> {
  // A proxy in front of the server may answer with HTML (502, 504).
  const data: ErrorResponse = await res.json().catch(() => ({}));
  const error = data.error ?? {};
  const wasLoggedIn = useAuthStore.getState().accounts.length > 0;
  handleAccountSessionExpired(error);
  handleUnauthorized(res.status, wasLoggedIn);
  // An administrator set this password: the app shows only the screen to
  // choose a new one ((auth)/layout.tsx) until it is changed.
  if (error.code === "PASSWORD_CHANGE_REQUIRED") {
    const { activeAccountId, setMustChangePassword } = useAuthStore.getState();
    if (activeAccountId) setMustChangePassword(activeAccountId, true);
  }
  return new ApiRequestError(error, res.status);
}

function getActiveAccountHeader(): Record<string, string> {
  const activeId = useAuthStore.getState().activeAccountId;
  return activeId ? { "X-Active-Account": activeId } : {};
}

export async function fetchAccounts(): Promise<AccountsResponse> {
  const res = await fetch(`${API_BASE}/auth/accounts`, {
    credentials: "same-origin",
  });

  if (!res.ok) {
    throw await parseErrorResponse(res);
  }

  const data: AccountsResponse = await res.json();
  
  if (data.browserSessionExpired) {
    useAuthStore.getState().setAccounts([]);
  }
  
  return data;
}

export async function apiPost<T>(
  path: string,
  body: Record<string, unknown>,
  extraHeaders: Record<string, string> = {},
  signal?: AbortSignal,
): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Requested-With": "XMLHttpRequest",
      ...getActiveAccountHeader(),
      ...extraHeaders,
    },
    credentials: "same-origin",
    body: JSON.stringify(body),
    signal,
  });

  if (!res.ok) {
    throw await parseErrorResponse(res);
  }

  return res.json();
}

export async function apiGet<T>(path: string, signal?: AbortSignal, extraHeaders: Record<string, string> = {}): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    headers: {
      ...getActiveAccountHeader(),
      ...extraHeaders,
    },
    credentials: "same-origin",
    signal,
  });

  if (!res.ok) {
    throw await parseErrorResponse(res);
  }

  return res.json();
}

export async function apiPatch<T>(
  path: string,
  body: Record<string, unknown>,
  extraHeaders: Record<string, string> = {},
  /** `keepalive`: the request outlives the page (a save as the tab closes; bodies up to 64 KiB). */
  init: Pick<RequestInit, "keepalive"> = {},
): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    ...init,
    method: "PATCH",
    headers: {
      "Content-Type": "application/json",
      "X-Requested-With": "XMLHttpRequest",
      ...getActiveAccountHeader(),
      ...extraHeaders,
    },
    credentials: "same-origin",
    body: JSON.stringify(body),
  });

  if (!res.ok) {
    throw await parseErrorResponse(res);
  }

  return res.json();
}

export async function apiPostFormData<T>(
  path: string,
  formData: FormData,
): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    method: "POST",
    headers: {
      "X-Requested-With": "XMLHttpRequest",
      ...getActiveAccountHeader(),
    },
    credentials: "same-origin",
    body: formData,
  });

  if (!res.ok) {
    throw await parseErrorResponse(res);
  }

  return res.json();
}

export async function apiPut<T>(
  path: string,
  body: Record<string, unknown>,
): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    method: "PUT",
    headers: {
      "Content-Type": "application/json",
      "X-Requested-With": "XMLHttpRequest",
      ...getActiveAccountHeader(),
    },
    credentials: "same-origin",
    body: JSON.stringify(body),
  });

  if (!res.ok) {
    throw await parseErrorResponse(res);
  }

  return res.json();
}

/**
 * The URL of a GET resource for the browser to load itself (an image's
 * `src`): no headers, so the account goes in the query.
 */
export function apiLinkUrl(path: string): string {
  const activeId = useAuthStore.getState().activeAccountId;
  const sep = path.includes("?") ? "&" : "?";
  return `${API_BASE}${path}${activeId ? `${sep}account_id=${encodeURIComponent(activeId)}` : ""}`;
}

/**
 * Download a GET resource by following a link, so the browser saves it to
 * disk as it arrives (no copy in memory, unlike `apiDownload`). A link sends
 * no headers: the account goes in the query, and the route must not need
 * the CSRF header (the admin export takes a one-time ticket instead).
 */
export function downloadViaLink(path: string, filename: string): void {
  const a = document.createElement("a");
  a.href = apiLinkUrl(path);
  a.download = filename;
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
}

/**
 * The file name in a `Content-Disposition` header: `filename*` (RFC 5987,
 * UTF-8) before the plain `filename`.
 */
export function dispositionFilename(header: string | null): string | null {
  if (!header) return null;
  const star = /filename\*\s*=\s*UTF-8''([^;]+)/i.exec(header);
  if (star) {
    try {
      return decodeURIComponent(star[1].trim());
    } catch {
      // fall through to the plain name
    }
  }
  const plain = /filename\s*=\s*"([^"]*)"/i.exec(header) ?? /filename\s*=\s*([^;]+)/i.exec(header);
  return plain ? plain[1].trim() : null;
}

/**
 * Fetch a binary resource with auth headers and trigger a browser download,
 * named `filename`, or what the server's `Content-Disposition` names it.
 */
export async function apiDownload(path: string, filename?: string): Promise<void> {
  const file = await apiFile(path);
  const url = URL.createObjectURL(file);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename ?? file.name;
  a.click();
  URL.revokeObjectURL(url);
}

/**
 * Fetch a binary resource with auth headers as a `File`, named what the
 * server's `Content-Disposition` names it, of the type it says.
 */
export async function apiFile(path: string): Promise<File> {
  const res = await fetch(`${API_BASE}${path}`, {
    headers: {
      "X-Requested-With": "XMLHttpRequest",
      ...getActiveAccountHeader(),
    },
    credentials: "same-origin",
  });

  if (!res.ok) {
    throw await parseErrorResponse(res);
  }

  const blob = await res.blob();
  const name = dispositionFilename(res.headers.get("Content-Disposition")) ?? "download";
  return new File([blob], name, { type: blob.type || res.headers.get("Content-Type") || "" });
}

/** A GET resource's bytes and its `ETag` (Files: the version an editor opens). */
export async function apiBytes(path: string): Promise<{ bytes: ArrayBuffer; etag: string | null }> {
  const res = await fetch(`${API_BASE}${path}`, {
    headers: {
      "X-Requested-With": "XMLHttpRequest",
      ...getActiveAccountHeader(),
    },
    credentials: "same-origin",
  });
  if (!res.ok) {
    throw await parseErrorResponse(res);
  }
  return { bytes: await res.arrayBuffer(), etag: res.headers.get("ETag") };
}

/**
 * `PUT` raw bytes (Files: a new version) with extra headers (`If-Match`).
 * The statuses in `answered` come back with their JSON body instead of
 * being thrown (a 412 says which version is current); others throw.
 */
export async function apiPutBytes<T>(
  path: string,
  body: Blob,
  extraHeaders: Record<string, string> = {},
  answered: number[] = [],
): Promise<{ status: number; data: T }> {
  const res = await fetch(`${API_BASE}${path}`, {
    method: "PUT",
    headers: {
      "Content-Type": "application/octet-stream",
      "X-Requested-With": "XMLHttpRequest",
      ...getActiveAccountHeader(),
      ...extraHeaders,
    },
    credentials: "same-origin",
    body,
  });
  if (!res.ok && !answered.includes(res.status)) {
    throw await parseErrorResponse(res);
  }
  return { status: res.status, data: await res.json() };
}

/** `POST` raw bytes (a file as the body, its type as `Content-Type`); the JSON answer. */
export async function apiPostBytes<T>(path: string, body: Blob, contentType?: string): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    method: "POST",
    headers: {
      "Content-Type": contentType || body.type || "application/octet-stream",
      "X-Requested-With": "XMLHttpRequest",
      ...getActiveAccountHeader(),
    },
    credentials: "same-origin",
    body,
  });
  if (!res.ok) {
    throw await parseErrorResponse(res);
  }
  return res.json();
}

export async function apiDelete<T>(
  path: string,
  body?: Record<string, unknown>,
  extraHeaders: Record<string, string> = {},
): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, {
    method: "DELETE",
    headers: {
      "X-Requested-With": "XMLHttpRequest",
      ...(body ? { "Content-Type": "application/json" } : {}),
      ...getActiveAccountHeader(),
      ...extraHeaders,
    },
    credentials: "same-origin",
    ...(body ? { body: JSON.stringify(body) } : {}),
  });

  if (!res.ok) {
    throw await parseErrorResponse(res);
  }

  return res.json();
}
