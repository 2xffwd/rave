# Privacy and security

- Remote images through Rave's proxy, so senders never see your IP; tracking pixels dropped (on
  in the provided configurations).
- Settings → Reading → Privacy → *Remote images* chooses when a message's images load by
  themselves: *Load through the image proxy* (the default when the server has the proxy),
  *Only from contacts and allowed senders* (any of a contact's addresses, and addresses or whole
  domains such as `@example.com`, which also covers its subdomains, on your own list) or *Never
  automatically*. Without the proxy images would come straight from the sender's server, so they
  wait unless the sender is allowed. *Show images* on a message always loads them (through the
  proxy when it is on); in *Only from contacts and allowed senders* the banner also offers *Always
  show images from this sender*. Mail whose images wait is not prefetched, so no server hears of
  it before you let it.
- **Sender check** ([details](#sender-check)): a small shield on the From line shows whether the
  receiving mail server verified the sender (DKIM, SPF, DMARC), with the details on a click, and a
  warning above the message when the sender looks forged: DMARC failed, the display name borrows a
  contact's name, another address or one of your own domains, or the domain only looks like one
  you know (`paypa1.com`, `exarnple.org`, international letters). Never blocks anything.
- Chat search: Rave holds the keys of your chat accounts on the
  server and decrypts messages there, so its chat search index (`DATA_DIR/<user>/tantivy-chat/`,
  next to the mail index) holds the plain text of encrypted chats and of files posted in them,
  as the mail index holds your mail. Whoever can read the data directory can read it. It is
  deleted when you disconnect a chat account (the whole index once none is left) and with the
  user.
- Rave keeps a few local usage counters per user: how many messages were sent, received,
  imported or deleted (and their total size), chat messages per network, tasks created and
  done, and similar, per month, plus sent mail and chat messages by weekday and hour. Only counts
  and sizes from a fixed list: no content, subjects, names or addresses. They stay in your own
  database, are never sent anywhere, are part of a user export and are deleted with the user.
  `INTERNAL_STATS=false` turns counting off for the whole server.
- In-browser PGP, passkeys and TOTP. Passwords and tokens of connected accounts are stored
  encrypted (AES-256-GCM) under keys in the data volume and never sent to the browser.
- Files can be shared read-only with other users and by public link, with expiry, password,
  download limit and one place to remove them ([details](#public-links-to-files)).
- Several users: an administrator page to add users, reset passwords, disable, export a
  mailbox (Maildir) and delete with a 30-day grace period (in the stack).

## Public links to files

Public links ([sharing](files.md#sharing)) are pages on Rave's own address that anyone with the
link may open, so they are built not to give away more than the one item and never to run
what is in it:

- **The link**: 32 random bytes (256 bits), not guessable or listable. The server looks it up by
  its SHA-256, so the secret itself is never compared in the database; it is kept so the owner
  can copy the link again (whoever can read the server's data can read the files anyway). Every
  link that cannot be used (unknown, expired, removed, at its download limit, its item in the
  trash, its owner disabled, links off) gives the same answer.
- **Nothing runs from Rave's address**: downloads are always `attachment`, with `nosniff` and a
  sandboxing CSP (no script, a unique origin), whatever the file's type; an SVG or HTML file is
  saved, never shown. Only PNG, JPEG, GIF and WebP pictures whose first bytes match are shown
  in the page, sandboxed too. File names are shown as text.
- **Passwords** are stored as Argon2id. A correct one sets a cookie for that link only
  (`HttpOnly`, `SameSite=Strict`, its own path, 12 hours, never past the expiry) signed with a key
  derived from the stored hash, so a new password or none ends it. A password has at least 8
  characters. Each try is counted before it is checked, so tries sent together cannot get past
  the lock: every ten wrong ones in a row lock the link, the first time for 15 minutes, then for
  an hour each time until the right one is given (at most about 240 tries a day, and someone
  with the link cannot keep its recipients out for longer than an hour). At most two link passwords are
  checked at once on the server (a busy server answers *try again shortly*), and tries are also
  limited per address (as sign-in).
- **Limits**: page and API requests per address; at most 200 live links per user; a download
  limit is checked and counted in one step, and with one set, partial (`Range`) downloads are
  not served, so they cannot get around it.
- **No traces**: the page and every answer are `no-store`, `no-referrer` and `noindex`; the
  app's service worker does not keep `/s/` pages; links contain no name or user. The server log
  notes links made, removed and locked, never the token; a request log at debug level would show
  paths, so keep it off in production.
- **Who may share**: not users on another mail server (`ALLOW_CUSTOM_MAIL_SERVERS`), so the server
  cannot become free public hosting for anyone with a mailbox elsewhere; never in the demo.
  Public links are off by default; an administrator turns them on with `FILES_PUBLIC_LINKS=true`,
  and setting it back to `false` turns links off for everyone (existing ones stop at once).
- **Audit**: each link's downloads and last access show under *Shared by me*; the server keeps a
  log of links and shares made, removed, opened (once an hour), downloaded and wrong passwords,
  without addresses, for 90 days.

Sharing with other users of the server is read-only: each request checks that the share is
yours and that the file is inside what was shared, in the owner's files, as they are now. An
address that does not exist and one that cannot be shared with get the same answer, and a user
who asks for ten such addresses in ten minutes must wait, so sharing is no way to list the
server's users.

## Sender check

The shield next to the sender in the reading pane:

| Mark | Meaning |
|---|---|
| Green shield with a tick | A trusted server checked the message and DMARC passed (or, without DMARC, a DKIM signature of the From domain). |
| Grey shield | A trusted server checked it, but nothing proves the sender (no DMARC, or a signature of another domain). |
| Grey shield with a question mark | Not checked: no results from a server Rave trusts. |
| Amber shield, and a note above the message | A warning (below). |

A click shows DMARC, each DKIM signature and SPF with their results and domains, which server
checked them and why Rave trusts it. Mail you sent yourself (in Sent or Drafts, or with a copy
there) has no shield; mail that only claims to come from your address (a classic of extortion
spam) is checked like any other, so a failed DMARC or "not checked" shows on it.

**Where the results come from.** Mail servers write what they found into an
`Authentication-Results` header (RFC 8601). Anyone can write such a header into the mail they
send, so Rave reads only the newest one (the topmost: each server adds its headers above the
ones already there), and only when it was written by a server Rave trusts:

- *Mail that arrives in your mailbox directly*: the server your administrator named in
  `TRUSTED_AUTHSERV_IDS` (see [configuration](configuration.md)), or one you trusted yourself. A
  message that is not checked shows which server wrote its newest header, with *Trust
  &lt;server&gt;*: do that only if it is the server that receives your mail. A server that writes
  no header of its own leaves the topmost one to the sender, which is why nothing is trusted
  until you or the administrator say so. A server that writes one header per check (OpenDKIM,
  OpenDMARC and an SPF milter each add one) has them read together: the headers right below the
  newest with the same server name, up to the first other header; a check already found is never
  replaced by one further down. Such a server should remove headers with its own name from
  incoming mail, as RFC 8601 asks (else a sender could add a check it did not write).
- *Mail fetched from another account* ([connected accounts](other-accounts.md)): Rave puts an
  `X-Rave-Fetched-From` line above each message it fetches, and right below it
  `X-Rave-Fetch-Token`, a random value made for that delivery and kept in the account's fetch
  record. The headers below them are the ones the account's own server wrote when the mail
  reached it there; the newest of those is read: Gmail's (`mx.google.com`) and Microsoft's (see
  below) are trusted without asking; for other providers *Trust &lt;server&gt;* applies to that
  account only. The message must be in that account's fetch record by its Message-ID *and* carry
  that delivery's token: a sender can write both lines into mail sent straight to you (and get
  the Message-ID into the record by sending the same message to your Gmail first), but cannot
  know the token. The results are the source's: what Google or Microsoft found when the message
  reached them, not a new check.

**Limits of the providers' results.**

- *Mail fetched by an earlier version of Rave* carries no token and shows as not checked.
- *Microsoft* (Outlook.com, Microsoft 365) writes its header without a server name, so it cannot
  be told from one a sender wrote by its name. Rave believes it only for a verified fetched
  message that also carries `X-MS-Exchange-Organization-AuthAs: Anonymous`: Exchange removes
  `X-MS-Exchange-Organization-*` headers from incoming mail, so only Exchange wrote it, and it
  marks mail from outside the organization, which Exchange always gives a header of its own.
  Mail from inside your organization, or from a server that drops these headers, shows as not
  checked. A header without a server name is never believed for mail that arrives directly.
- *Only the provider's newest header* is read for fetched mail, never several together.

A trusted server matches by name or by domain (`mx1.example.com` and `mx2.example.com`). *Stop
trusting* in the details takes it back. Rave does not verify DKIM itself when no header can be
used: the signing key would be looked up in the sender's DNS when you open the message, which
tells them when it was read, and keys are replaced over time, so older mail would fail. Such
mail shows as not checked.

**Warnings** (an amber note above the message; it still opens as usual):

- *DMARC failed* at a trusted server: the From domain's owner does not vouch for the message.
- *The name shows another address*: the display name holds an email address on another domain
  than the sender's (`"bob@example.org" <x@example.net>`; `"support@example.org"
  <noreply@example.org>` is fine).
- *The name is a contact's*: the display name is a contact's name but the address is none of
  that contact's, and not one you have written to.
- *The name mentions your domain*: one of your own domains (from your identities) appears in the
  name while the address is elsewhere (`"example.com IT support"`).
- *A look-alike domain*: the sender's domain is not one you correspond with but looks like one
  (your own domains, the domains of people you have written to and of your contacts) or like a
  short list of brands that phishing copies (PayPal, Apple, Google, Microsoft, Amazon and a few
  more): the same letters in another alphabet or with digits (`paypa1.com`, Cyrillic `а`,
  `rn` for `m`), one letter added, left out, changed or swapped in a name of five letters or
  more (`exampel.com`), or a brand under another ending (`paypal.co`). A known company's other
  country domain (`example.de` for `example.se`) is not flagged, nor is a sender on a brand or a
  well-known mail provider (`ymail.com` and `email.com` are not `gmail.com`). Letter pairs that
  look like one letter (`rn`, `vv`, `cl`) count only in names of six letters or more. Letters of
  two alphabets mixed in one name are flagged on their own.

The results are worked out each time a message is opened, from its stored headers, so they
follow your contacts and trusted servers as they change (the domains you correspond with are
kept in memory between messages and read again when your contacts or the addresses you write to
change). An `Authentication-Results` header is read up to its first 16 KB.

## Sender images

The message list (on phones, and on wider screens if you choose), the conversation and the
reading pane show a picture for each sender, from the first of these sources that has one
(Settings → Reading → Senders):

1. **Your contacts' photos** (on). Looked up in your browser from your own contacts; nothing is
   asked of anyone else.
2. **Brand logos (BIMI)** (on). The SVG logo a domain publishes at `default._bimi.<domain>`
   (`v=BIMI1; l=https://...`). Only for domains whose DMARC policy is enforcing (`p=quarantine` or
   `p=reject`, at 100 %; a subdomain without a record of its own follows its organisational
   domain's `sp=`), never for freemail domains (gmail.com, outlook.com, hotmail.*, yahoo.*,
   icloud.com, proton.me, gmx.*, ... where anyone can have an address).
3. **Gravatar and Libravatar** (off). The SHA-256 of the address: the domain's own Libravatar
   server when it announces one (DNS SRV `_avatars-sec._tcp`, asked on port 443 only, and only
   for new mail, see below), else Gravatar, else Libravatar, always with `d=404`.
4. **Website icons** (off). `/apple-touch-icon.png`, then `/favicon.ico` (the largest PNG inside
   it), then the icon the home page declares, on the address's domain and then its registrable
   domain; never for freemail domains.
5. Otherwise the coloured letter, as before.

**Relay senders.** Services that mail on someone's behalf from one shared address, with the
person's name as the display name ("Alex Doe <notifications@github.com>", "Sam Lee via
LinkedIn", "J. Smith (Jira)"), show the person's coloured letter (the colour from the name, the
suffixes "(via ...)", "(Google Docs)", "via ..." taken off) with the service's image, whatever the
address finds above, as a small badge in the corner. An address is a relay when it is one of the
known services (GitHub, GitLab, Atlassian, Bitbucket, Slack, Google Docs, Drive and Calendar,
Microsoft Teams and SharePoint, LinkedIn, Facebook, Discord, Figma, Notion, Trello, Asana, Linear;
`frontend/src/lib/relaySenders.ts`), or when your own mail has it with three or more clearly
different display names (no word in common; worked out on the server from the message index
and kept an hour, `GET /api/relay-senders`). Mail whose name is the service's own ("GitHub",
"github-actions[bot]", "LinkedIn Messages", the address) keeps the big logo. No contact photo is
looked for, as there is no address of the person's to match.

**When lookups happen, and what the outside learns.** Your browser only ever loads these images
from Rave. Rave's server does the lookups (through the same guarded client as the image proxy:
public addresses only, https on port 443 only on every redirect, no cookies or Referer, three
redirects at most) at two moments:

- **When new mail arrives** (synced from the last `IMAGE_PREFETCH_DAYS`, like the image proxy's
  prefetch), for its sender, in the background. This may ask the sender's own domain, a
  subdomain too: `_dmarc` and `default._bimi` TXT records, the BIMI logo, the Libravatar SRV
  record and server, the site's icons. The sender learns that the mail reached your server, at
  the time it arrived, not whether or when you read it.
- **When a row is shown** whose sender is not in the cache yet (older mail, another choice of
  sources, an entry that expired). Then only the **registrable domain** is asked (`example.com`
  for `news@u8f3a.mail.example.com`: its DMARC `sp=` policy, its BIMI record, its icons), never
  the subdomain, and Gravatar and Libravatar's own server, never the domain's Libravatar server
  (it would get the address's hash). A subdomain's own logo or icon is used only when it was
  found when mail from it arrived. What is still visible: the registrable domain's DNS servers
  (often only through your resolver's cache) and web server can see that the domain was looked
  up at that time, and Gravatar and Libravatar see the address's hash. A sender that
  gives every recipient its own domain can still tell from that when you looked at its mail,
  but not from a per-recipient subdomain or address of a shared domain.
- **When the Contacts view shows a contact without a photo of its own**: each of its addresses
  is looked up as for a row shown (registrable domain only), so with Gravatar and Libravatar on,
  the hash of **every address in your contacts** you scroll past goes to them, not only those of
  people who wrote to you.

Results are kept per user under the image cache: an image for 30 days, "none" for 7 days (1 hour
when a lookup failed). BIMI logos and site icons are kept once per domain, for every address
there; Gravatar per address. The cache is kept under 32 MB per user (the oldest entries go).
Lookups are limited: one at a time per domain over the server (other addresses wait for its
answer), six at a time over the server and two per user, and 2,000 new ones per user and hour
(rows, the conversation and the Contacts view together; as many again for new mail). A row whose lookup cannot start within a few seconds, or whose
user's hourly lookups are used up, shows the letter, nothing is remembered and it is asked
again on a later view. Gravatar and website icons tell those services about every sender you
look at, which is why they are off by default. `AVATARS_ENABLED=false` turns the lookups off for
the whole server; the public demo never makes them (contact photos only).

**Safety.** Only PNG, JPEG, GIF and WebP (recognised by their bytes, not the sender's
Content-Type) and BIMI's SVG are kept, at most 256 KB, served with `nosniff`, `no-referrer` and
`Content-Security-Policy: sandbox`. SVG logos are not passed through: they are parsed (no DTD or
entities) and written out again from an allow-list close to BIMI's SVG Tiny PS profile (shapes,
paths, gradients, text, plain styles). Scripts, event attributes, `foreignObject`, `image`,
animation, links to other documents, every `url()` except `#fragment`, CSS image functions
(`image-set()`, `image()`, `src()`, `element()`, `cross-fade()`) and anything with `://` are
dropped; a logo with more than 200 `<use>` is refused, and a `<use>` of a part holding a `<use>`
(copies of copies) is dropped. The pages only ever show them through `<img>`, where browsers run
no script anyway. Logos are not
rasterised: that would need an SVG renderer in the server for little gain once they are rebuilt
this way.

**Caveat (spoofing).** Rave does not yet read `Authentication-Results`, so the logo is chosen by
the From address alone, not by whether that message passed DMARC. Requiring an enforcing DMARC
policy means a forged message from such a domain is rejected or sent to spam by a receiving server
that checks DMARC; if yours does not, a forgery that reaches the inbox would show the real
domain's logo. Verified Mark Certificates (`a=`) are not checked either, so a logo only says what
the domain's owner chose to publish, like a website's icon: a look-alike domain can publish a
look-alike logo.

## Two-step verification and passkeys

Settings → My account → Security offers three ways to protect the Rave sign-in. They protect
Rave only: mail apps that connect over IMAP and SMTP are not affected.

- **Authenticator app (TOTP)**: after the password, a six-digit code from an app such as
  Google Authenticator or Aegis.
- **Passkeys for two-step verification**: after the password, confirm with a passkey instead of
  (or besides) the code. Any passkey provider works: password managers such as Bitwarden and
  1Password, the device's own passkeys (Touch ID, Face ID, Windows Hello, Android) and security
  keys. User verification (PIN or biometric) is *preferred*, not required: the password is the
  other factor. Each passkey has a name and is listed and removed one by one.
- **Passwordless passkeys**: sign in with the passkey alone, without the password. Rave signs in
  to your mailbox over IMAP with your mail password, which it does not keep in usable form: at
  enrolment it encrypts the password with a key only the passkey can produce, through the
  WebAuthn **PRF extension**, and a passwordless sign-in decrypts it with the same output. So a
  passwordless passkey needs a provider and browser that support PRF (most built-in
  authenticators and FIDO2 security keys do; some password managers do not, and some save the
  passkey anyway, leaving an unusable entry you can delete there). Where the browser reports
  through `PublicKeyCredential.getClientCapabilities()` that it has no PRF, Rave says so before
  starting and suggests a passkey for two-step verification instead. A password change removes
  passwordless passkeys (they wrap the old password); passkeys for two-step verification stay.
  *Passkey-only sign-in* turns password sign-in off for the account.

With both TOTP and passkeys for two-step verification, sign-in asks for the passkey first and
offers the code instead. A second factor is asked for before the password is checked, so the
question does not tell whether the password was right. What that question does tell, to anyone
who types the address: whether the account has two-step verification, which kinds
(`mfa_methods`), and, with a passkey for two-step verification, the passkeys' credential ids in
the challenge (the browser needs them to find the passkey). A login without two-step
verification, or one Rave does not know, gets no challenge: its answer is the one a wrong
password gets. Two more answers come before the password is checked and are kept on purpose:
`409 ACCOUNT_NEEDS_ADMIN` when two data directories could be the login's (an administrator must
look; see `LOGIN_CASE` in [configuration.md](configuration.md)), and `503` when the two-step
settings or the user directory cannot be read (sign-in fails closed). Both tell that the login is
known to Rave, nothing about the password.

Two-step verification belongs to the person, not to a spelling of their login: sign-in finds
the same data directory whatever case is typed (see `LOGIN_CASE` in
[configuration.md](configuration.md)), with a user directory only the logins it lists sign in,
and a login on another mail server (`ALLOW_CUSTOM_MAIL_SERVERS`; another host, port or TLS
setting than the configured one) never reaches the configured server's data. That guarantee
needs a user directory, or a mail server that accepts one spelling of each user apart from case:
one that also takes `erik` for `erik@example.com` makes `erik` another person to Rave, with its
own data and without the second factor. Set `LOGIN_REQUIRE_ADDRESS=true` for such a server
([configuration.md](configuration.md#one-data-directory-per-person)). If the two-step settings cannot be read, sign-in is refused (503) rather than let
through with the password alone.

Wrong answers are counted per source (an IPv4 address, or an IPv6 /64; behind a reverse proxy
the address the proxy saw, see [reverse-proxy.md](reverse-proxy.md#the-clients-address)): five
wrong passwords, codes or passkey answers in a row from one source lock that source out of the
account for 15 minutes, so a stranger sending wrong passwords cannot lock the owner out. Five
wrong codes after the *right* password lock the account itself for 15 minutes, from anywhere:
whoever does that knows the password. Codes sent side by side are checked one after the other,
each seeing the failures before it, so no more than five are ever compared before the lock. Each
lock of the account in a row lasts twice as long as the one before (15 minutes, 30, 60 ... up to
a day) until a sign-in succeeds; a source's lock is always 15 minutes, as a source may be shared
(a NAT, an office) and a growing lock would let anyone there keep the owner out. A lock that runs
out starts the count over; an answer to a challenge that was
never made for the account, and a mail server that cannot be reached, are not counted.
Sign-in, re-authentication and starting a passkey ceremony are rate-limited per source too. Each
passkey challenge works once, for the account and purpose (sign-in or re-authentication) it was
made for, within five minutes; at most five wait per account, purpose and source, a new one
replacing that source's oldest, so nobody can throw out the challenge someone else is answering.
One source keeps at most 20 waiting across all accounts (its oldest replaced), and a made-up
challenge for an unknown address is not kept at all. When too many wait altogether (20 000),
new ones are refused for a while (503) rather than others' evicted.

Adding or removing a factor (the authenticator app, either kind of passkey) and turning
passkey-only on or off ask for the password again, and the second factor when one is enrolled,
unless that was done in the last ten minutes. A taken-over session alone cannot change how the
account signs in. A new authenticator app replaces the old one only after the old one was
removed.

Rave has no recovery codes: a user who lost every second factor asks an administrator to reset
their two-step verification (Administration → Users → *Reset two-step*), which removes the
authenticator app and all their passkeys and signs them out everywhere (their app tokens too).
Passkeys need `WEBAUTHN_RP_ID` and `WEBAUTHN_RP_ORIGIN` ([configuration.md](configuration.md)).
The public demo turns the Security settings off.
