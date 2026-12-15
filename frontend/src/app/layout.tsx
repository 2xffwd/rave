import type { Metadata, Viewport } from "next";
import { Inter, JetBrains_Mono } from "next/font/google";
import { Providers } from "@/components/providers";
import "./globals.css";
import "@/lib/inert-polyfill";
import { PALETTE_BOOT_SCRIPT } from "@/lib/palette";
import { LANGUAGE_BOOT_SCRIPT } from "@/lib/i18n/languages";
import { LAYOUT_BOOT_SCRIPT } from "@/lib/layout";

const inter = Inter({
  variable: "--font-inter",
  subsets: ["latin"],
});

const jetbrainsMono = JetBrains_Mono({
  variable: "--font-jetbrains-mono",
  subsets: ["latin"],
});

// Metadata URLs are not prefixed with basePath by Next: add it (BASE_PATH).
const BASE = process.env.NEXT_PUBLIC_BASE_PATH || "";

export const metadata: Metadata = {
  title: "Rave",
  description:
    "Self-hosted webmail with search as you type, every address in one inbox, and an app for phone and desktop.",
  // Link previews (Slack, chat apps, social sites). Absolute, as scrapers need,
  // and the same picture for every install: the project's own.
  openGraph: {
    type: "website",
    siteName: "Rave",
    title: "Rave – all your email addresses in one self-hosted inbox",
    description:
      "Self-hosted webmail with search as you type, every address in one inbox, and an app for phone and desktop.",
    images: [
      {
        url: "https://rave.sensnology.se/assets/img/social.png",
        width: 1280,
        height: 640,
        alt: "Rave: blazingly fast webmail for all your email addresses",
      },
    ],
  },
  twitter: { card: "summary_large_image" },
  manifest: `${BASE}/manifest.webmanifest`,
  // New URLs (not /favicon.ico) so browsers drop the old cached icon.
  icons: {
    icon: [
      { url: `${BASE}/icon.svg`, type: "image/svg+xml" },
      { url: `${BASE}/icon-192.png`, sizes: "192x192", type: "image/png" },
    ],
    apple: `${BASE}/apple-touch-icon.png`,
  },
  appleWebApp: { capable: true, title: "Rave", statusBarStyle: "black-translucent" },
};

export const viewport: Viewport = {
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#ffffff" },
    { media: "(prefers-color-scheme: dark)", color: "#141211" },
  ],
};

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html lang="en" suppressHydrationWarning>
      <head>
        {/* The saved colour palette before the first paint (no flash of the default colours). */}
        <script dangerouslySetInnerHTML={{ __html: PALETTE_BOOT_SCRIPT }} />
        {/* <html lang> from the saved language (or the browser's) before the first paint. */}
        <script dangerouslySetInnerHTML={{ __html: LANGUAGE_BOOT_SCRIPT }} />
        {/* <html data-layout> (phone, compact or desktop) before the first paint: md: and max-md: select on it. */}
        <script dangerouslySetInnerHTML={{ __html: LAYOUT_BOOT_SCRIPT }} />
      </head>
      <body
        className={`${inter.variable} ${jetbrainsMono.variable} font-sans antialiased`}
      >
        <Providers>{children}</Providers>
      </body>
    </html>
  );
}
