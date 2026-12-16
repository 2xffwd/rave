# Browser, PWA and Android app

Rave is one web app. You can use it in a browser tab, install it as an app from the browser (a
PWA, progressive web app), or use the Rave Mail app for Android, which shows the same Rave from
your server inside a native shell. All of them can show notifications for new mail; they differ
in what the operating system lets a web page do.

<p align="center">
  <img src="screenshots/phone-list.webp" alt="Rave on a phone: the message list" width="22%">
  <img src="screenshots/desktop-inbox.webp" alt="The same Rave on the desktop: folders with the Inbox per account, the message list and an open message" width="73%">
</p>

## Phone and desktop

- Installable as an app (Chrome and Edge on desktop, Chrome on Android; Safari's home-screen and
  Dock web apps should work but are not yet tested), plus a native Android app.
- Push notifications, also with no window open; new mail within a second through IMAP IDLE and
  NOTIFY. Notifications can be turned off on one device only (Settings → Notifications → *On
  this device*), so the phone keeps them while the desktop is quiet. A notification that more
  mail arrives into says how many came since you last looked (*3 new emails*), with the latest
  under it; the icon badge keeps the total unread count.
- A phone layout with a folder drawer, swipe actions (each side chosen in Settings → Mobile) and
  pull to refresh; a three-pane desktop.
- A bottom tab bar on phones: Mail first (then Chat), and the other products you pick in
  Settings → Mobile (Calendar, Contacts, Tasks, Files, Search, Compose) in the order you set
  there. Up to five tabs fit; with more, the first four stay on the bar and the fifth place is
  *More* (⋯), a sheet with the rest, *Search everything* and Settings. More carries the unread
  counts of what is inside it (or the Calendar dot), and is highlighted while one of them is open.
- Share to Rave from other apps on Android: links, text and files open a new message (files as
  attachments).
- `mailto:` links open Rave; the unread count on the app icon (on Linux with
  [contrib/linux-badge](../contrib/linux-badge), through a read-only app token and the
  [badge API](badge-api.md)).

<p align="center">
  <img src="screenshots/phone-list.webp" alt="The message list on a phone, with the quick filters on top" width="25%">
  <img src="screenshots/phone-swipe.webp" alt="Swiping a message to archive it on a phone" width="25%">
</p>

<p align="center">
  <img src="screenshots/phone-drawer.webp" alt="The folder drawer on a phone, with the Inbox expanded into its accounts" width="25%">
  <img src="screenshots/phone-message.webp" alt="Reading a message on a phone" width="25%">
</p>

## What works where

✓ works · – not available · *partial* see the note. Notes marked *(not yet tested)* are what the
platform documents, not something Rave has been tried on.

