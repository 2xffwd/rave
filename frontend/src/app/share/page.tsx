"use client";

import { PublicSharePage } from "@/components/files/PublicSharePage";

/**
 * A public link to a file or folder (#118): the server serves this page at
 * `/s/<token>` (exported as share.html); it reads the token from the address.
 */
export default function SharePage() {
  return <PublicSharePage />;
}
