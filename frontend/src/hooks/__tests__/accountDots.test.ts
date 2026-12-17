import { describe, expect, it } from "vitest";
import { dotSourceOf, mailSourceAccounts, mixesAccounts, sourcesByAddress, type MailSourcesState } from "../useMailSources";

const accounts = [
  { id: 1, name: "Gmail", username: "anna@gmail.com", auth: "google", host: "imap.gmail.com", colour: "auto" },
  { id: 2, name: "Work", username: "anna@work.example", auth: "password", host: "imap.work.example", colour: "red", deliver_folder: "Work" },
];

const state = (dots = true): MailSourcesState => ({
  shown: false,
  accounts: mailSourceAccounts(accounts, "auto"),
  dots: dots
    ? {
        mailbox: { label: "anna@here.example", colour: "green" },
        deliverFolders: new Set(["Work"]),
        sentFolder: "Sent",
        byAddress: sourcesByAddress(accounts, "anna@here.example"),
      }
    : null,
});

const msg = (fetched_from: string | null, folder_name = "INBOX") => ({ fetched_from, folder_name });

describe("account dots on message rows", () => {
  it("each account has its colour: picked or automatic", () => {
    const s = state();
    expect(s.accounts.get("Gmail")?.colour).toBe("blue");
    expect(s.accounts.get("Work")?.colour).toBe("red");
  });

  it("a row's dot is its account's; mail with none is the mailbox's own, only where the accounts are known", () => {
    const s = state();
    expect(dotSourceOf(msg("Gmail"), s)).toBe("Gmail");
    expect(dotSourceOf(msg(null), s)).toBe("direct");
    expect(dotSourceOf(msg(null, "Work"), s)).toBe("direct");
    expect(dotSourceOf(msg(null, "Archive"), s)).toBeNull();
    expect(dotSourceOf(msg("PayPal Security"), s), "a name no account has").toBeNull();
  });

  it("only a list with mail of two accounts or more shows them", () => {
    const s = state();
    expect(mixesAccounts([msg("Gmail"), msg(null)], s)).toBe(true);
    expect(mixesAccounts([msg("Gmail"), msg("Work")], s)).toBe(true);
    expect(mixesAccounts([msg("Gmail"), msg("Gmail")], s), "one account's entry").toBe(false);
    expect(mixesAccounts([msg(null, "Archive"), msg(null, "Archive")], s), "a folder Rave keeps no accounts for").toBe(false);
    expect(mixesAccounts([], s)).toBe(false);
  });

  it("none at all with the dots switched off", () => {
    const s = state(false);
    expect(mixesAccounts([msg("Gmail"), msg(null)], s)).toBe(false);
    expect(dotSourceOf(msg("Gmail"), s)).toBeNull();
  });

  it("in the sent folder a row's dot is the account of its From address", () => {
    const s = state();
    const sent = (from_address: string) => ({ fetched_from: null, folder_name: "Sent", from_address });
    expect(dotSourceOf(sent("anna@gmail.com"), s)).toBe("Gmail");
    expect(dotSourceOf(sent("Anna@Work.Example"), s)).toBe("Work");
    expect(dotSourceOf(sent("anna@here.example"), s)).toBe("direct");
    expect(dotSourceOf(sent("someone@else.example"), s), "an address no account has").toBeNull();
    expect(mixesAccounts([sent("anna@gmail.com"), sent("anna@here.example")], s)).toBe(true);
    expect(mixesAccounts([sent("anna@gmail.com"), sent("anna@gmail.com")], s)).toBe(false);
  });
});
