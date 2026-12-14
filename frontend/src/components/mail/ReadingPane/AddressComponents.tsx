"use client";

import { useState, useCallback, type ReactNode } from "react";
import { Popover } from "radix-ui";
import { Dialog } from "@/components/ui/Dialog";
import { Send, Copy, UserPlus, UserCheck, X, Search } from "lucide-react";
import { useComposeStore } from "@/stores/useComposeStore";
import { useCreateContact, useIsContact } from "@/hooks/useContacts";
import { ContactDialog } from "@/components/contacts/ContactDialog";
import { useUiStore } from "@/stores/useUiStore";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import type { EmailAddress } from "@/types/message";
import { copyText } from "@/lib/clipboard";

function AddressPopover({
  address,
  name,
  children,
}: {
  address: string;
  name?: string | null;
  children: ReactNode;
}) {
  const createContact = useCreateContact();
  const isContact = useIsContact(address);
  const [contactDialogOpen, setContactDialogOpen] = useState(false);
  const [popoverOpen, setPopoverOpen] = useState(false);
  const t = useTranslations("reader");
  const shouldAnimate = useUiStore((s) => s.effectiveAnimationMode) !== "off";

  const handleAddToContacts = useCallback(
    (data: { name: string; email: string; company?: string; notes?: string }) => {
      createContact.mutate(data, {
        onSuccess: () => setContactDialogOpen(false),
      });
    },
    [createContact],
  );

  return (
    <>
      <Popover.Root
        open={popoverOpen}
        onOpenChange={setPopoverOpen}
      >
        <Popover.Trigger asChild>{children}</Popover.Trigger>
        <Popover.Portal>
          <Popover.Content
            className={cn(
              "z-50 w-56 rounded-lg border border-border bg-background p-1 shadow-lg",
              shouldAnimate && "duration-150 data-[state=open]:animate-in data-[state=open]:fade-in-0 data-[state=open]:zoom-in-95 data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=closed]:zoom-out-95 data-[side=bottom]:slide-in-from-top-2 data-[side=top]:slide-in-from-bottom-2",
            )}
            sideOffset={4}
            align="start"
          >
            <div className="border-b border-border px-3 py-2">
              {name && (
                <p className="text-sm font-medium truncate">{name}</p>
              )}
              <p className="text-xs text-muted-foreground truncate">
                {address}
              </p>
            </div>
            <button
              type="button"
              onClick={() => {
                useComposeStore.getState().openCompose();
                useComposeStore.setState({ to: address });
                setPopoverOpen(false);
              }}
              className="flex w-full items-center gap-2 rounded-md px-3 py-2 text-sm hover:bg-accent"
            >
              <Send className="size-3.5 text-muted-foreground" />
              {t("address.composeTo")}
            </button>
            <button
              type="button"
              onClick={() => {
                void copyText(name ? `${name} <${address}>` : address);
              }}
              className="flex w-full items-center gap-2 rounded-md px-3 py-2 text-sm hover:bg-accent"
            >
              <Copy className="size-3.5 text-muted-foreground" />
              {t("address.copy")}
            </button>
            {isContact ? (
              <p className="flex w-full items-center gap-2 px-3 py-2 text-sm text-muted-foreground">
                <UserCheck className="size-3.5 text-primary" />
                {t("address.inContacts")}
              </p>
            ) : (
              <button
                type="button"
                onClick={() => {
                  setPopoverOpen(false);
                  setContactDialogOpen(true);
                }}
                className="flex w-full items-center gap-2 rounded-md px-3 py-2 text-sm hover:bg-accent"
              >
                <UserPlus className="size-3.5 text-muted-foreground" />
                {t("address.addToContacts")}
              </button>
            )}
          </Popover.Content>
        </Popover.Portal>
      </Popover.Root>

      <ContactDialog
        open={contactDialogOpen}
        onClose={() => setContactDialogOpen(false)}
        onSubmit={handleAddToContacts}
        isPending={createContact.isPending}
        initialEmail={address}
        initialName={name ?? ""}
      />
    </>
  );
}

export function AddressChip({
  address,
  name,
}: {
  address: string;
  name?: string | null;
}) {
  const displayName = name || address;

  return (
    <AddressPopover address={address} name={name}>
      <button type="button" className="inline rounded px-0.5 text-sm text-foreground underline decoration-muted-foreground/30 underline-offset-2 hover:bg-accent hover:decoration-foreground">
        {displayName}
      </button>
    </AddressPopover>
  );
}

function HighlightedText({
  text,
  query,
}: {
  text: string;
  query: string;
}) {
  if (!query) return <>{text}</>;

  const lowerText = text.toLowerCase();
  const lowerQuery = query.toLowerCase();
  const index = lowerText.indexOf(lowerQuery);

  if (index === -1) return <>{text}</>;

  const before = text.slice(0, index);
  const match = text.slice(index, index + query.length);
  const after = text.slice(index + query.length);

  return (
    <>
      {before}
      <mark className="bg-yellow-200 dark:bg-yellow-800/50 text-inherit rounded px-0.5">
        {match}
      </mark>
      {after}
    </>
  );
}

