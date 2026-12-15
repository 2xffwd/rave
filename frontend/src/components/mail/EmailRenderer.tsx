"use client";

import { ImageViewer } from "@/components/shared/ImageViewer";
import { useEmailDim } from "@/lib/emailDim";
import { useRef, useCallback, useEffect, useState, useMemo } from "react";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import { useServerCapability } from "@/hooks/usePgp";
import type { EmailTheme } from "@/types/message";
import { stripRemoteResources } from "@/lib/remoteResources";
import { markSearchTerms, searchTermPattern } from "@/lib/highlight";
import { isWebcalHref } from "@/lib/webcal";
import { useSubscriptionDialog } from "@/hooks/useCalendarSubscriptions";

import { sameScale } from "@/lib/mailZoom";
import { ZoomIn } from "lucide-react";

import { bodyImageOf, type BodyImage } from "@/lib/bodyImage";

import { BodyImageMenu, useBodyImageSave, type BodyImageMessage } from "./BodyImageMenu";
import { LinkifiedText } from "./LinkifiedText";
import { attachImageMenu } from "./mailImageMenu";
import { attachMailZoom, type MailZoomController, type MailZoomView } from "./mailZoomFrame";
export { hasRemoteResources } from "@/lib/remoteResources";

interface EmailRendererProps {
  html: string | null;
  text: string | null;
  blockRemoteResources?: boolean;
  /**
   * Also hold back the images the server pointed at its image proxy: the
   * user's remote image setting wants "Show images" first for this message.
   */
  blockProxiedImages?: boolean;
  theme?: "light" | "dark" | "auto";
  emailTheme?: EmailTheme | null;
  /** Mail designed for a light background in the dark theme (automatic theme): dim it, invert it or show it as designed. */
  lightEmailsDark?: LightEmailsDark;
  /**
   * The message on the server whose text this is: its pictures' menu offers
   * Save to Files. Absent (a message decrypted here): no Save to Files.
   */
  imageMessage?: BodyImageMessage | null;
}

// We want to
const MAX_SAFE_CHARACTERS = 150000;

/**
 * Origin allowed for images in the mail iframe: the server's privacy image proxy
 * (/api/img/...) and inline (cid:) images, which the server links to
 * /api/inline/{key}/{part}/{filename}. The iframe is a
 * srcdoc document with `allow-same-origin` but without `allow-scripts`, so it shares
 * Rav's origin (cookies go with its image requests) yet runs no script; its CSP
 * names the origin explicitly.
 */
const imageProxyOrigin = typeof window !== "undefined" ? window.location.origin : "";
/** Inline (cid:) images only, as a CSP source: this server's /api/inline/ path. */
const inlineImagesSource = `${imageProxyOrigin}${process.env.NEXT_PUBLIC_BASE_PATH || ""}/api/inline/`;

/**
 * The theme a message is shown in. Automatic follows the app, except that a
 * message with its own design (light or dark) is shown as designed unless the
 * user asked to darken light mail: inverting a light newsletter in the dark
 * theme made dark logos and images on transparent backgrounds vanish. Text-only
 * and adaptive messages (their own dark CSS) follow the app as before. Light and
 * Dark in the reader force that look.
 */
export type LightEmailsDark = "dim" | "invert" | "show";

export function resolveEmailView<T extends string>(
  view: "light" | "dark" | "auto",
  emailTheme: EmailTheme | null | undefined,
  lightEmailsDark: LightEmailsDark,
  appTheme: T,
): T | "light" | "dark" {
  if (view !== "auto") return view;
  if (lightEmailsDark !== "invert" && (emailTheme === "light" || emailTheme === "dark")) return emailTheme;
  return appTheme;
}



/**
 * The background colour a stylesheet gives the page as a whole: from a rule
 * whose selector is the body, html or an outer wrapper. Null if there is none.
 */
