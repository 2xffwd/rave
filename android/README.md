# Rave for Android

A small native shell around the user's own Rave server: one Activity with an Android System
WebView (androidx.webkit), plus what only an app can do — `mailto:` and share intents, native push
notifications, downloads with the session's cookies, and the OAuth callback bounce.

- Package `se.sensnology.rave`, app name "Rave" (was "Rave Mail" up to 0.17), minSdk 26, target/compile SDK 36.
- Kotlin, plain Views (no Compose, no AppCompat): the only native screens are the setup screen,
  an error screen and a thin top bar shown on foreign sign-in pages.
- Strings in English (`values/`) and ten more languages (`values-sv/`, `values-de/`, …; all listed
  in `localeFilters`).

## Build

Needs JDK 17 and the Android SDK (platform 36). `local.properties` with `sdk.dir=...` or
`ANDROID_HOME` must point at the SDK.

```sh
cd android
./gradlew assembleDebug            # app/build/outputs/apk/debug/app-debug.apk
./gradlew testDebugUnitTest lint   # JVM unit tests and lint
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

Without `app/google-services.json` the build works and the app runs; push is then unavailable and
the build prints `app/google-services.json not found, building without push notifications.`
(`BuildConfig.PUSH_CONFIGURED = false`; the app logs the same at start).

### Release (Play)

The upload key is never committed. Give it through the environment (or as Gradle properties in
`~/.gradle/gradle.properties`: `raveSigningStorePath`, `raveSigningStorePassword`,
`raveSigningKeyAlias`, `raveSigningKeyPassword`):

```sh
export RAVE_SIGNING_STORE_PATH=$HOME/keys/rave-upload.jks
export RAVE_SIGNING_STORE_PASSWORD=...
export RAVE_SIGNING_KEY_ALIAS=upload
export RAVE_SIGNING_KEY_PASSWORD=...
./gradlew bundleRelease -PreleaseVersion=1.0.0   # app/build/outputs/bundle/release/app-release.aab
```

`versionCode` is derived from `-PreleaseVersion` (major·10000 + minor·100 + patch). Create the
upload key once with `keytool -genkeypair -v -keystore rave-upload.jks -alias upload -keyalg RSA
-keysize 4096 -validity 10000`, and turn on **Play App Signing** when creating the app in the Play
Console (Google holds the app signing key; the upload key can be reset). The SHA-256 of the *app
signing* certificate (Play Console → App integrity) is `PLAY_APP` in
`backend/src/mfa/passkey.rs`: Rave serves it in `/.well-known/assetlinks.json` and accepts the
app's `android:apk-key-hash:` origin, for passkeys in the WebView. It is the only build every
server trusts; any other build needs `PASSKEY_ANDROID_APPS` on the server (below).

### Side-by-side test build

The `preview` build type is a release build (minified, upload-key signed) with package
`se.sensnology.rave.test`, label "Rave test" (`src/preview/`) and version name `<version>-test`,
so it installs next to the Play app for trying a change on a phone:

```sh
set -a; . /path/to/signing.env; set +a
./gradlew assemblePreview -PreleaseVersion=0.12.0   # app/build/outputs/apk/preview/app-preview.apk
adb install -r app/build/outputs/apk/preview/app-preview.apk
```

It has its own data (sign in to Rave again). Not the same as the Play app: push works only if
`google-services.json` has a client for `se.sensnology.rave.test` (else its Firebase step is
skipped and notifications are reported unavailable); passkeys work only on a server that
trusts the upload key (a debug build, signed with your local debug key, gets none unless that
key is listed too); the OAuth bounce scheme stays `se.sensnology.rave`, so Android asks which app
takes it (choose Rave test). Never upload it to Play.

Passkeys in the test build: servers do not trust the upload key by default (whoever has the
keystore could otherwise build an app that signs in with any Rave server's passkeys). On a
development server, add the build to `PASSKEY_ANDROID_APPS` and restart Rave:

```sh
keytool -list -v -keystore rave-upload.jks -alias upload | grep SHA256   # the upload key's fingerprint
PASSKEY_ANDROID_APPS=se.sensnology.rave.test:C0:A6:D6:19:D1:8D:75:6E:12:F0:BE:C7:DD:09:6A:E9:42:4B:BD:7F:F9:49:9A:A9:9B:0F:E4:CE:69:61:95:40
```

Check `https://<WEBAUTHN_RP_ID>/.well-known/assetlinks.json` lists both packages; Android caches
the file, so clear the test build's data (or wait) after changing it. A build of your own works
the same way with its package and signing certificate.

