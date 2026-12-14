// rave-office (#79), upstream workaround W2 in bridge.html: ArtCraft's apps
// draw their community (Discord) buttons on a canvas, so they cannot be
// hidden; instead the links they open are blocked in the app frame (same
// origin as the bridge). Every other link (help, docs, the apps' pages)
// keeps working.

/** Hosts whose links are not opened from the editors (and their subdomains). */
export const BLOCKED_HOSTS = ['discord.gg', 'discord.com', 'discordapp.com'];

/** Whether `url` (relative to `base`) goes to a blocked host. */
export function isBlocked(url, base) {
  try {
    const host = new URL(String(url), base).hostname.toLowerCase();
    return BLOCKED_HOSTS.some((h) => host === h || host.endsWith(`.${h}`));
  } catch {
    return false;
  }
}

/**
 * Block links to BLOCKED_HOSTS from `win` (an app frame's window): its
 * window.open (eframe opens links in a new tab with it), link clicks and
 * anchor.click(), and (where the browser has the Navigation API) the frame
 * itself navigating away (eframe's same-tab links). `onBlocked(url)` is told.
 */
export function guardLinks(win, onBlocked) {
  if (!win || win.__raveLinkGuard) return;
  win.__raveLinkGuard = true;
  const base = () => win.location.href;
  const open = win.open;
  win.open = function (url, ...rest) {
    if (url != null && isBlocked(url, base())) {
      onBlocked(String(url));
      return null;
    }
    return open.call(this, url, ...rest);
  };
  const click = win.HTMLAnchorElement.prototype.click;
  win.HTMLAnchorElement.prototype.click = function () {
    if (this.href && isBlocked(this.href, base())) {
      onBlocked(this.href);
      return;
    }
    return click.call(this);
  };
  win.document.addEventListener(
    'click',
    (e) => {
      const a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
      if (a && isBlocked(a.href, base())) {
        e.preventDefault();
        e.stopImmediatePropagation();
        onBlocked(a.href);
      }
    },
    true,
  );
  if (win.navigation && typeof win.navigation.addEventListener === 'function') {
    win.navigation.addEventListener('navigate', (e) => {
      if (e.cancelable && e.destination && isBlocked(e.destination.url, base())) {
        e.preventDefault();
        onBlocked(e.destination.url);
      }
    });
  }
}
