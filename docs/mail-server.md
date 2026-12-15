# What Rave uses from the mail server

Rave works with any IMAP + SMTP server. Some features depend on what the server offers; this
page lists them and shows the Dovecot 2.4 settings that turn them on. Rave needs no account of
its own: people sign in with their normal mail login.

| Server feature | What it gives in Rave | Without it |
|---|---|---|
| IMAP `IDLE` | New mail in the open folder within a second | Checked every 30 s |
| IMAP `NOTIFY` (RFC 5465) | New mail in *every* folder at once (mail that server filters file into a folder shows up immediately) | Other folders are checked every 30 s |
| Full-text search (FTS) | Search also finds mail Rave has not indexed yet, and words inside attachments (Rave reads them itself) | Rave's own index only (it fills in the background) |
| ManageSieve | Filters and the vacation responder run on the server, also when no Rave window is open | Rules are kept in Rave and applied while Rave is watching the mailbox |
| Special-use folders (`\Sent`, `\Drafts`, `\Junk`, `\Trash`, `\Archive`) | Rave finds them whatever they are called | Common names are guessed |
| LMTP | Mail fetched from other accounts is delivered like incoming mail (Sieve, quota, duplicates) | It is appended to Inbox / Junk without server-side filters |

## Dovecot 2.4

### IDLE and NOTIFY

Both are on by default. Dovecot announces `NOTIFY` when mailbox list indexes are enabled,
which is the default (`mailbox_list_index = yes`). Rave logs `notify=true` when it starts
watching a mailbox.

### Special-use folders

```
namespace inbox {
  mailbox Sent    { special_use = \Sent    auto = subscribe }
  mailbox Drafts  { special_use = \Drafts  auto = subscribe }
  mailbox Junk    { special_use = \Junk    auto = subscribe }
  mailbox Trash   { special_use = \Trash   auto = subscribe }
  mailbox Archive { special_use = \Archive auto = subscribe }
}
```

### Full-text search (flatcurve), with attachments through Apache Tika

Optional with Rave: Rave indexes attachment contents itself and stops asking
the server once its own index covers the mailbox (`SERVER_SEARCH=auto`).
[attachment-search.md](attachment-search.md) explains how to switch Dovecot's FTS off then, and
what other mail programs lose. Keep it if they rely on server-side search.

```
mail_plugins {
  fts = yes
  fts_flatcurve = yes
}
fts_autoindex = yes
fts_search_add_missing = yes

language en {
  default = yes
}
language_tokenizers = generic email-address
language_filters = normalizer-icu snowball stopwords

fts flatcurve {
}

# Optional: text from PDFs, Office documents etc. (a Tika server, e.g. the
# apache/tika Docker image on port 9998)
fts_decoder_driver = tika
fts_decoder_tika {
  url = http://tika.example.internal:9998/tika/
}
```

Build the index for existing mail once (it then stays up to date by itself):

```bash
doveadm index -A -q '*'
```

To rebuild after adding Tika, remove the old index first: `doveadm fts flatcurve remove -A '*'`.

### ManageSieve

```
protocols {
  sieve = yes
}
service managesieve-login {
  inet_listener sieve {
    port = 4190
  }
}
```

and in Rave's `.env`:

```
SIEVE_HOST=mail.example.com
SIEVE_PORT=4190
SIEVE_SCRIPT=active
```

With `SIEVE_SCRIPT` Rave edits the user's active Sieve script itself, so rules made in Rave,
Roundcube's managesieve plugin or Thunderbird's Sieve add-on are one set of rules. Rules Rave's
editor cannot show are kept untouched and can be edited as Sieve text. The vacation responder
writes a `vacation` rule into the same script.

### LMTP for other accounts

Mail Rave fetches from other accounts (Settings → My account → Accounts) is best delivered over LMTP,
so the user's active Sieve script runs on it. See [other-accounts.md](other-accounts.md#dovecot-24-an-lmtp-listener-for-rave)
for the listener, the userdb it needs and `LMTP_HOST`.

### Learning spam from *Mark as Junk*

Rave moves the message to the `\Junk` folder. To teach the spam filter, let Dovecot react to
the move with IMAPSieve, for example to pipe the message to `rspamc learn_spam` (and
`learn_ham` when it is moved out of Junk again). See the
[Dovecot IMAPSieve documentation](https://doc.dovecot.org/main/core/plugins/imap_sieve.html).
With `RSPAMD_URL` set, Rave trains Rspamd itself (spam and ham).

## Other servers

- **Stalwart** offers IMAP, IDLE, full-text search and ManageSieve out of the box.
- **Gmail / Google Workspace** and **Outlook.com** work where the account allows IMAP with a
  password (usually an app password). They have no ManageSieve and no NOTIFY, so filters stay
  in Rave and folders other than the open one are checked every 30 seconds.