Personal developer accounts created after November 2023 need a closed test with 12 testers for
14 days before production.

## Firebase setup (owner, once)

1. Create a Firebase project of its own for the app (not one shared with another app: a token
   registered in one project must never be wakeable through another relay). No Google Analytics.
2. Add an Android app with package name `se.sensnology.rave`.
3. Download `google-services.json` into `android/app/` (ignored by git).
4. Project settings → Service accounts → generate a private key (JSON) for the relay that sends
   the FCM messages. It belongs on the relay host only.
5. Build again: the google-services plugin is applied only when the file exists.

## How it works

### Setup and server change

First start asks for the Rave address (https only; `http://` is refused). The app calls
`GET <origin>/api/health`: JSON with `status` means Rave, and its `native_push_relay` (if any) is
stored as the push relay. Anything else (an auth proxy's sign-in page, a redirect elsewhere) is
shown with HTTP code, content type and final URL, and the user may continue anyway. Only the
origin (scheme, host, port) is stored; Rave under a sub-path is not supported.

"Change server" (error screen, the top bar's menu on foreign pages, and the launcher shortcut on a
long-press of the icon) asks for confirmation, clears cookies, Web Storage, cache and history,
unregisters the page's service workers, deletes the FCM token and push keys, and restarts the
process; `RaveApplication` then deletes the whole WebView data directory before any WebView exists.

### WebView

JavaScript and DOM storage on; `allowFileAccess`/`allowContentAccess` off; mixed content never;
third-party cookies off; camera/microphone/geolocation requests denied; remote debugging only in
debug builds. `android:allowBackup="false"` and backup/data-extraction rules that exclude
everything. The network security config trusts system **and user-installed CAs** (private CAs of
self-hosters; lint's `AcceptsUserCertificates` is suppressed on purpose) and forbids cleartext.
SSL errors are never `proceed()`ed: the load is cancelled and an error screen names the reason.
WebAuthn is turned on (`WEB_AUTHENTICATION_SUPPORT_FOR_APP`) when the WebView supports it. At
start the WebView major version is checked (warning once per version below 120 or without
`WEB_MESSAGE_LISTENER`). The user agent gets ` RaveMail/<version>` appended.

### Network switches and the error screen

Walking out of Wi-Fi onto mobile data (with a VPN up or not) can fail a page load with
`ERR_NETWORK_CHANGED` or `ERR_NAME_NOT_RESOLVED` while the new network or its DNS settles, and the
WebView's network state may stay stale. `core/Reconnect.kt` decides (unit-tested), the activity acts:

- A main-frame load that fails with a network error (network changed, disconnected, name not
  resolved, `ERR_CONNECTION_*`, timeouts) is retried quietly after 1 s and 3 s before the error
  screen shows; other errors show at once. The WebView's own error page is hidden meanwhile.
- `NetworkWatcher` follows the default network (`registerDefaultNetworkCallback`, needs
  `ACCESS_NETWORK_STATE`). Another network, another transport under the VPN, validated now or other
  DNS servers: with the error screen showing, a new try after 1.5 s. Coming to the foreground with
  it showing: a new try after 0.5 s. Otherwise tries back off (2, 5, 10, 30, 60 s; ten in a row).
  `WebView.setNetworkAvailable` follows the default network.
- A try (and "Try again") first asks `/api/health` with the app's own `HttpURLConnection` bound to
  the current default network (its DNS too). Only when the server answers is the page loaded again
  behind the error screen, which goes away once the page has loaded. If the server answers but
  the WebView still fails twice, the WebView is recreated (as after a renderer crash) and loads
  the page again. "Try again" loads the page even when the probe failed.
- The error screen shows the error name, the network ("VPN over mobile data, validated, DNS …")
  and the probe's result in small text. Every step is logged: `adb logcat -s Rave`.

### Navigation guard

Origins are compared parsed (scheme, host, port). Same origin loads inside; `http(s)` elsewhere
opens in a Custom Tab; `mailto:` becomes the app's own compose; `tel:`/`sms:`/`geo:` go to other
apps; `intent:`, `android-app:`, `javascript:`, `file:`, `content:` and unknown schemes are refused.
New-window requests (target=_blank, links from the mail iframe, `window.open`) always leave the
app. Foreign main-frame pages load inside only around sign-in: before a `rav_session_*` cookie
exists, while a foreign page is already shown, or on a server redirect (an auth proxy whose
session ran out) unless the redirect came from Rave's own `/api/` (link proxy, OAuth). Google and
Microsoft sign-in pages always go to the Custom Tab (they refuse WebViews).

### Bridge (`RaveNative`)

`WebViewCompat.addWebMessageListener(webView, "RaveNative", setOf(origin), …)`; messages are JSON
strings and accepted only from the main frame of the configured origin.

| Page → app | |
|---|---|
| `{"type":"ready"}` | the page can take messages (flushes the queue; re-sent after each navigation) |
| `{"type":"push-enable"}` / `{"type":"push-disable"}` | turn native push on/off |
| `{"type":"push-registered","ok":bool,"error"?}` | the server stored (or refused) the registration |
| `{"type":"can-go-back","value":bool}` | the page has something to close on Back |
| `{"type":"back-result","handled":bool}` | answer to `back` |
| `{"type":"unread","count":n}` | the unread count changed while the page is open (icon badge, below) |

| App → page (reply proxy, queued until `ready`) | |
|---|---|
| `{"type":"push-registration","device_id","push_ref","p256dh","auth","name"}` | to POST to the server |
| `{"type":"compose","to","cc","bcc","subject","body","attachments":[{"name","type","data"}]}` | open a draft (never sent by the app; `data` is base64) |
| `{"type":"open","hash":"#/…"}` | show a view (notification tap while running) |
| `{"type":"back"}` | Back pressed; the page answers `back-result` |
| `{"type":"resume"}` | the activity resumed after at least 30 s paused (not queued): the page replaces its WebSocket and refetches mail |

| `{"type":"bridge-login","id","network","name","url","user_agent","fields","extract_js"}` | sign in to a chat network for a bridge's cookies step (below) |

| App → page, chat sign-in | |
|---|---|
| `{"type":"capabilities","bridge_login":bool}` | after each `ready`; older apps send nothing, so the page offers the in-app sign-in only after this |
| `{"type":"bridge-login-result","id","status","fields"?}` | `ok` (with `fields`, id → value as stored), `cancelled`, `busy`, `unsupported`, `error` |

App-internal (not part of the page contract): `{"type":"download-chunk",…}` is sent by a reader
script the app injects for `blob:` downloads.

### Chat sign-in in the app (bridge cookies step)

Some chat bridges sign in with a `cookies` step: a page to log in at, an optional user agent, the
fields to collect (cookies by name and domain, localStorage keys, request headers, request body
values) and an optional `extract_js`. In a browser the user has to copy them from the developer
tools; in the app, the web app's *Sign in in the app* sends `bridge-login` and
`BridgeLoginActivity` does it:

- The request is checked (`core/BridgeLogin.kt`): https URL with a plain host (≤ 2048 chars), at
  most 32 fields of 8 sources, bounded names, patterns and `extract_js` (32 KB). One at a time
  (`busy` otherwise).
- The page opens in a WebView in its own **WebView profile** (`bridge-login`, androidx.webkit
  `MULTI_PROFILE`): Rave's cookies and storage are in the default profile and are never read or
  cleared. Without profile support the app says `capabilities.bridge_login: false`. JavaScript, DOM
  storage and third-party cookies on (for that WebView), the step's user agent if it gives one;
  only https navigation (app links like `slack://` are refused), no file chooser, permissions denied.
- After each page load the step's `extract_js` (an expression for a promise, or a function
  returning one, resolving to field id → value) is started in the page; every second the app
  reads the wanted localStorage keys and the extract result (`evaluateJavascript`), the cookies
  through the profile's `CookieManager.getCookie` for the field's `cookie_domain` (HttpOnly
  included; else the sign-in host) and the current page below it, and request headers seen in
  `shouldInterceptRequest` (by `request_url_regex`, else the same site; `Cookie` is rebuilt from the
  cookie jar for that URL, `User-Agent` is the WebView's). `request_body` and `special` sources
  come only through `extract_js`.
- When every required field has a value that fits its pattern (after the same URL-decoding as
  the web app's `fieldValueFor`), or when the user taps **Done**, the values go back as
  `bridge-login-result`; the web app normalises them as for a paste and submits the step. Cancel
  or Back on the first page: `cancelled`.
- Afterwards the profile's cookies and Web Storage are deleted and then the profile itself
  (again at the next app start if it was still in use). Values are never logged or stored; the
  only log lines say which network started and how it ended.

Covered: Slack's `token` step (`d` cookie on slack.com plus the token from `extract_js`) and its
email sign-in's captcha step; Meta (Messenger/Facebook, Instagram), X and Google Messages cookies
by domain; LinkedIn's Cookie and X-LI-* headers. Google may refuse to sign in inside a WebView.

### Intents

`singleTask`; `VIEW`+`mailto:` (DEFAULT, BROWSABLE), `SENDTO`+`mailto:`, `SEND`/`SEND_MULTIPLE`
(`*/*`), `MAIN`+`CATEGORY_APP_EMAIL`, and the OAuth bounce scheme. The mailto URI (RFC 6068, `+`
literal) and the extras (`EXTRA_EMAIL/CC/BCC/SUBJECT/TEXT/HTML_TEXT/STREAM`) are merged into one
`compose` message (recipients never go into a URL); a share is marked `share: true`, so the web
app can offer to send it in a chat instead. Shared files are read at once; only `content:`
URIs from other apps (no `file:`, none of this app's own authorities), at most 10 files, 25 MB each,
50 MB in all (Rave's share-target limits); rejected files are counted in a toast. Intents arriving
before setup are kept and handled after it.

Android has no "default email app" role: the user picks Rave and **"Always"** the first time
a `mailto:` link is opened (the setup screen says so).

### OAuth bounce

The page starts OAuth with `?app=1`; the provider opens in a Custom Tab. Rave's callback, lacking
the WebView's nonce cookie there, redirects to
`se.sensnology.rave:/oauth-callback?code&state&path`. The app accepts only `path` values
`/api/calendar/google/callback` and `/api/fetch-accounts/oauth/microsoft/callback`, forwards only
`code`, `state`, `scope`, `error` (state plus code or error required; repeated parameters refused)
and loads `<origin><path>?…&from_app=1` in the WebView, where the cookie is (Rave never bounces a
callback carrying `from_app=1`, so there is no second bounce).

Anyone can send that deep link, so it is taken only for a sign-in the app started: when the app
opens an OAuth URL in the Custom Tab (one with a `state` and an https `redirect_uri` on one of the
two callback paths) it keeps that `state` (in its preferences, as the process may die meanwhile).
A bounce is loaded only while such a sign-in is pending (30 minutes at most), only with exactly its
`state`, and only once; then the pending sign-in is cleared. Every other bounce is ignored.

### Push

FCM (`firebase-messaging` only, auto-init off, no Analytics) through the Rave relay:

1. Page sends `push-enable` → the app re-reads `native_push_relay` from health (none: "server does
   not offer notifications"; no Play services or no `google-services.json`: said so in a toast).
2. `POST_NOTIFICATIONS` is asked for (API 33+) at that moment.
3. FCM token → `POST <relay>/v1/push/register {"v":1,"fcm_token"}` → `push_ref`.
4. The Web Push receiver keys: a P-256 key pair and a 16-byte auth secret, made once per server.
   Android Keystore cannot do ECDH below API 31, so the EC key is a software key whose PKCS#8 bytes
   (and the auth secret) are encrypted with an AES-256-GCM key that lives in Android Keystore.
5. `push-registration` with a stable app-generated `device_id` (UUID) goes to the page, which
   posts it to its server and answers `push-registered`.

Registering again (`core/PushPolicy.kt`; the server only learns a new ref through the page):

- after a token rotation or when the push keys no longer open (`onNewToken` while the app is
  closed sets a flag handled at the next `ready`; the app's own new token is recognised by its hash);
- when the last accepted registration is 30 days old (checked at each `ready`);
- with a **new FCM token** (`deleteToken` first) when the server no longer lists the device: on the
  first `ready` after an app start the app asks `GET /api/push/devices` with the WebView's cookies
  and `X-Native-Device`, and an answer without a `current` `app` device means it was dropped;
- with a new FCM token, once, when the relay (on register) or Rave (`push-registered` error)
  answers `invalid_ref` or `unknown_ref`.

Signing out (the page's `POST /api/auth/logout`, seen in `shouldInterceptRequest`, never
intercepted) and `push-disable` delete the FCM token and turn push off for the device.

`onMessageReceived`: data `{"t": kind, "d": base64url}` → RFC 8291 `aes128gcm` decryption (own
implementation, `core/WebPushCrypto.kt`, tested against the RFC 8291 appendix A vector, padding and
multi-record messages) → Rave's Web Push payload (`title, body, tag, hash, kind, start, location, unread`)
→ a notification on channel Mail or Calendar (`kind: "reminder"`; body worded like the service
worker's). A tap opens `MainActivity` directly with `PendingIntent.getActivity` (no trampoline) at
the payload's hash. Mail notifications are left to the page while the activity is resumed
(reminders and tests always show). Nothing in a message is trusted or shown before `d` decrypts
(the AES-GCM tags authenticate it); a message that does not decrypt is dropped, and `t` is unused.

### Unread count on the icon

Android has no badge API; launchers draw the icon badge from the app's notifications.
Launcher3 (Pixel, AOSP-based launchers) counts each notification as `max(1, number)` and skips group
summaries; launchers that show numbers (ColorOS/OxygenOS, One UI, MIUI) add up `number`. So all
mail shares **one** notification (tag `rave-mail`; a newer mail replaces the older, per-folder
notifications are gone) whose `setNumber` is the payload's `unread` (Rave's `/api/badge` count):
every launcher then shows that count, or a dot where it shows no numbers (the Pixel launcher; its
long-press menu shows the number). A summary numbered n with children numbered 0 would show the
number of children on Launcher3, hence not a group. Logic in `core/UnreadBadge.kt`.

A new count without new mail — a `badge` push (kind `badge`, `{unread}`; shows nothing), the page's
`unread` message, or a mail push while the app is in front — goes through `Notifier.applyUnread`:
0 removes the mail notifications (so the badge goes); another count renumbers the mail notification
showing (`Notification.Builder.recoverBuilder` + `setOnlyAlertOnce`, no sound or heads-up). With no
mail notification showing nothing is created: Android cannot badge without one, so after the
notification is tapped or swiped away the icon has no count until the next mail.

ColorOS/OxygenOS (`Build.MANUFACTURER` OnePlus, OPPO, realme) show no icon badge until the user
ticks **App icon badges** in the app's notification settings (App info → Notifications: Lock
screen / Banner / App icon badges); apps cannot set it. The first time notifications are turned on
(the server accepted the registration) on such a phone, the app says so once with a button to
`Settings.ACTION_APP_NOTIFICATION_SETTINGS` (`Prefs.badgeTipShown`).

### Files and downloads

`onShowFileChooser` → the system picker (single or multiple); the callback always gets an answer
(null on cancel). For inputs that take pictures or videos (`accept` with `image/…`/`video/…`, or
none) the chooser also offers the camera (`ACTION_IMAGE_CAPTURE`/`ACTION_VIDEO_CAPTURE` as
`EXTRA_INITIAL_INTENTS`); with `capture` set the camera opens at once (for `audio/…` a sound
recorder app, if there is one, else the picker). The camera writes to `cache/capture/` through the
FileProvider (`<package>.files`, files swept after a day). No `CAMERA` permission is declared, so
the capture intents need none; the WebView's own camera and microphone requests stay denied. Downloads happen in the app with the WebView's cookies and the app's network
security config (user CAs work, unlike the system DownloadManager) into `MediaStore.Downloads`
(API 29+) or the public Downloads folder (API 26–28, asking for `WRITE_EXTERNAL_STORAGE`); a
notification opens the file. `blob:` URLs are read by an injected script and sent back in base64
chunks over the bridge; a document-start script remembers `<a download>` names of blob links and
delays `URL.revokeObjectURL` by 60 s so the reader can still fetch them. `data:` URLs are decoded
in the app.

### Layout and Back

Edge-to-edge; system bar, display cutout and IME insets are applied as padding, so the compose
editor stays above the keyboard. Predictive back (`enableOnBackInvokedCallback`): an
`OnBackPressedCallback` is enabled while the page reports `can-go-back` (then `back` →
`back-result`, 600 ms timeout) or the WebView has history; otherwise the system handles Back.

## Data safety notes (Play Console)

- Collected: **device or other IDs** (FCM registration token, app-generated device id) for app
  functionality (push), not shared, not used for ads or analytics. The token goes to Google (FCM)
  and to the relay only in sealed form (`push_ref`); the relay stores nothing.
- Email content, contacts, files: processed on the user's **own Rave server**, which the user
  configures; the developer receives nothing. Push payloads are end-to-end encrypted (RFC 8291)
  between the user's server and the device; Google and the relay see only that a wake-up happened.
- No analytics, no ads, no crash reporting SDKs. Data in transit is encrypted (https only).
- Users can delete data: "Change server" wipes everything locally; server data is managed in Rave.
- Privacy policy URL: Rave's `privacy.html` (must mention the relay and FCM).

## Known limits / not yet verified on a device

- Printing (`window.open("")` + `print()`) does nothing in the WebView.
- A token rotation while the app is closed is passed to the server only at the next app start.
- Several servers per install: not in v1 (switching = full reset).
- Rave under a sub-path (`BASE_PATH`) is not supported.

## Publishing to Google Play

`scripts/play-upload.py` uploads a signed bundle with the Android Publisher API (standard library
plus `openssl`). The service account needs release permissions for the app in Play Console.

```sh
set -a; . /path/to/signing.env; set +a          # RAVE_SIGNING_* (the upload key)
./gradlew bundleRelease -PreleaseVersion=0.2.0
scripts/play-upload.py --key /path/to/play-service-account.json \
    --aab app/build/outputs/bundle/release/app-release.aab --track internal \
    --notes "sv-SE=…;en-GB=…"
```

`--check` only verifies access. While the app is still a draft in Play Console, releases must be
uploaded with `--status draft`.
