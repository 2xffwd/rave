import type { Metadata } from "next";

// A public link's page: never indexed, and the token in its address never
// sent on as a referrer (the server's headers say the same).
export const metadata: Metadata = {
  title: "Rave",
  robots: { index: false, follow: false, nocache: true },
  referrer: "no-referrer",
  openGraph: null,
  twitter: null,
};

export default function ShareLayout({ children }: { children: React.ReactNode }) {
  return children;
}