export function pageBackground(css: string): string | null {
  const rule = /([^{}]+)\{([^{}]*)\}/g;
  for (const m of css.matchAll(rule)) {
    const selector = m[1].trim();
    if (!/(^|[\s,>])(html|body)\b|\.body\b|wrapper|container|\bmain\b/i.test(selector)) continue;
    const bg = m[2].match(/background(?:-color)?\s*:\s*(#[0-9a-fA-F]{3,8}|rgba?\([^)]+\))/i);
    if (bg) return bg[1].trim();
  }
  return null;
}

/** Marks a link whose text is one long word (a URL), which may break anywhere. */
/** Pictures smaller than this (icons, tracking pixels) do not open large. */
const MIN_OPEN_PICTURE = 48;

export const LONG_LINK_ATTR = "data-rave-long-link";

/** A link text with no space to wrap at that could be wider than a narrow pane. */
export function isUnbrokenLinkText(text: string): boolean {
  return /^\S{25,}$/.test(text.trim());
}

export function EmailRenderer({
  html,
  text,
  blockRemoteResources = false,
  blockProxiedImages = false,
  theme = "auto",
  emailTheme,
  lightEmailsDark = "dim",
  imageMessage = null,
}: EmailRendererProps) {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const t = useTranslations("reader.renderer");
  const clippedNotice = t("clipped");
  // With the image proxy on, the server already points every remote image at
  // it; anything still remote slipped past the rewriting and must not load
  // directly (it would reveal the reader to the sender).
  const imageProxyOn = useServerCapability("image_proxy", false);
  // webcal: links open Rave's subscription dialog (where the server fetches them).
  const subscriptionsOn = useServerCapability("calendar_subscriptions", false);
  const subscriptionsRef = useRef(subscriptionsOn);
  useEffect(() => {
    subscriptionsRef.current = subscriptionsOn;
  }, [subscriptionsOn]);

  const appTheme = useUiStore((state) => state.theme);
  // Opened from a search: its terms are marked in the message.
  const searchActive = useUiStore((state) => state.searchActive);
  const searchQuery = useUiStore((state) => state.searchQuery);
  const searchPattern = useMemo(
    () => (searchActive ? searchTermPattern(searchQuery) : null),
    [searchActive, searchQuery],
  );
  const searchPatternRef = useRef(searchPattern);
  const effectiveAnimationMode = useUiStore((state) => state.effectiveAnimationMode);
  const resolvedTheme = resolveEmailView(theme, emailTheme, lightEmailsDark, appTheme);
  const [prevTrack, setPrevTrack] = useState<{
    surface: "html" | "text" | "empty" | null;
    textSignature: string | null;
    richStreamSession: number;
    shouldAnimate: boolean;
  }>({ surface: null, textSignature: null, richStreamSession: 0, shouldAnimate: false });

  const [isSystemDark, setIsSystemDark] = useState(() => {
    if (typeof window === "undefined") return false;
    return window.matchMedia("(prefers-color-scheme: dark)").matches;
  });

  useEffect(() => {
    if (typeof window === "undefined") return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const handler = (e: MediaQueryListEvent) => setIsSystemDark(e.matches);
    mq.addEventListener("change", handler);
    return () => mq.removeEventListener("change", handler);
  }, []);

  const isDark = resolvedTheme === "dark" || (resolvedTheme === "system" && isSystemDark);
  const appIsDark = appTheme === "dark" || (appTheme === "system" && isSystemDark);
  const dimLight = theme === "auto" && lightEmailsDark === "dim" && emailTheme === "light" && appIsDark;
  const emailDim = useEmailDim();

   const shouldInvert = useMemo(() => {
    // Adaptive emails handle their own dark mode via CSS media queries
    if (emailTheme === 'adaptive') return false;
    // Transparent emails use direct theme application, not inversion
    if (!emailTheme || emailTheme === 'transparent') return false;

    const isAppDark = resolvedTheme === "dark" || (resolvedTheme === "system" && isSystemDark);

    return (emailTheme === 'dark' && !isAppDark) || (emailTheme === 'light' && isAppDark);
  }, [emailTheme, resolvedTheme, isSystemDark]);

  // Compute a stable key for the iframe — when this changes, React remounts the iframe
  const iframeKey = `${shouldInvert ? "inverted" : "normal"}-${isDark ? "dark" : "light"}-${blockRemoteResources}-${blockProxiedImages}`;

  const scrollerRef = useRef<HTMLDivElement>(null);
  const zoomRef = useRef<MailZoomController | null>(null);
  // The mail's zoom, once its iframe loaded (null for plain text and before).
  const [zoom, setZoom] = useState<MailZoomView | null>(null);
  // A picture in the mail's text opened large (click it).
  const [picture, setPicture] = useState<{ src: string; name: string; image: BodyImage | null } | null>(null);
  // A picture's menu (right-click, long press, Shift+F10), at a point of the window.
  const [imageMenu, setImageMenu] = useState<{ image: BodyImage; at: { x: number; y: number }; img: HTMLImageElement } | null>(null);
  const detachImageMenu = useRef<(() => void) | null>(null);
  const imageSave = useBodyImageSave(imageMessage);
  const [coarsePointer] = useState(
    () => typeof window !== "undefined" && !!window.matchMedia?.("(pointer: coarse)")?.matches,
  );

  const handleIframeLoad = useCallback(() => {
    const iframe = iframeRef.current;
    if (!iframe) return;

    try {
      const doc = iframe.contentDocument;
      const body = doc?.body;
      if (body) {
        // Force all links to open safely and protect window.opener
        const links = body.querySelectorAll("a");
        links.forEach((link) => {
          link.setAttribute("target", "_blank");
          link.setAttribute("rel", "noopener noreferrer");
          if (isUnbrokenLinkText(link.textContent ?? "")) link.setAttribute(LONG_LINK_ATTR, "");
        });

        // The search terms, in the message's text nodes (no HTML is parsed).
        markSearchTerms(body, searchPatternRef.current);

        // A webcal: link ("subscribe to this calendar") opens Rave's
        // subscription dialog instead of another app.
        body.addEventListener("click", (ev) => {
          const link = (ev.target as Element | null)?.closest?.("a");
          const href = link?.getAttribute("href");
          if (!subscriptionsRef.current || !isWebcalHref(href)) return;
          ev.preventDefault();
          useSubscriptionDialog.getState().openNew(href!.trim());
        });

        // A click on a picture (not a link, not an icon or a tracking pixel)
        // opens it large and zoomable. The first tap of a double tap does
        // not: that zooms the mail (mailZoomFrame).
        let pending: ReturnType<typeof setTimeout> | null = null;
        body.addEventListener("click", (ev) => {
          const img = ev.target as HTMLImageElement | null;
          if (pending) {
            clearTimeout(pending);
            pending = null;
          }
          if (!img || img.tagName !== "IMG" || img.closest("a") || ev.detail > 1) return;
          if (img.naturalWidth < MIN_OPEN_PICTURE || img.naturalHeight < MIN_OPEN_PICTURE) return;
          const src = img.currentSrc || img.src;
          if (!src) return;
          const last = src.split(/[?#]/)[0].split("/").pop() ?? "";
          let name = img.alt?.trim() || last;
          try {
            name = img.alt?.trim() || decodeURIComponent(last);
          } catch {
            // A broken %-escape: the name as it is.
          }
          pending = setTimeout(() => {
            pending = null;
            setPicture({ src, name, image: bodyImageOf(src) });
          }, 300);
        });

        // A picture's own menu (mailImageMenu.ts), placed in the window.
        detachImageMenu.current?.();
        detachImageMenu.current = attachImageMenu(doc!, (image, at, img) => {
          const frame = iframe.getBoundingClientRect();
          setImageMenu({ image, at: { x: frame.left + at.x, y: frame.top + at.y }, img });
        });

        // The iframe's height (at least the pane's, so the mail's background
        // fills it), and a mail wider than the pane shrunk to fit it, with
        // pinch and double-tap zoom (see mailZoomFrame.ts).
        zoomRef.current?.destroy();
        zoomRef.current = attachMailZoom({
          iframe,
          doc: doc!,
          scroller: scrollerRef.current,
          onChange: (view) =>
            setZoom((prev) =>
              prev && sameScale(prev.fit, view.fit) && sameScale(prev.scale, view.scale) ? prev : view,
            ),
        });
      }
    } catch {
      iframe.style.height = "600px";
    }
  }, []);

  useEffect(
    () => () => {
      zoomRef.current?.destroy();
      zoomRef.current = null;
      detachImageMenu.current?.();
      detachImageMenu.current = null;
    },
    [],
  );

  // A search changed while the message is open: mark its terms instead.
  useEffect(() => {
    searchPatternRef.current = searchPattern;
    const body = iframeRef.current?.contentDocument?.body;
    if (body) {
      try {
        markSearchTerms(body, searchPattern);
      } catch {
        // The frame is not readable (yet): its load handler marks them.
      }
    }
  }, [searchPattern]);

  // Memoize the heavy HTML processing — regex replacements, CSS generation, etc.
  // This only re-runs when the actual inputs change, not on every render.
  const wrappedHtml = useMemo(() => {
    if (!html) return null;

    // We ensure that nothing is more than the cap to avoid performance issues with extremely large emails.
    // Embedded images (data: URIs the sender wrote into the HTML) do not count:
    // they are set aside while measuring and cutting, and put back afterwards.
    const source = html;
    const dataUris: string[] = [];
    const measured = source.replace(/data:[\w.+-]+\/[\w.+-]+;base64,[A-Za-z0-9+/=\s]+/g, (m) => `__RAV_DATA_${dataUris.push(m) - 1}__`);
    let clipped = measured;
    if (measured.length > MAX_SAFE_CHARACTERS) {
      let roughSlice = measured.slice(0, MAX_SAFE_CHARACTERS - 1000);

      const lastCleanBreak = Math.max(roughSlice.lastIndexOf('\n'), roughSlice.lastIndexOf('>'));
      if (lastCleanBreak > 0) {
        roughSlice = roughSlice.slice(0, lastCleanBreak + 1);
      }

      clipped = roughSlice + `<div style="padding: 16px; margin: 12px; text-align: center; background: #fff3cd; color: #856404; font-family: sans-serif; border-radius: 6px;"><strong>${clippedNotice}</strong></div>`;
    }
    clipped = clipped.replace(/__RAV_DATA_(\d+)__/g, (_m, i: string) => dataUris[Number(i)] ?? "");

    const processedHtml = blockRemoteResources
      ? stripRemoteResources(clipped, { proxied: blockProxiedImages })
      : { cleaned: clipped, hasRemote: false };
    // Images held back: only inline (cid:) parts may come from this server,
    // not the image proxy, whatever the stripping above missed.
    const selfImages = blockRemoteResources && blockProxiedImages ? inlineImagesSource : imageProxyOrigin;
    const displayHtml = processedHtml.cleaned;

    // Extract the email's own background color from body tag (for padding bg matching)
    let emailBgColor: string | null = null;

    // Strip nested <html>, <head>, <body> tags from email but keep their content.
    // This prevents the browser from creating a second document root that could
    // bypass our inversion filter. We keep <style> tags from the email intact.
    let cleanedHtml = displayHtml
      .replace(/<html[^>]*>/gi, '')
      .replace(/<\/html>/gi, '')
      .replace(/<head[^>]*>/gi, '')
      .replace(/<\/head>/gi, '')
      // Strip email's own color-scheme meta tags — we set our own in the wrapper
      .replace(/<meta[^>]*(?:color-scheme|supported-color-schemes)[^>]*>/gi, '')
      // Strip email's own CSS color-scheme and supported-color-schemes declarations
      // Use negative lookbehind to avoid matching 'prefers-color-scheme' inside @media queries
      .replace(/(?<![-])(?:supported-)?color-schemes?\s*:[^;}"']+[;]?/gi, '')
      .replace(/<body[^>]*>/gi, (match: string) => {
        // Extract inline style from body tag and apply it to a wrapper div
        const styleMatch = match.match(/style\s*=\s*"([^"]+)"/i) || match.match(/style\s*=\s*'([^']+)'/i);
        const bgMatch = match.match(/bgcolor\s*=\s*["']([^"']+)["']/i);
        let wrapperStyle = styleMatch ? styleMatch[1] : '';
        if (bgMatch && !wrapperStyle.includes('background')) {
          wrapperStyle += (wrapperStyle ? '; ' : '') + 'background-color: ' + bgMatch[1];
        }
        // Extract the background color for iframe padding matching.
        // Prefer background-color over background shorthand (which may have gradients).
        const bgcMatch = wrapperStyle.match(/background-color\s*:\s*([^;!]+)/i);
        const bgShorthandMatch = wrapperStyle.match(/background\s*:\s*([^;!]+)/i);
        if (bgcMatch) {
          emailBgColor = bgcMatch[1].trim();
        } else if (bgShorthandMatch) {
          // Extract a hex or rgb color from background shorthand (skip gradients)
          const colorInShorthand = bgShorthandMatch[1].match(/(#[0-9a-fA-F]{3,8}|rgb\([^)]+\)|rgba\([^)]+\))/);
          if (colorInShorthand) {
            emailBgColor = colorInShorthand[1];
          }
        } else if (bgMatch) {
          emailBgColor = bgMatch[1].trim();
        }
        return wrapperStyle ? `<div style="${wrapperStyle}">` : '<div>';
      })
      .replace(/<\/body>/gi, '</div>')
      // Finally, prevent base hijacking the frame
      .replace(/<base\b[^>]*>/gi, '') ;

    // For adaptive emails, we can't rely on @media(prefers-color-scheme:dark)
    // because browsers evaluate it against OS preference, not the iframe's
    // color-scheme meta tag. Instead:
    // - In dark mode: extract rules from @media dark blocks and inject as unconditional CSS
    // - In light mode: strip the blocks entirely so they don't fire from OS dark mode
    let adaptiveDarkCSS = '';
    if (emailTheme === 'adaptive') {
      const darkMediaRe = /@media\s*\([^)]*prefers-color-scheme\s*:\s*dark[^)]*\)\s*\{([^{}]*(?:\{[^{}]*\}[^{}]*)*)\}/gi;

      if (isDark) {
        // Extract inner CSS rules and collect them for unconditional injection
        const extractedRules: string[] = [];
        cleanedHtml = cleanedHtml.replace(darkMediaRe, (_match, innerCSS: string) => {
          // Reject any chunk that could break out of our <style> block
          if (/<\/style/i.test(innerCSS)) return '/* dark mode CSS blocked (unsafe content) */';
          extractedRules.push(innerCSS.trim());
          return '/* dark mode CSS extracted and applied unconditionally */';
        });
        if (extractedRules.length > 0) {
          adaptiveDarkCSS = `\n/* Adaptive dark mode CSS applied unconditionally */\n${extractedRules.join('\n')}`;
        }
      } else {
        cleanedHtml = cleanedHtml.replace(darkMediaRe,
          '/* dark mode CSS stripped for light mode */'
        );
      }
    }

    // If body tag had a plain white background (#ffffff/white), the actual visible
    // background is likely on the first wrapper table/td with a non-white bg.
    // Prefer that for padding matching since white on body is often just a boilerplate reset.
    const bodyBgIsWhite = emailBgColor && /^(#fff(fff)?|white)$/i.test(emailBgColor);

    // Find the first non-white background from wrapper tables/tds
    const wrapperBgRe = /<(?:table|td)\b[^>]*(?:style\s*=\s*"[^"]*background(?:-color)?\s*:\s*([^;!"]+)[^"]*"|bgcolor\s*=\s*["']([^"']+)["'])[^>]*>/gi;
    let wrapperBgColor: string | null = null;
    for (const wrapperMatch of cleanedHtml.matchAll(wrapperBgRe)) {
      const color = (wrapperMatch[1] || wrapperMatch[2] || '').trim();
      if (color && !/^(#fff(fff)?|white)$/i.test(color)) {
        wrapperBgColor = color;
        break;
      }
    }

    if ((bodyBgIsWhite || !emailBgColor) && wrapperBgColor) {
      emailBgColor = wrapperBgColor;
    }

    // Validate color value before interpolating into <style> to prevent </style> injection
    const safeColorRe = /^(#[0-9a-fA-F]{3,8}|rgb\(\s*\d+\s*,\s*\d+\s*,\s*\d+\s*\)|rgba\(\s*\d+\s*,\s*\d+\s*,\s*\d+\s*,\s*[\d.]+\s*\)|[a-zA-Z]{2,32})$/;
    if (emailBgColor && !safeColorRe.test(emailBgColor)) emailBgColor = null;

    // Harden all <a> hrefs at string stage (before the iframe is built):
    // - Strip dangerous schemes (javascript:, data:, vbscript:)
    // - Force target=_blank and rel=noopener noreferrer on all external links
    // This is a belt-and-suspenders fix alongside handleIframeLoad (which runs post-load).
    cleanedHtml = cleanedHtml.replace(
      /(<a\b[^>]*)\bhref\s*=\s*(["'])([^"']*)\2/gi,
      (_match, before, quote, href) => {
        const scheme = href.trim().match(/^([a-z][a-z0-9+.-]*):/i)?.[1]?.toLowerCase();
        const dangerous = ['javascript', 'data', 'vbscript'];
        if (scheme && dangerous.includes(scheme)) {
          return `${before}href=${quote}#${quote}`;
        }
        return `${before}href=${quote}${href}${quote} target=${quote}_blank${quote} rel=${quote}noopener noreferrer${quote}`;
      },
    );

    // App theme colors (must match globals.css --background / --foreground)
    const appDarkBg = '#141110';   // hsl(20 10% 7%)
    const appDarkFg = '#f5f3f1';   // hsl(20 10% 95%) — approximate foreground
    const appLightBg = '#ffffff';  // hsl(0 0% 100%)
    const appLightFg = '#0a0a0a';  // hsl(0 0% 4%) — approximate foreground

    // Set color-scheme to match the visual appearance of the iframe content.
    // This affects browser chrome like scrollbars and form controls.
    let iframeColorScheme: string;
    if (emailTheme === 'adaptive') {
      // Adaptive emails respond to the app's theme via their own CSS
      iframeColorScheme = isDark ? 'dark' : 'light';
    } else if (shouldInvert) {
      // Inverted content: visual result is opposite of email's original theme
      iframeColorScheme = emailTheme === 'dark' ? 'light' : 'dark';
    } else {
      // Not inverting: transparent uses app theme, others match email theme
      if (!emailTheme || emailTheme === 'transparent') {
        iframeColorScheme = isDark ? 'dark' : 'light';
      } else {
        iframeColorScheme = emailTheme === 'dark' ? 'dark' : 'light';
      }
    }

    // Determine iframe background-color and text color based on scenario:
    // - Inverted: use body's OWN bg (not wrapper override) so white→black inversion is clean
    // - Transparent/text-only: inherit app theme colors directly (no inversion)
    // - Adaptive: let email handle it, but set fallback to app colors
    // - Normal (no invert, not transparent): use emailBgColor (may be wrapper override) for padding match
    let iframeBg: string;
    let iframeFg: string;

    if (shouldInvert) {
      // When inverting, use emailBgColor (which includes the wrapper non-white override)
      // so the 16px padding bg matches the email's visible content bg through the filter.
      // e.g. light-10 wrapper bg #edf2f7 inverts to #090e13 — padding must match.
      if (emailTheme === 'light') {
        iframeBg = emailBgColor || appLightBg;
        iframeFg = appLightFg;
      } else {
        iframeBg = emailBgColor || appDarkBg;
        iframeFg = appDarkFg;
      }
    } else if (!emailTheme || emailTheme === 'transparent') {
      // Transparent: no inversion, directly apply app theme
      iframeBg = isDark ? appDarkBg : appLightBg;
      iframeFg = isDark ? appDarkFg : appLightFg;
    } else if (emailTheme === 'adaptive') {
      // Adaptive: the email's own CSS sets backgrounds (we've injected dark rules unconditionally).
      // Try to extract the email's dark body background from the injected CSS for padding matching.
      // Fall back to app theme colors.
      if (isDark && adaptiveDarkCSS) {
        // Use a background from a rule for the page itself (body, html or a
        // wrapper), not just the first one found: a button's (e.g. Google
        // Calendar's light blue "Join" button) painted the whole message.
        iframeBg = pageBackground(adaptiveDarkCSS) ?? appDarkBg;
      } else {
        iframeBg = isDark ? appDarkBg : appLightBg;
      }
      iframeFg = isDark ? appDarkFg : appLightFg;
    } else {
      // Normal: email theme matches app theme — use email's own bg for seamless padding
      iframeBg = emailBgColor || (isDark ? appDarkBg : appLightBg);
      iframeFg = isDark ? appDarkFg : appLightFg;
    }

    // For transparent emails in dark mode, we need to force text color since
    // these emails have inline color:black that would be invisible on dark bg.
    // We can't use CSS inversion (that produces pure black bg, not app dark bg),
    // so we override text colors directly.
    const isTransparentDark = (!emailTheme || emailTheme === 'transparent') && isDark;
    const transparentDarkCSS = isTransparentDark ? `
    /* Force light text on dark bg for transparent emails */
    body, body * {
      color: ${iframeFg} !important;
    }
    /* Force transparent backgrounds so email wrapper divs/tables don't
       cover our dark bg (e.g. Odoo's background-color:white on wrapper table) */
    body div, body table, body td, body th, body tr, body tbody {
      background-color: transparent !important;
      background: transparent !important;
    }
    /* Preserve link colors */
    a, a * {
      color: #6ba3e8 !important;
    }
    ` : '';

    return `<!DOCTYPE html>
<html class="${shouldInvert ? 'invert' : ''}">
<head>
  <meta charset="utf-8" />
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data: cid: ${selfImages} ${blockRemoteResources || imageProxyOn ? '' : 'https: http:'}; media-src data:;" />
  <meta name="color-scheme" content="${iframeColorScheme}" />
  <!-- Don't leak the webmail origin to remote hosts; some CDNs (e.g. LinkedIn) reject foreign referers -->
  <meta name="referrer" content="no-referrer" />
  <style>
    html {
      background-color: ${iframeBg};
      color: ${iframeFg};
      color-scheme: ${iframeColorScheme} !important;
    }
    html, body {
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto,
        Helvetica, Arial, sans-serif;
      margin: 0 !important;
      padding: 0 !important;
      height: auto !important;
      width: auto !important;
      min-height: 100% !important;
      box-sizing: border-box;
      overflow-y: hidden !important;
      overflow-x: auto;
    }
    body {
      padding: 16px !important;
      background-color: ${iframeBg};
      color: ${iframeFg};
    }
    *, *::before, *::after {
      box-sizing: border-box;
    }
    img { max-width: 100%; height: auto; }
    /* A long press on a picture opens Rave's own menu (mailImageMenu.ts), not the phone's. */
    img { -webkit-touch-callout: none; }
    pre { white-space: pre-wrap; word-break: break-word; }
    /* Link text wraps at spaces like other text (breaking every character split headlines
       mid-word); a long unbroken address may break anywhere, also in a table
       cell, so it never runs off the side (marked on load, see LONG_LINK_ATTR). */
    a { overflow-wrap: break-word; }
    a[${LONG_LINK_ATTR}] { overflow-wrap: anywhere; }
    ${transparentDarkCSS}

    /* Inversion filter - inverts all rendered colors including text */
    html.invert {
      filter: invert(1) hue-rotate(180deg);
    }

    /* Double-invert media to preserve original appearance */
    html.invert img,
    html.invert picture,
    html.invert video,
    html.invert canvas,
    html.invert svg,
    html.invert [style*="background-image"] {
      filter: invert(1) hue-rotate(180deg);
    }

    /* Remove shadows that look wrong when inverted */
    html.invert * {
      box-shadow: none !important;
      text-shadow: none !important;
    }

    /* Override CSS system colors (windowtext, window, buttonface, etc.)
       that don't render correctly in modern browsers and can make text
       invisible against certain backgrounds */
    [style*="windowtext" i] { color: inherit !important; }
    [style*="WindowText" i] { color: inherit !important; }
    [style*="window;" i] { background-color: inherit !important; }
    [style*="buttonface" i] { background-color: inherit !important; }
    [style*="InfoBackground" i] { background-color: inherit !important; }
    ${adaptiveDarkCSS}
  </style>
</head>
<body>
  ${cleanedHtml}

  <!-- Re-assert layout rules after email content to override email <style> blocks
       that may set html/body { height: 100%; margin: 0; width: 100%; } etc. -->
  <style>
    html {
      color-scheme: ${iframeColorScheme} !important;
    }
    html, body {
      margin: 0 !important;
      padding: 0 !important;
      height: auto !important;
      width: auto !important;
      min-height: 100% !important;
      overflow-y: hidden !important;
    }
    body {
      padding: 16px !important;
    }
    ${transparentDarkCSS}
    ${adaptiveDarkCSS}
  </style>
</body>
</html>`;
  }, [html, imageProxyOn, blockRemoteResources, blockProxiedImages, emailTheme, shouldInvert, isDark, clippedNotice]);

  // A mail shrunk to fit (or zoomed by the reader): say so, with a toggle.
  const showZoom = !!wrappedHtml && !!zoom && (zoom.fit < 1 || !sameScale(zoom.scale, zoom.fit));
  const atFit = !!zoom && sameScale(zoom.scale, zoom.fit);
  // The hint row takes height from the scroller: the iframe's minimum follows.
  useEffect(() => {
    zoomRef.current?.refit();
  }, [showZoom]);

  const surface: "html" | "text" | "empty" = wrappedHtml ? "html" : text ? "text" : "empty";
  const textSignature = text ? `${text.length}:${text}` : null;

  // Adjust state during render (React-recommended pattern for "previous value" tracking).
  // See: https://react.dev/learn/you-might-not-need-an-effect#adjusting-some-state-when-a-prop-changes
  const needsUpdate =
    prevTrack.surface !== surface ||
    (surface === "text" && prevTrack.textSignature !== textSignature);

  let shouldStartRichStream = prevTrack.shouldAnimate;
  let richStreamSession = prevTrack.richStreamSession;

  if (needsUpdate) {
    shouldStartRichStream =
      surface === "text" &&
      effectiveAnimationMode === "rich" &&
      (
        prevTrack.surface == null ||
        prevTrack.surface === "html" ||
        prevTrack.textSignature !== textSignature
      );

    if (shouldStartRichStream) {
      richStreamSession = prevTrack.richStreamSession + 1;
    }

    setPrevTrack({
      surface,
      textSignature: surface === "text" ? textSignature : null,
      richStreamSession,
      shouldAnimate: shouldStartRichStream,
    });
  }

  if (wrappedHtml) {
    return (
      <div className="flex h-full w-full flex-col bg-background">
        {showZoom && (
          <div
            data-testid="email-zoom-hint"
            className="flex shrink-0 items-center gap-1.5 border-b border-border/60 px-3 py-0.5 text-[11px] text-muted-foreground"
          >
            <ZoomIn className="size-3 shrink-0" aria-hidden />
            <span className="min-w-0 truncate">
              {atFit
                ? coarsePointer
                  ? `${t("zoomedToFit")} · ${t("doubleTapToZoom")}`
                  : t("zoomedToFit")
                : t("zoomLevel", { percent: Math.round(zoom!.scale * 100) })}
            </span>
            <button
              type="button"
              onClick={() => zoomRef.current?.toggle()}
              className="ml-auto shrink-0 rounded px-1.5 py-0.5 font-medium transition-colors hover:bg-accent hover:text-foreground active:bg-accent/70"
            >
              {atFit ? t("actualSize") : t("fitToWidth")}
            </button>
          </div>
        )}
        <div ref={scrollerRef} data-preview-scroll="" className="min-h-0 w-full flex-1 overflow-auto">
          {/*
           * SECURITY: iframe sandbox attribute rationale
           *
           * allow-same-origin — Required so the parent can access iframe.contentDocument
           *   to measure content height (ResizeObserver, scrollHeight), attach image
           *   load listeners, and dynamically resize the iframe. Fit-to-width and
           *   pinch / double-tap zoom (mailZoomFrame.ts) use the same access: Rave's
           *   own code sets `zoom` on the mail's body and listens to its touch events;
           *   nothing runs inside the mail. Without it, the
           *   browser blocks all cross-document DOM access and the auto-height logic
           *   in handleIframeLoad breaks entirely.
           *
           * allow-popups / allow-popups-to-escape-sandbox — Lets mailto: and http(s)
           *   links open in new tabs/windows as users expect.
           *
           * RISK: allow-same-origin combined with allow-scripts would let embedded
           *   content access the parent page's cookies, localStorage, and DOM — a
           *   full same-origin escalation. This is safe ONLY because allow-scripts
           *   is deliberately omitted: the sandbox blocks all script execution
           *   (<script> tags, inline handlers, javascript: URLs, etc.), so even if
           *   email HTML contains malicious JS it cannot run.
           *
           * If a future browser bug or spec change weakens the script-blocking
           *   guarantee, this would become exploitable. Mitigations considered:
           *
           *   - Removing allow-same-origin and using postMessage for height: would
           *     require injecting a <script> into srcdoc (reintroducing allow-scripts),
           *     which is strictly worse — it trades a theoretical risk for a concrete one.
           *
           *   - Serving email HTML from a separate origin (e.g., blob: URL on a
           *     different subdomain): adds deployment complexity and CORS overhead
           *     for marginal benefit given the current sandbox guarantees.
           *
           *   - Using shadow DOM instead of an iframe: does not provide the same
           *     style/script isolation as the sandbox attribute.
           *
           * Conclusion: the current sandbox="allow-popups allow-popups-to-escape-sandbox
           *   allow-same-origin" (without allow-scripts) is the best tradeoff. It
           *   provides full script isolation while preserving the DOM access needed
           *   for responsive iframe sizing. Re-evaluate if the HTML Sandbox spec
           *   changes or if we move to a separate-origin rendering service.
           */}
          <iframe
            key={iframeKey}
            ref={iframeRef}
            scrolling="no"
            sandbox="allow-popups allow-popups-to-escape-sandbox allow-same-origin"
            referrerPolicy="no-referrer"
            srcDoc={wrappedHtml}
            className="w-full border-none"
            style={{
              minHeight: "100%",
              // A light message kept light in the dark theme, dimmed against glare.
              filter: dimLight && emailDim < 1 ? `brightness(${emailDim})` : undefined,
            }}
            title={t("emailContent")}
            onLoad={handleIframeLoad}
          />
        </div>
        {imageMenu && (
          <BodyImageMenu
            image={imageMenu.image}
            at={imageMenu.at}
            returnFocus={imageMenu.img}
            onClose={() => setImageMenu(null)}
            onPreview={() => setPicture({ src: imageMenu.image.src, name: imageMenu.img.alt?.trim() || imageMenu.image.name, image: imageMenu.image })}
            onSaveToFiles={imageSave.saveToFiles(imageMenu.image)}
          />
        )}
        {picture && (
          <ImageViewer
            src={picture.src}
            name={picture.name}
            download={picture.image?.src}
            downloadName={picture.image?.name}
            onSaveToFiles={picture.image && imageSave.saveToFiles(picture.image)}
            onClose={() => setPicture(null)}
          />
        )}
        {imageSave.dialog}
      </div>
    );
  }

  if (text) {
    if (effectiveAnimationMode === "off") {
      return (
        <pre
          data-testid="email-renderer-plaintext-static"
          className="whitespace-pre-wrap break-words p-4 text-sm leading-relaxed text-foreground"
        >
          <LinkifiedText text={text} highlight={searchPattern} />
        </pre>
      );
    }

    if (effectiveAnimationMode === "rich") {
      const lines = text.split(/\r?\n/);
      const isLargeBody = text.length > 6000 || lines.length > 180;
      const shouldAnimateRich = shouldStartRichStream;

      if (isLargeBody) {
        return (
          <pre
            data-testid="email-renderer-plaintext-large-reveal"
            data-stream-session={String(richStreamSession)}
            className="whitespace-pre-wrap break-words p-4 text-sm leading-relaxed text-foreground transition-opacity duration-200"
            style={{
              animationName: shouldAnimateRich ? "email-plaintext-container-reveal" : "none",
              animationDuration: shouldAnimateRich ? "220ms" : "0ms",
              animationTimingFunction: "cubic-bezier(0.2, 0, 0, 1)",
              animationFillMode: "both",
            }}
          >
            <LinkifiedText text={text} highlight={searchPattern} />
          </pre>
        );
      }

      return (
        <pre
          data-testid="email-renderer-plaintext-rich-stream"
          data-stream-session={String(richStreamSession)}
          className="whitespace-pre-wrap break-words p-4 text-sm leading-relaxed text-foreground"
        >
          {lines.map((line, index) => (
            <span
              key={`${richStreamSession}-${index}`}
              data-testid="email-renderer-plaintext-line"
              style={{
                display: "inline-block",
                width: "100%",
                animationName: shouldAnimateRich ? "email-plaintext-line-reveal" : "none",
                animationDuration: shouldAnimateRich ? "260ms" : "0ms",
                animationTimingFunction: "cubic-bezier(0.2, 0, 0, 1)",
                animationFillMode: "both",
                animationDelay: shouldAnimateRich ? `${Math.min(index * 18, 320)}ms` : "0ms",
              }}
            >
              <LinkifiedText text={line} highlight={searchPattern} />
              {index < lines.length - 1 ? "\n" : ""}
            </span>
          ))}
        </pre>
      );
    }

    const simpleAnimationName =
      effectiveAnimationMode === "medium"
        ? "email-plaintext-medium-reveal"
        : "email-plaintext-subtle-reveal";
    const simpleAnimationDuration = effectiveAnimationMode === "medium" ? "170ms" : "110ms";

    return (
      <pre
        data-testid="email-renderer-plaintext-simple-transition"
        className="whitespace-pre-wrap break-words p-4 text-sm leading-relaxed text-foreground transition-opacity duration-150"
        style={{
          animationName: simpleAnimationName,
          animationDuration: simpleAnimationDuration,
          animationTimingFunction: "cubic-bezier(0.2, 0, 0, 1)",
          animationFillMode: "both",
        }}
      >
        <LinkifiedText text={text} highlight={searchPattern} />
      </pre>
    );
  }

  return (
    <p className="p-4 text-sm text-muted-foreground">
      No content available for this message.
    </p>
  );
}
