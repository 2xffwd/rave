# Unread count on the app icon (Linux)

On Windows, macOS and ChromeOS the installed Rave app shows the number of unread
messages (mail, and chat messages when Rave has chat) on its icon. Chrome does not do this on Linux: it ignores the web app's
badge there. `rave-badge` fills the gap. It gets the unread count and sends it
to the desktop with the Unity LauncherEntry D-Bus API, which **Dash to Panel**,
**Dash to Dock**, **Plank**, **KDE Plasma**'s task manager and other docks show
on the icon.

There are two ways to get the count:

- **From Rave** (`--rave`, recommended): with an *app token* that can only read
  the unread count. No mail password is stored on the desktop, and the count is
  exactly the one on Rave's app icon: unread mail in subscribed folders except
  junk and trash, plus unread chat messages (without chats that are off, low
  priority, or on a network or login whose notifications are off). It follows
  Rave's badge stream, so the count changes as mail and chat messages arrive or
  are read (chat within about a second), and polls while the stream cannot be
  used.
- **Over IMAP** (`--host`/`--user`): counts unseen mail itself, the same way
  but without chat, with the mail password from the keyring. With Python 3.12 or newer it listens
  with IMAP IDLE on the inbox; other folders are recounted every minute.

## Install

Needs Python 3, `gdbus` (GLib) and `secret-tool` (libsecret), which GNOME and
KDE desktops have. Install Rave as an app first (Chrome: *Install Rave* in
the address bar), so there is an icon to put the count on.

```bash
install -m 755 rave-badge ~/.local/bin/
```

### From Rave (app token)

In Rave, open **Settings → Security → App tokens**, choose *Create token*, give
it a name (the computer it is for) and copy the token; it is shown only once.

```bash
# The token goes into the desktop keyring (paste it at the prompt):
secret-tool store --label="Rave badge" service rave-badge url https://mail.example.com
rave-badge --rave https://mail.example.com --once   # prints the count

cp rave-badge.service ~/.config/systemd/user/
# edit the address in ~/.config/systemd/user/rave-badge.service
systemctl --user enable --now rave-badge
```

Instead of the keyring, the token can come from `RAVE_BADGE_TOKEN`. When the
token is revoked in Rave (or an administrator disables the account), the script
stops with a message; make a new token and store it again.

The count stays current while no Rave window is open: as long as the badge
script asks, Rave keeps watching the mailbox with the login it kept from your
last Rave session (as it does for push notifications). After you sign out of
Rave everywhere it has no login to watch with, and the count only changes again
once you sign in.

### Over IMAP

```bash
# The IMAP password goes into the desktop keyring:
secret-tool store --label="Rave badge" service rave-badge account you@example.com
rave-badge --host mail.example.com --user you@example.com --once   # prints the count
```

and in `rave-badge.service` use the `--host`/`--user` line. Options:
`--security tls|starttls|none` (default `tls`, port 993), `--port`. Instead of
the keyring, the password can come from `RAVE_BADGE_PASSWORD`.

## Options for both

`--cafile` (PEM of your own CA, for a server with a private certificate),
`--interval` (seconds between full IMAP counts, or between polls while Rave's
stream is down; default 60), `--app-name` (the installed app's name, default
`Rave`; apps installed before 0.18, named `Rave Mail`, are found too).

The app is found by its desktop file (`~/.local/share/applications/chrome-*-Default.desktop`
with `Name=Rave`, or `Rave Mail` from before 0.18); after reinstalling the app the new file is picked up by
itself.

## Tests

```bash
python3 -m unittest discover -s contrib/linux-badge
```