function HighlightedRecipient({
  address,
  name,
  query,
}: {
  address: string;
  name?: string | null;
  query: string;
}) {
  return (
    <AddressPopover address={address} name={name}>
      <button
        type="button"
        className="inline rounded px-0.5 text-sm text-foreground underline decoration-muted-foreground/30 underline-offset-2 hover:bg-accent hover:decoration-foreground text-left"
      >
        {name ? (
          <span>
            <HighlightedText text={name} query={query} />
            {" <"}
            <span className="text-muted-foreground">
              <HighlightedText text={address} query={query} />
            </span>
            {">"}
          </span>
        ) : (
          <HighlightedText text={address} query={query} />
        )}
      </button>
    </AddressPopover>
  );
}

function RecipientModal({
  addresses,
  open,
  onOpenChange,
}: {
  addresses: EmailAddress[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const [filter, setFilter] = useState("");
  const t = useTranslations("reader");
  const tc = useTranslations("common");

  // Escape clears the filter first, then closes.
  const handleEscapeKeyDown = useCallback(
    (e: KeyboardEvent) => {
      if (!filter) return;
      e.preventDefault();
      e.stopPropagation();
      setFilter("");
    },
    [filter],
  );

  const filteredAddresses = addresses.filter((a) => {
    if (!filter) return true;
    const query = filter.toLowerCase();
    return (
      a.address.toLowerCase().includes(query) ||
      (a.name && a.name.toLowerCase().includes(query))
    );
  });

  return (
    <Dialog
      open={open}
      onClose={() => onOpenChange(false)}
      title={t("recipients.title", { count: addresses.length })}
      description={t("recipients.description")}
      className="md:max-w-lg"
      bodyClassName="flex flex-col gap-4"
      onEscapeKeyDown={handleEscapeKeyDown}
      testId="recipient-modal-content-transition"
    >
      <div className="relative shrink-0">
        <Search className="absolute left-3 top-1/2 -translate-y-1/2 h-4 w-4 text-muted-foreground" />
        <input
          type="text"
          placeholder={t("recipients.find")}
          aria-label={t("recipients.find")}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          className="w-full rounded-md border border-input bg-background pl-9 pr-3 py-2 text-sm ring-offset-background placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2"
        />
        {filter && (
          <button
            type="button"
            onClick={() => setFilter("")}
            aria-label={tc("clear")}
            className="absolute right-3 top-1/2 -translate-y-1/2 h-4 w-4 text-muted-foreground hover:text-foreground"
          >
            <X className="h-4 w-4" />
          </button>
        )}
      </div>

      <div className="max-h-[50vh] overflow-y-auto pr-2 flex flex-col gap-2">
        {filteredAddresses.length === 0 ? (
          <p className="text-sm text-muted-foreground text-center py-4">{t("recipients.noMatch")}</p>
        ) : (
          filteredAddresses.map((a, i) => (
            <div
              key={`${a.address}-${i}`}
              className="flex flex-col text-sm border-b border-border/40 pb-2 last:border-0 last:pb-0"
            >
              <div className="font-medium text-foreground">
                <HighlightedRecipient address={a.address} name={a.name} query={filter} />
              </div>
            </div>
          ))
        )}
      </div>

      {filter && (
        <p className="text-xs text-muted-foreground text-center">
          {t("recipients.showing", { shown: filteredAddresses.length, total: addresses.length })}
        </p>
      )}
    </Dialog>
  );
}

export function AddressList({ addresses }: { addresses: EmailAddress[] }) {
  const [modalOpen, setModalOpen] = useState(false);
  const t = useTranslations("reader");
  const [modalKey, setModalKey] = useState(0);

  if (addresses.length <= 5) {
    return (
      <span className="inline">
        {addresses.map((a, i) => (
          <span key={`${a.address}-${i}`}>
            {i > 0 && ", "}
            <AddressChip address={a.address} name={a.name} />
          </span>
        ))}
      </span>
    );
  }

  const firstFive = addresses.slice(0, 5);
  const remainingCount = addresses.length - 5;

  const handleOpenModal = () => {
    setModalKey((k) => k + 1);
    setModalOpen(true);
  };

  return (
    <>
      <span className="inline">
        {firstFive.map((a, i) => (
          <span key={`${a.address}-${i}`}>
            {i > 0 && ", "}
            <AddressChip address={a.address} name={a.name} />
          </span>
        ))}
        {" "}
        <button
          type="button"
          onClick={handleOpenModal}
          className="inline rounded px-1.5 py-[1px] text-[11px] font-medium bg-muted text-muted-foreground hover:bg-accent hover:text-accent-foreground transition-colors cursor-pointer border border-border/40 select-none align-middle ml-1 relative -top-[1px]"
        >
          {t("recipients.others", { count: remainingCount })}
        </button>
      </span>

      <RecipientModal
        key={modalKey}
        addresses={addresses}
        open={modalOpen}
        onOpenChange={setModalOpen}
      />
    </>
  );
}
