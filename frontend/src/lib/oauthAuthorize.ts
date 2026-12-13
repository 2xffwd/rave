/**
 * An app connecting to Rave's MCP endpoint with OAuth (claude.ai connectors,
 * see docs/mcp.md): the server checks the authorization request and opens
 * the app at `mail?authorize=<the request's query>`. Like a mailto: link,
 * the request waits in this tab's session storage through a login; the
 * consent dialog (OAuthConsentDialog) then asks the user.
 */

const PENDING_KEY = "rave-pending-authorize";
/** A request left this long is dropped (the app has given up on it). */
const MAX_AGE_MS = 10 * 60_000;
const MAX_LENGTH = 8 * 1024;

/** The authorization request in an address's query, or null. */
export function authorizeFromSearch(search: string): string | null {
  const request = new URLSearchParams(search).get("authorize");
  return request && request.length <= MAX_LENGTH ? request : null;
}

/**
 * Whether a path is the mail page (`/mail`, under any base path), the only
 * page the server sends an authorization request to. A link to another
 * page with `?authorize=` is not one, and is never kept for later.
 */
export function isAuthorizePage(pathname: string): boolean {
  return /\/mail\/?$/.test(pathname);
}

/**
 * Move an authorization request from the mail page's address into session
 * storage (and out of the address and the history). Returns whether there
 * was one.
 */
export function stashAuthorizeFromLocation(): boolean {
  if (!isAuthorizePage(window.location.pathname)) return false;
  const request = authorizeFromSearch(window.location.search);
  if (request === null) return false;
  try {
    sessionStorage.setItem(PENDING_KEY, JSON.stringify({ request, at: Date.now() }));
  } catch {
    // Not kept: the dialog reads it from the address only once.
  }
  const rest = new URLSearchParams(window.location.search);
  rest.delete("authorize");
  const query = rest.toString();
  window.history.replaceState(window.history.state, "", window.location.pathname + (query ? `?${query}` : "") + window.location.hash);
  return true;
}

/** The waiting authorization request, if it is recent. */
export function pendingAuthorize(): string | null {
  try {
    const raw = sessionStorage.getItem(PENDING_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as { request?: unknown; at?: unknown };
    if (typeof parsed.request !== "string" || typeof parsed.at !== "number" || Date.now() - parsed.at > MAX_AGE_MS) {
      sessionStorage.removeItem(PENDING_KEY);
      return null;
    }
    return parsed.request;
  } catch {
    return null;
  }
}

export function clearPendingAuthorize(): void {
  try {
    sessionStorage.removeItem(PENDING_KEY);
  } catch {
    // Nothing kept.
  }
}

/** Whether this page is shown inside a frame (another site's page): the consent is never shown there. */
export function framed(): boolean {
  try {
    return window.top !== window.self;
  } catch {
    return true;
  }
}