| | Desktop browser tab | Installed PWA on desktop | PWA on Android | PWA on iPhone / iPad | Android app |
|---|---|---|---|---|---|
| **Get it** | open your server's address | Chrome, Edge or Chromium: *Install* [^install-desktop] | Chrome: *Install app* | Safari: *Add to Home Screen* | [Google Play](https://play.google.com/store/apps/details?id=se.sensnology.rave) |
| **Updates** | with your server | with your server [^updates] | with your server | with your server | Rave itself with your server; the app shell through Play |
| **Notifications with Rave closed** | ✓ while the browser runs [^push-desktop] | ✓ while the browser runs [^push-desktop] | ✓ Web Push | ✓ iOS/iPadOS 16.4+, home-screen app only *(not yet tested)* | ✓ needs `NATIVE_PUSH_RELAY` on the server [^relay] |
| **Pictures in notifications** | sender's picture; chat thumbnails in Chrome and Edge [^pictures] | ✓ | ✓ | *unknown* | ✓ sender's picture, chat thumbnails [^pictures] |
| **Notifications off on one device only** | ✓ *On this device* in Settings › Notifications | ✓ | ✓ | ✓ | ✓ the app's own switch |
| **Unread count on the icon** | count in the tab title | ✓ Windows, macOS, ChromeOS; Linux with [`rave-badge`](../contrib/linux-badge/README.md) [^badge] | *partial*: a dot or count from the notification [^android-badge] | ✓ iOS/iPadOS 16.4+ *(not yet tested)* | ✓ count on launchers that show numbers, a dot on others [^android-badge] |
| **Opens `mailto:` links** | – | ✓ Chromium 96+ [^mailto] | – | – | ✓ choose Rave Mail and *Always* |
| **Share to Rave from other apps** | – | – (ChromeOS: ✓) [^share] | ✓ links, text and files | – | ✓ links, text and files |
| **Attachment and PDF preview** | ✓ [^pdf] | ✓ | ✓ | ✓ | ✓ |
| **Word, Excel, PowerPoint preview** | ✓ with the Office converter on the server [^pdf] | ✓ | ✓ | ✓ | ✓ |
| **Starts without network** | *partial* [^offline] | *partial* [^offline] | *partial* [^offline] | *partial* [^offline] | *partial* *(not yet tested)* [^offline] |
| **Sign in with Google / Microsoft for connected accounts** | ✓ | ✓ | ✓ *(not yet tested)* | *unknown* [^oauth-ios] | ✓ through a Custom Tab [^oauth-app] |
| **File downloads** | ✓ | ✓ | ✓ | *partial*: Safari's preview and share sheet *(not yet tested)* | ✓ to Downloads [^downloads] |
| **Back button** | browser Back steps through views [^back] | Alt+← or a mouse's back button | system Back steps through views | edge swipe *(not yet tested)* | system Back closes what is open, then leaves [^back] |
| **Passkeys** | ✓ [^passkeys] | ✓ | ✓ | ✓ *(not yet tested)* | *partial* *(not yet tested)* [^passkeys-app] |
| **Printing a message** | ✓ | ✓ | ✓ *(not yet tested)* | ✓ *(not yet tested)* | ✓ Android's print service, *Save as PDF* [^print] |
| **Push passes through** | the browser maker's push service | the browser maker's push service | Google (Chrome's push service) | Apple | Google (FCM) and the push relay |

Push content is always encrypted end to end between your server and the device (RFC 8291); the
push services see only ciphertext and timing. Details for the app: [privacy of app notifications](android.md#privacy).

[^install-desktop]: Firefox has no PWA install on Linux or macOS. Firefox 143+ on Windows can pin
    a site to the taskbar as a web app (*Taskbar Tabs*); Rave has not been tried that way.
    Safari 17+ on macOS Sonoma or later: *File → Add to Dock* (not yet tested with Rave). A
    Rave tab in Firefox still gets Web Push notifications.

[^updates]: The service worker loads pages from the network first (falling back to the cached
    copy after 3 s or when offline), so a new Rave version on the server is picked up at the next
    start. Nothing to update on the device.

[^push-desktop]: Desktop browsers deliver Web Push only while the browser process runs. Chrome
    and Edge can keep running after the last window closes (the *Continue running background
    apps* setting on Windows and Linux; on macOS until you quit the browser). Turn notifications
    on in Rave under Settings → Notifications.

[^relay]: The app gets push through Firebase Cloud Messaging and a push relay; your server needs
    `NATIVE_PUSH_RELAY`. Without it everything else in the app works and the app says the server
    does not send notifications. See [Android app and push](android.md).

[^badge]: The installed app sets the count with the Badging API, from the open window and from
    each mail push. Chrome ignores it on Linux; [`contrib/linux-badge`](../contrib/linux-badge/README.md)
    shows it on Linux docks through a read-only app token and the [badge API](badge-api.md).

[^android-badge]: Android has no badge API for web pages or apps: launchers draw the icon badge
    from the app's notifications. Chrome does not support the Badging API on Android, so the PWA
    shows whatever the launcher makes of its notifications (usually a dot). The app keeps one mail
    notification numbered with the unread count and renumbers it as mail is read, also through
    silent `badge` pushes; the Pixel launcher shows a dot (the number in its long-press menu),
    One UI, ColorOS/OxygenOS and MIUI show the number. ColorOS/OxygenOS need *App icon badges*
    turned on in the app's notification settings. With no notification showing there is no badge.
    The notification's text counts only the new messages since it was last cleared or the app was
    open ("3 new messages"), not the unread count, and lists the latest few.
    Chat has its own notification per room, without a number: launchers that count every
    notification (One UI, ColorOS) add one per chat room showing, so with two chats showing the
    badge can read two more than the unread count. Calendar reminders count one each, as before.

[^pictures]: Settings → Notifications → *Show pictures in notifications* (on by default). Pushes
    carry no pictures themselves (they must stay small): they carry short-lived signed addresses on
    your server, valid for 15 minutes, for that user and that one picture, which the device fetches
    when the notification arrives. The address is sealed: a proxy's access log shows neither the
    user nor the sender or room. Avatars are about 96 px, chat picture thumbnails about 320 px
    (the sender's thumbnail or the homeserver's, never the original). A message that could not be
    decrypted gets no picture. Slow or missing pictures leave the text alone.

[^mailto]: The manifest registers Rave for `mailto:` (`protocol_handlers`). Chrome and Edge ask
    the first time a `mailto:` link is opened. Not supported by Chrome on Android, Firefox or
    Safari.

[^share]: Web Share Target: Rave appears in the share sheet of Chrome on Android (and ChromeOS)
    once installed. Shared links and text open a new message; files (up to 10, 25 MB each, 50 MB
    in all, common document, image, audio, video and archive types) become attachments. A share
    of contact cards only (vCard, `.vcf`, from the phone's contacts app) opens Contacts instead:
    one card fills in the new-contact form, several show a list to pick from; you choose the
    address book and save. Exactly the cards shown and chosen are saved, with all they hold
    (every address and phone number with its kind, birthday, postal addresses; vCard 2.1 from
    Android and Samsung with quoted-printable names too). Saved in Rave only, a card whose
    contact is already there only fills in what that contact lacks. The Android app does the same. Windows,
    macOS and Linux have no share target for PWAs in Chrome; Safari and Firefox have none at all.

[^pdf]: PDFs are drawn in the page with pdf.js on every platform, since the browsers' own viewers
    are blocked in Rave's sandboxed frame and Android's WebView cannot show PDFs. Office files
    (Word, Excel, PowerPoint, OpenDocument, RTF) are converted to PDF by the server when it has
    rave-office's converter (see the stack's *Office previews*) and shown the same way; without it they download.

[^offline]: The service worker keeps the app shell, and Rave keeps the folder list, the first page
    of each message list, the 40 most recently opened messages and searches in IndexedDB
    (up to 7 days), so Rave opens at once and shows them without a network. Other mail, search and
    sending need the server. The app's WebView uses the same service worker; when the server cannot
    be reached at all the app may show its own error screen instead.

[^oauth-ios]: The sign-in leaves Rave for the provider and comes back to Rave's callback, which
    needs a cookie set when it started. Home-screen web apps on iOS keep their own cookies, apart
    from Safari, and open other sites in an in-app browser; whether the callback lands where the
    cookie is has not been tested. If it fails, add the account from Safari or a desktop: it is
    stored on the server, so every device has it afterwards.

[^oauth-app]: Google refuses sign-ins inside an app's WebView, so the app opens the provider in a
    Custom Tab and hands the result back to its WebView. Nothing changes in the OAuth clients. See
    [Android app and push](android.md#oauth-sign-ins-from-the-app).

[^downloads]: The app downloads with the session's cookies into the Downloads folder (and honours
    private CAs that the system download manager would refuse); a notification opens the file.

[^back]: Rave keeps the current view (folder, message, search, settings tab) in the address, so
    Back steps through views. In the app, Back first closes what Rave has open (a dialog, a
    message), then leaves the app; predictive Back is supported.

[^passkeys]: Passkey sign-in needs `WEBAUTHN_RP_ID` on the server
    ([configuration](configuration.md)).

[^passkeys-app]: The app turns WebAuthn on when the device's WebView supports it. Android only
    lets an app use passkeys for a domain that lists the app in `/.well-known/assetlinks.json`,
    which Rave serves when passkeys are configured (the Play app; other builds only with
    `PASSKEY_ANDROID_APPS`). Android checks that file from the internet,
    so it must be reachable at `https://<WEBAUTHN_RP_ID>/.well-known/assetlinks.json` with a
    publicly valid certificate and no redirect; when `WEBAUTHN_RP_ID` is a parent domain of
    Rave's address, or your proxy answers `/.well-known/` itself, serve the same file there. A
    server reachable only on your own network cannot pass that check: add passkeys in a browser
    and sign in to the app with your password (and TOTP).

[^print]: Browsers print the message from a hidden sandboxed frame in the page, so the print
    dialog opens over Rave. The app's WebView cannot print by itself: the page hands the same
    sandboxed document to the app, which prints it with Android's print service (a printer or
    *Save as PDF*). Remote images are printed only when they were allowed for that message.

## Installing the PWA

Rave must be served over HTTPS (or opened as `localhost`) to be installable.

- **Linux and Windows (Chrome, Edge, Chromium):** open Rave, then click the install icon at the
  right end of the address bar, or open the browser menu and choose *Cast, save and share →
  Install page as app* (Chrome) or *Apps → Install this site as an app* (Edge). Menu wording
  varies between versions.
- **macOS:** the same in Chrome or Edge. In Safari 17 or later (macOS Sonoma or later):
  *File → Add to Dock*.
- **Android:** in Chrome, open the menu (⋮) and choose *Install app* (older versions: *Add to
  Home screen*), or accept the install prompt. Then turn notifications on in Rave under
  Settings → Notifications.
- **iPhone and iPad:** in Safari, tap *Share* and *Add to Home Screen*, then open Rave from the
  home screen. Notifications and the icon badge only work in the home-screen app (iOS/iPadOS 16.4
  or later), and you have to turn them on there, under Settings → Notifications.

To remove it, uninstall it like any app (Chrome: the app window's menu → *Uninstall*; Android and
iOS: long-press the icon).

## Android app

**Notifications in the app** (0.18.0 and later): mail, chat, calendar and tasks each have their own
channel in Android's settings (sound, importance, off) and their own group, so they are never stacked
together. Mail keeps one notification, numbered with the unread count for the icon badge, that lists
the latest mails. Chat shows one conversation per room (the last five messages, with the senders'
pictures and picture thumbnails); it goes away when the room is read on another device, and tapping
it opens the room.

Rave Mail for Android is [on Google Play](https://play.google.com/store/apps/details?id=se.sensnology.rave) (package `se.sensnology.rave`). It does not
include a mail service: it connects to your Rave server.

1. Install Rave Mail and open it.
2. Enter your server's address, for example `mail.example.com`. It must use HTTPS; a private CA
   works once its certificate is installed in Android's settings. Rave under a sub-path
   (`BASE_PATH`) is not supported.
3. Sign in as in the browser.
4. Turn notifications on in Rave under Settings → Notifications and allow them when Android asks.
   This needs `NATIVE_PUSH_RELAY` on the server: see [Android app and push](android.md).
5. Open a `mailto:` link once and choose Rave Mail and *Always*.

*Change server* (on the error screen, and on a long press of the app icon) signs you out and
removes everything the app has stored. The app and the installed PWA can be used side by side;
both get notifications. Building the app yourself: [android/README.md](../android/README.md).
