"use client";

import { HardDriveDownload } from "lucide-react";
import { DriveImportControls } from "@/components/files/FilesImport";
import { useFilesEnabled } from "@/hooks/useFiles";
import { driveImportOf, useFilesImports } from "@/hooks/useFilesImport";
import { useTranslations } from "@/lib/i18n";
import type { AccountsContext, ConnectedAccount } from "./model";

/**
 * Google Drive on a Google account's card: import it into Files (read
 * only), with the import's progress and summary. Only when Files are on and
 * the account has its Google connection (the calendar switch makes it).
 */
export function GoogleDriveImport({ account, ctx }: { account: ConnectedAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts.googleDrive");
  const files = useFilesEnabled();
  const cal = account.calendar;
  const show = files && account.provider === "google" && ctx.googleConfigured && !!cal;
  const imports = useFilesImports(show);
  if (!show || !cal) return null;
  return (
    <div className="space-y-3 p-4" data-testid="service-google-drive">
      <div className="flex items-start gap-3">
        <HardDriveDownload className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
        <div className="min-w-0 flex-1">
          <div className="text-sm font-medium">{t("title")}</div>
          <div className="mt-0.5 text-xs text-muted-foreground">{t("description")}</div>
        </div>
      </div>
      <div className="pl-7">
        <DriveImportControls account={cal} job={driveImportOf(imports.data?.jobs, cal.email)} />
      </div>
    </div>
  );
}
