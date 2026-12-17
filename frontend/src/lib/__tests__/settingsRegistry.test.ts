import { afterEach, describe, expect, it } from "vitest";
import { setTestLocale } from "@/test/intl";
import {
  availableGroups,
  LEGACY_SETTINGS_TABS,
  normalizeSettingsTab,
  searchSettings,
  settingsEntry,
  settingsGroups,
  SETTINGS_INDEX,
  settingsTab,
  type SettingsRequirement,
} from "../settingsRegistry";

const all = () => true;
const top = (q: string, has: (r: SettingsRequirement) => boolean = all) => {
  const [first] = searchSettings(q, has);
  return first ? `${settingsTab(first.tab)?.label} › ${first.label}` : null;
};

describe("settings registry", () => {
  it("lists every indexed setting under a tab that exists, with an anchor id", () => {
    for (const entry of SETTINGS_INDEX) {
      expect(settingsTab(entry.tab), entry.key).toBeDefined();
      expect(settingsEntry(entry).label, entry.key).toBeTruthy();
      expect(entry.id).toMatch(/^setting-[a-z0-9-]+$/);
    }
    const tabs = settingsGroups().flatMap((g) => g.tabs.map((t) => t.id));
    expect(new Set(tabs).size).toBe(tabs.length);
    expect(settingsGroups().map((g) => g.label)).toEqual(["My account", "General", "Mail", "Calendar", "Contacts", "Chat", "Notes", "Server", "Administration", "Help"]);
  });

  it("finds settings by label, description and synonyms", () => {
    expect(top("dark")).toBe("Appearance › Theme");
    expect(top("iso")).toBe("Appearance › Date format");
    expect(top("date")).toBe("Appearance › Date format");
    expect(top("swipe")).toBe("Mobile › Swipe actions");
    expect(top("password")).toBe("Security › Password");
    expect(top("2fa")).toBe("Security › Authenticator app");
    expect(top("totp")).toBe("Security › Authenticator app");
    expect(top("out of office")).toBe("Vacation › Vacation responder");
    expect(top("signature")).toBe("Accounts › Signatures");
    expect(top("gmail")).toBe("Accounts › Connected accounts");
    expect(top("smtp")).toBe("Accounts › Send through another server");
    expect(top("mailgun")).toBe("Accounts › Outgoing servers");
    expect(top("relay")).toBe("Accounts › Outgoing servers");
    expect(top("deliver folder")).toBe("Accounts › Deliver to folder");
    expect(top("shortcuts")).toBe("Reading › Keyboard shortcuts");
    expect(top("shortcut set")).toBe("Reading › Shortcut set");
    expect(top("thunderbird")).toBe("Reading › Shortcut set");
    for (const q of ["keyboard", "gmail", "outlook"]) {
      expect(searchSettings(q).some((e) => e.id === "setting-shortcut-set"), q).toBe(true);
    }
    expect(top("Reindex")).toBe("Status › Rebuild search index");
    expect(top("quick filters")).toBe("Reading › Quick filters");
    expect(top("unread filter")).toBe("Reading › Quick filters");
    expect(top("chips")).toBe("Reading › Quick filters");
  });

  it("finds the tag settings", () => {
    expect(top("merge tags")).toBe("Tags › Tags");
    expect(top("labels sidebar")).toBe("Tags › Tags in the sidebar");
    expect(top("folder to tags")).toBe("Tags › Archive a folder as tags");
    expect(settingsGroups().find((g) => g.id === "mail")?.tabs.map((t) => t.id)).toEqual(["templates", "tags", "filters", "vacation"]);
  });

  it("needs every word to match the start of a word", () => {
    expect(searchSettings("zzz")).toEqual([]);
    expect(searchSettings("   ")).toEqual([]);
    expect(searchSettings("theme blah")).toEqual([]);
    // "ark" is inside "dark" but starts no word.
    expect(searchSettings("ark").map((e) => e.label)).not.toContain("Theme");
  });

  it("leaves out what this server does not offer", () => {
    const none = () => false;
    expect(top("password", none)).toBeNull();
    expect(searchSettings("pgp", none)).toEqual([]);
    expect(searchSettings("pgp", all).map((e) => e.label)).toContain("PGP keys");
    const tabs = availableGroups(none).flatMap((g) => g.tabs.map((t) => t.id));
    expect(tabs).not.toContain("pgp");
    expect(tabs).toContain("status");
  });

  it("offers Administration only with the admin requirement", () => {
    const notAdmin = (r: SettingsRequirement) => r !== "admin";
    expect(availableGroups(notAdmin).map((g) => g.id)).not.toContain("admin");
    expect(searchSettings("add user", notAdmin)).toEqual([]);
    expect(availableGroups(all).find((g) => g.id === "admin")?.tabs.map((t) => t.id)).toEqual(["users"]);
    expect(top("add user")).toBe("Users › Add user");
    expect(top("audit")).toBe("Users › Administrators' log");
  });

  it("maps old tab names to the new tabs", () => {
    expect(normalizeSettingsTab("display")).toBe("appearance");
    expect(normalizeSettingsTab("filters")).toBe("filters");
    for (const id of ["accounts", "signin", "security", "status"]) expect(normalizeSettingsTab(id)).toBe(id);
    // Mailbox, Connected accounts and the tabs before them (Identities,
    // Other accounts) all lead straight to Accounts, no chains.
    for (const id of ["mailbox", "connected", "identities", "otherAccounts"]) expect(normalizeSettingsTab(id)).toBe("accounts");
    expect(Object.values(LEGACY_SETTINGS_TABS).every((to) => !(to in LEGACY_SETTINGS_TABS))).toBe(true);
    expect(settingsTab("mailbox")).toBeUndefined();
    expect(normalizeSettingsTab("account")).toBe("signin");
    expect(normalizeSettingsTab(undefined)).toBeNull();
    expect(normalizeSettingsTab("")).toBeNull();
  });

  describe("in Swedish", () => {
    afterEach(() => setTestLocale("en"));

    it("labels groups, tabs and settings in Swedish", () => {
      setTestLocale("sv");
      expect(settingsGroups().map((g) => g.label)).toEqual(["Mitt konto", "Allmänt", "E-post", "Kalender", "Kontakter", "Chatt", "Anteckningar", "Server", "Administration", "Hjälp"]);
      expect(settingsTab("accounts")?.label).toBe("Konton");
      expect(settingsTab("signin")?.label).toBe("Inloggning");
      expect(settingsTab("vacation")?.label).toBe("Frånvaro");
    });

    it("finds settings by Swedish words, without accents, and by English ones", () => {
      setTestLocale("sv");
      expect(top("mörkt")).toBe("Utseende › Tema");
      expect(top("morkt")).toBe("Utseende › Tema");
      expect(top("frånvaro")).toBe("Frånvaro › Frånvaromeddelande");
      expect(top("språk")).toBe("Utseende › Språk");
      expect(top("tvåstegsverifiering")).toBe("Säkerhet › Nycklar för tvåstegsverifiering");
      expect(top("autentiseringsapp")).toBe("Säkerhet › Autentiseringsapp");
      expect(top("lösenord")).toBe("Säkerhet › Lösenord");
      expect(top("dark")).toBe("Utseende › Tema");
      expect(top("out of office")).toBe("Frånvaro › Frånvaromeddelande");
      // The accounts, by the words people use.
      expect(top("konto")).toBe("Konton › Anslutna konton");
      expect(top("gmail")).toBe("Konton › Anslutna konton");
      expect(top("outlook")).toBe("Konton › Anslutna konton");
      expect(top("hämta")).toBe("Konton › Hämta e-post från ett konto");
      expect(top("skicka")?.endsWith("Skicka via en annan server")).toBe(true);
      expect(top("skicka konto")).toBe("Konton › Skicka via ett konto");
      expect(top("smtp")).toBe("Konton › Skicka via en annan server");
      expect(top("mailgun")).toBe("Konton › Utgående servrar");
      expect(top("alias")).toBe("Konton › Adresser");
      expect(top("avsändare")).toBe("Konton › Avsändaridentiteter");
      expect(top("signatur")).toBe("Konton › Signaturer");
    });
  });
});
