# Google calendars, tasks and contacts

Rave can show and edit the calendars, [tasks](tasks.md) and contacts of one or more Google
accounts (Settings → My account → Accounts, the Google account's card). Rave only calls Google;
it needs no public address.

Google requires each installation to have its own OAuth client:

1. In Google Cloud Console, create a project and enable the **Google Calendar API**. For Google
   Tasks enable the **Google Tasks API** too, for Google Contacts the **People API**, and for
   importing a Google Drive into Files the **Google Drive API**.
2. Configure the OAuth consent screen: *External*, and **publish** it. Add the scopes
   `https://www.googleapis.com/auth/calendar`, and for the switches you want to offer
   `https://www.googleapis.com/auth/tasks` (Tasks) and
   `https://www.googleapis.com/auth/contacts` (Contacts), and
   `https://www.googleapis.com/auth/drive.readonly` (importing a Drive into Files). Unpublished apps lose access after
   7 days; an unverified app shows a warning on consent, which is fine for your own server.
3. Create an OAuth client of type **Web application** with the redirect URI
   `https://<your host>/api/calendar/google/callback`.
4. Set in `.env`:

   ```
   GOOGLE_CLIENT_ID=...
   GOOGLE_CLIENT_SECRET=...
   GOOGLE_REDIRECT_URI=https://<your host>/api/calendar/google/callback
   ```

   All three are needed, and the redirect URI must be https with a host (or http to
   `localhost`). If one is missing or the URI is wrong (`https:///api/...` when `RAVE_DOMAIN` is
   empty), neither Google calendars nor *Sign in with Google* for mail is offered: Rave logs a
   warning at start naming the missing variable or the problem, and administrators see the
   reason under Settings → Status, *Sign in with Google / Microsoft* (see
   [other accounts](other-accounts.md#sign-in-with-google--microsoft-oauth-20)).

**Tasks and contacts are asked for only when used.** Connecting an account asks Google for the
calendar only. When a user turns on *Sync tasks* or *Sync contacts* on a Google account's card,
Rave asks Google once more for that scope alone (*Approve access at Google*, an incremental
grant): the calendar access stays as it is, and accounts connected before keep working without
it. An installation set up for calendars alone therefore needs, before its users turn either
switch on: the Tasks API and/or the People API enabled in the same Cloud project, and the
`.../auth/tasks` and/or `.../auth/contacts` scopes added to the consent screen. Until an API is
enabled, the account's card says so in words and links to the console page that enables it.

**Importing a Google Drive** (Files → Import, or *Google Drive* on the account's card, only with
`FILES_ENABLED`) asks the same way for `https://www.googleapis.com/auth/drive.readonly`, read
only: Rave never changes anything in Drive. It needs the **Google Drive API** enabled in the
project and the scope on the consent screen; until the API is enabled the import stops with a
link to the console page that enables it, and Resume goes on. `drive.readonly` is a *restricted*
scope: like Gmail's, Google shows the "unverified app" warning for your own client, which is fine
for your own server (verification with a security assessment is only needed for apps offered
to the public). Users without a Google sign-in can import a Takeout archive instead.

## What Google Contacts does

- The account's **My Contacts** become an address book named *My Contacts*, both ways (Other
  contacts are not synced). Names, email addresses, phone numbers and postal addresses with their
  kinds, company, notes, birthdays and photos (fetched from Google's photo hosts only, never
  Google's placeholder) are read; changes made in Rave go back with only the changed fields,
  new contacts can be saved into it, and deleting a contact deletes it at Google.
- A contact of Rave's own with any of a Google contact's email addresses is **linked** to it
  instead of doubled: it shows the Google contact's details while linked (keeping its favourite
  mark and counts) and gets its own back if the link ends. When one Google contact matches
  several of your contacts, the one with its earliest address in Google's order is linked; the
  others stay as they are. The first sync's result ("1,840 linked to your contacts, 312 added")
  is shown on the account's card until dismissed.
- If Google changed a contact meanwhile, Rave applies your change on top of Google's copy; when
  you both changed the same field, Google's version is kept and Rave says so.
- Switching *Sync contacts* off, or removing the account, asks whether its contacts stay in
  Rave as Rave's own (the default, with their photos) or leave Rave. Nothing is ever deleted at
  Google by that.
- Synced with the calendars (and when the Contacts view opens, at most once a minute), with
  Google's sync tokens; at most 20,000 contacts and 50 MB per account, stored in batches.
- **Contacts without an email address** (a phone number, a name or a company is enough) are
  synced both ways like the others, each as a contact of its own (found by the Google contact,
  never matched to another contact); they are not offered as recipients.
- **Favourites** are Google's *starred* contacts (the favourites of Google Contacts and Android's
  contacts app), both ways: a contact starred at Google is starred in Rave, and the star on a
  contact's card in Rave adds it to or removes it from Google's starred contacts at once (the
  same Contacts permission covers it). A star changed at Google since the last sync wins at the
  next one. A star Rave had before (a contact of yours linked to a Google contact, or one starred
  in Rave before favourites were synced) stays until the star is changed at Google; the first
  sync after the update reads the whole address book once to pick up stars made at Google before.
  Otherwise Google's star is the one that counts: contacts merged into a Google contact do not
  star it in Rave, and Google's contacts switched off and on come back with Google's stars.

## Good to know

Google Workspace accounts may need the admin to trust the client under Security → API controls.
Refresh tokens are stored encrypted in the user's database.
