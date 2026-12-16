# Files

Off unless the administrator turns it on (`FILES_ENABLED`, see
[configuration](configuration.md)); then *Files* is in the side rail, and can be one of the tabs
at the bottom on phones (Settings → Mobile). Its sidebar has *My files* (a tree of your folders),
*Recent* and *Trash*, then *Mail attachments*, *Chat files* when chat is set up, and
*Immich* when you have connected an [Immich](#immich) server.


<p align="center">
  <img src="screenshots/files-desktop.webp" alt="Files on the desktop in the dark theme: the folder tree with Mail attachments and Chat files below it, and recent files as a grid of thumbnails of pictures, a PSD, PDFs and Word and Excel pages" width="73%">
  <img src="screenshots/files-phone.webp" alt="Files on a phone in the dark theme: recent files as a grid of thumbnails, a Photoshop poster, a scanned letter, a photographed receipt and Word and Excel pages" width="22%">
</p>

## Working with files

- **Upload** with the Upload button (files, or a whole folder), by dragging files and folders
  from your computer onto the list, onto a folder in the list or in the tree, or by pasting
  files. One file goes up at a time; the upload tray shows each one's progress, can cancel or
  retry it, and says why one failed (quota, too large, a name that cannot be used). When names
  are taken it asks once per upload: keep both (a number is added), a new version of the file
  that is there, or skip them.
- **The list**: folders first, sorted by name, change date, size or type; a click on a name
  opens a folder or previews a file (images, PDFs, text; office files when the server converts
  them, `OFFICE_CONVERTER_URL` or `OFFICE_CLI_URL`); other files download. Select rows with their box, Ctrl/⌘ or
  Shift to download, move (a folder picker), tag or delete several at once; the ⋯ of a row has
  rename and move too. On a desktop, drag a row (or the selected rows, when you drag one of
  them) onto a folder in the list, a folder in the tree, *My files* or a folder of the path
  above the list to move it there. A right-click on a row (or Shift+F10) opens its ⋯ actions
  at the pointer, or those of the selection when the row is one of several selected. Delete puts things in the trash (Undo in the toast); the trash restores
  them, or deletes some or all forever after asking. *Details* (the ⓘ) shows a file's dates,
  where it is, its tags, the mail it came from (a link to the message) and its versions.
- **List or grid**: the *List* / *Grid* switch in the header shows a place as tiles, folders
  first, pictures with a thumbnail (made by the server on first view) and other files with their
  type's icon. Selecting, the arrow keys, Enter, Delete, the menus and dragging work as in the
  list. The browser remembers the choice; the list is the default. *Mail attachments* and *Chat
  files* have the switch too, each remembered on its own: their tiles stay under the message's
  or the chat's heading (or run on in *One list*), a tile opens the preview and its ⋯ is the
  row's menu.
- **Thumbnails** (the grid, and the rows and tiles of *Mail attachments*): pictures, HEIC photos
  and the first page of PDFs everywhere. Office documents
  (Word, Excel, PowerPoint, OpenDocument, RTF: what the preview converts) show their first page
  when an office converter is configured (`OFFICE_CLI_URL` or `OFFICE_CONVERTER_URL`): the
  document goes to PDF through the preview's converter and cache (a document already previewed
  is not converted again, nor is one previewed after its thumbnail was made), at most one per
  user and two at a time. Videos (MP4, QuickTime, WebM, Matroska) show a frame about a tenth in
  when ffmpeg is installed (the all-in-one image has it; the plain image does not, and videos
  then keep their icon). ffmpeg runs as a separate process under the OCR worker's limits, reads
  only the file it is given (no network, no playlists), and is never part of the server. The
  tile shows the icon until the thumbnail is ready; a file the converter or ffmpeg cannot read,
  or that fails twice, keeps it. While the converter is busy the server answers
  `503 PREVIEW_BUSY` with `Retry-After` instead of "no thumbnail", and the tile asks again.
- **Photoshop files (PSD/PSB)**: shown in the grid and the preview as the composite image
  Photoshop stores (no browser shows PSD), converted to JPEG by the OCR's worker process with its
  limits, the layers left out first. A file saved without *Maximize compatibility* has no
  composite and keeps its icon; *Edit* opens it in PhotoCraft.
- **JPEG 2000 files (JP2, J2K)**: shown in the grid and the preview as JPEG (browsers no longer
  show JPEG 2000), converted by the OCR's worker process with its limits, in every build.
- **Pictures**: the preview zooms and turns the view as for attachments, and *Quick edit*
  rotates, flips, resizes or crops a JPEG, PNG, WebP, TIFF or GIF on the server (EXIF
  orientation applied first, up to 50 megapixels), shown first, with Undo for each step. Save
  makes a new version of the same format (JPEG at quality 90; the earlier one stays in the
  versions); a GIF is saved as a PNG beside it. Heavier editing is PhotoCraft's (*Edit*).
- **Drawing on a picture** ([#121](https://github.com/henrikekblad/rave/issues/121)): *Draw* in
  Quick edit marks a photo before it is saved or sent on: a pen, arrows, circles, rectangles,
  short text, and *Blur* boxes that pixelate what is under them (a name, an address, a number
  plate). Six colours (red first) and three line sizes; each mark is undone and redone (Ctrl/⌘+Z,
  Ctrl/⌘+Shift+Z or Ctrl+Y), and *Draw* right after a drawing reopens its marks until Save. It
  works with a mouse, a pen or a finger. On Save the browser draws the marks on a transparent
  layer the size of the picture, which the server lays over it; a blur box is done by the server
  on the picture's own pixels (blocks of 1/64 of the long side, each the average of what was
  under it), so the hidden detail is not in the saved file.
  The rest is as for the other quick edits: the file is written anew (EXIF orientation applied,
  the other metadata such as GPS left out), a new version in Files, a copy for a mail
  attachment. A 16-bit or grey picture that is drawn on is saved as 8-bit colour.
- **iPhone photos (HEIC/HEIF)**: browsers other than Safari cannot show them, so the server
  converts them to JPEG for the preview (at most 4096 px on the long side) and for the grid
  view's thumbnails, here and for mail attachments. The conversion runs in the OCR's worker
  process with its limits (see [attachment search](search.md#heic-photos)), in the
  published image and the release tarballs. Quick edit does not take them; *Download* gives the
  original.
- **Drag out to your computer** ([#123](https://github.com/henrikekblad/rave/issues/123)): on a
  desktop, drag a file (a row or tile of Files, *Mail attachments* or *Chat files*, an
  attachment chip of a message, a file card in a chat) out of the browser onto the desktop, a
  file manager or another app to save it there. One file per drag: the one dragged, even with
  several selected; folders are not dragged out. The same drag still moves things within Files.
  It works in Chromium browsers (Chrome, Edge, Brave, Opera); Firefox and Safari do not support
  it (nothing happens). It works on Windows and macOS. On Linux it depends on the file manager
  taking Chrome's drop (XDS): GNOME Files 43 and later and Wayland sessions do not, so there
  use *Download*, or [mount Files](#mount-on-your-computer-webdav) and drag from that folder.
- **Phones**: a tap opens the preview, the ⋯ opens the actions in a sheet (including Select),
  the places are in the ☰ drawer, and Upload is the round button.

- **My files**: folders and files of your own, uploaded one by one or as whole folder trees (the
  folders come along), renamed and moved freely. Names are unique per folder whatever their
  case, and names other systems cannot store (`CON`, `a:b`, a trailing dot) or that show as
  something else (invisible and text-direction characters) are refused. Folders go 128 levels
  deep at most.
- **Versions**: every save is kept for a day, then one a day for 30 days, then the last 20;
  pinned versions stay. An older version can be downloaded or made current again (as a new
  version, so nothing is lost). A save based on an older version than the current one (another
  device saved in between) is kept as a *conflict* version beside it and never overwrites it;
  conflict versions are never pruned.
- **Trash**: deleted files and folders (with what is in them) stay 30 days and can be restored
  where they were, or emptied at once. Deleting a folder for good leaves what was deleted from
  it before: that keeps its own entry in the trash.
- **Tags**: the same tags as mail, one list for both. *Save to Files* from a mail attachment
  (the folder button beside each attachment of a message, in its preview, and in *Mail
  attachments*) copies the message's tags and keeps a link back to the message; the default
  folder is *Saved from mail* (*Saved from chat* for a file from *Chat files*). *Attach from Files* (the folder button in the composer) attaches
  files from My files to the message.
- **Pictures in a message and in chat**: right-click a picture in a mail's text (a long press
  on a phone, or Shift+F10 / the menu key on a picture that has the focus) for *Save to Files…*,
  *Save as…*, *Copy image* and *Open in preview*. An inline picture is saved as the attachment it
  is; a remote one (shown once the message's images are allowed) is fetched again through the
  server's image proxy, with its limits (public addresses only, pictures up to 10 MB), and only
  for the user it was shown to; a picture written into the mail (`data:`) is saved from its bytes
  (not SVG). A remote picture loaded straight from the sender (the image proxy off) keeps the
  browser's own menu. In chat, the ⋯ menu (a right-click or Shift+F10 on a picture, a long press
  on a phone) of a picture or file has *Save to Files…*, *Save as…* and, for pictures, *Copy
  image*; an opened picture has *Save to Files* beside *Download*. *Copy image* needs https.
- **Search** (the field above the list; operators show as chips) in the mail syntax: `tag:`, `-tag:`, `type:docs|sheets|slides|pdf|images|other`,
  `name:`, `content:`, `in:Projects/Specs` (or `in:trash`), `larger:10M`, `smaller:500k`, `before:` and
  `after:` dates as in mail search, and words in the name or inside the file: the text of PDFs,
  Word, Excel, PowerPoint, OpenDocument, RTF and text files, and of scans and photos with the
  built-in OCR, read as for [attachments](search.md#files). Name matches come first,
  then text matches with the words around the match marked; `content:` searches the text only,
  `name:` the name only. Files you already had are read in the background after the upgrade
  (Settings → Status shows how many wait, and then how many have text that search finds).
- **Mail attachments** as a place of their own: every attachment of the mail Rave has cached,
  newest first, by message (a row that opens) or as one list, filtered by type, sender, date and
  connected account, with the message's tags shown as inherited, *Show message* and *Save to
  Files*;
  invitations, contact cards, signatures and delivery reports are left out. Nothing is copied:
  they follow the mail. Pictures (HEIC photos too) and PDFs show a thumbnail in place of their
  icon, made by the server from the attachment on first view as the grid's are and kept for
  that message; an attachment it cannot read keeps its icon, and an encrypted message's
  attachments (decrypted in your browser) never get one.
- **Chat files** (when chat is set up): the pictures, documents, videos and audio files posted in
  your chats, of every network and both accounts, older history and encrypted chats included,
  newest first. By chat, the chat's first three files show at once with *Show N more* (on a
  phone a chat folds to its newest file's name and how many more), or as one list that names
  each file's chat. Pictures, and videos whose sender attached a thumbnail, show it in place of
  their icon (never fetched from the original). Filter by type, sender, chat, network and date, or with the search above the
  list (`type:`, `from:`, `in:` with a chat's name, `larger:`/`smaller:`, dates and words in the
  name). Each file can be previewed (office files through the converter, as mail attachments),
  downloaded, saved to My files (*Saved from chat* unless you pick a folder; the file keeps a
  link back to its message, under *Details*) or followed to its message with *Show in chat*.
  Stickers and voice messages are left out, and so is what you removed from your history (a
  message, or a conversation's history, [chat](chat.md)) or what was deleted in the chat.
  Nothing is copied: the files come from the chat when opened. They are found through the chat
  search index, so a chat's files show once its history has been read.
- **Storage**: the same bytes are stored once per user (a file saved twice, or a version that
  goes back to earlier content, takes no more room). A quota per user (5 GB by default) counts
  versions and the trash. Uploads stream to disk, so large files need no memory. Downloads are
  always served as files to save, never shown as a page from Rave's address.
- Files are part of a user's export (with a manifest of paths, tags and versions) and are
  removed when the user is deleted. Where the server keeps them: [below](#where-the-files-are-kept).
- **Import from Google Drive** (*Import* in the sidebar, or *Google Drive* on a Google account's
  card in Settings → Accounts). Everything lands in one new folder, *Google Drive (imported
  YYYY-MM-DD)*, with Drive's folder tree, so nothing mixes with what is here until you move it.
  - **With the Google account** (when the server has Google sign-in set up and the account is
    connected with its calendar): Rave asks Google once for read-only access to Drive (*Approve
    access at Google*) and brings My Drive in the background, with progress on the card, Stop
    and Resume (also after a restart). Google Docs, Sheets, Slides and Drawings become docx,
    xlsx, pptx and png; Google exports at most 10 MB, larger ones are skipped and listed. A file
    Google keeps in several folders lands in the first. Shortcuts, forms, sites and maps are
    skipped and listed; files over the upload limit (`FILES_MAX_UPLOAD_MB`) too. *Shared with
    me* comes only when ticked, into a folder of its own; shared drives are not imported.
    Comments, suggestions, version history and sharing are not imported. Modification times are
    kept. When Google limits the requests the import waits (a minute and longer, or what Google
    says) and goes on by itself. *Import again* brings only what is new or changed at Google
    since: a changed file becomes a new version of its file here only when you have not changed
    that one here (otherwise it is skipped with a note), and nothing else is downloaded again.
  - **With a Google Takeout archive** (no Google sign-in): export Drive at takeout.google.com as
    .zip, with a file size up to the upload limit, and upload each part under *Google Takeout
    archive*. Parts uploaded the same day go into the same folder, and a file one archive
    brought is not brought again by another. Archives are checked before anything is unpacked
    (entries, sizes and how much they unpack to, against zip bombs), paths that would leave the
    folder are refused and listed, and names go through the same rules as uploads. The archive
    is removed once it is imported. Archives do not count against the quota, so the one of a
    stopped or failed import is kept for *Resume* only for 7 days, and only until the next
    archive is uploaded; after that, upload it again (what it brought stays, and only what is
    missing comes).
  - When it is done, a summary stays: files imported, how much, and what was not imported and
    why. One import runs at a time.

## Immich

[Immich](https://immich.app) is a self-hosted photo library. Connect your own Immich server
and its photos appear in Files under *From elsewhere → Immich*. Nothing is copied: Rave reads
the timeline, albums, thumbnails and originals from Immich when you look at them, with your
API key, which stays on the Rave server (the browser never gets it).

- **Connect** in Settings → Accounts → *Connect Immich*: the server's address (with or without
  `/api`) and an API key made in Immich under *Account settings → API keys*. Give the key only
  the permissions Rave uses:

  | Permission | Needed for |
  |---|---|
  | `asset.read` | the timeline and search (required) |
  | `asset.view` | thumbnails and previews (required) |
  | `asset.download` | download, *Save to Files*, attaching to mail, quick edits |
  | `album.read` | albums |

  Without `asset.download` the place is browse-only; without `album.read` there is no Albums
  tab. A key with Immich's *all* works, and the account card suggests a narrower one. Rave
  checks the key when you connect (Immich's `GET /api/api-keys/me`, which tells a key its
  own permissions) and stores the address and key encrypted. *Disconnect* forgets both;
  nothing changes in Immich. One Immich server per user. Settings asks Immich again whether the
  key still works each time you open it, and the card says so when Immich no longer accepts
  the key, the address is no longer allowed on this server, or the stored connection can no
  longer be read (after a move of the data directory): *Change key* connects again.
- **Browse**: *Timeline* (newest first) and *Albums* (yours and those shared with you), photos
  or videos only, as tiles with Immich's own thumbnails. The Files search box searches Immich:
  with Immich's smart search when the server has it ("beach at sunset"), else by file name.
- **Preview** shows the original of JPEG, PNG, WebP, GIF and TIFF pictures and of videos, and
  Immich's JPEG preview of the rest (HEIC, RAW), so every photo can be seen in any browser.
- **Actions** (the tile's ⋯ menu, and in the preview): download, *Save to Files* (a copy in
  *Saved from Immich*, or a folder you choose; the size Immich gives is checked against the
  upload limit and your quota first, then the original streams into Files, two at a time per
  user), *Send by mail* (a new message with the
  original attached) and *Attach to the open draft*. In the mail composer, *Attach from
  Files* has an *Immich* tab to pick photos (with search). Photos over the attachment limit
  (25 MB) cannot be attached. The editor's *Insert image → From Immich* puts photos in the
  message body instead, as Immich's preview (about 1440 px, any size of original); see
  [inline images](mail.md#reading-and-writing). In chat, **+ → From Immich** sends photos the
  same way, as Immich's preview; videos are not offered there yet (see
  [Chat](chat.md#what-you-can-do)).
- **Quick edit** (turn, flip, crop, resize, in the preview) saves the edited picture **as a
  copy in Files** (pictures up to 256 MB). The photo in Immich is never changed: Rave only reads from Immich. Saving
  back would need a key that may upload and change photos, and is left for later.

The server must be reachable from the Rave server: public servers over https, servers on your
network only when the administrator lists them in `IMMICH_ALLOWED_PRIVATE_HOSTS` (see
[configuration](configuration.md)). Thumbnails are fetched a few at a time per user, and the
browser keeps them for a day. Immich is part of Files, so it is off without `FILES_ENABLED`, and
never in the demo. Tested with Immich 3.4; Immich 2.0 or later is needed.

## Sharing

*Share…* in the ⋯ of a file or folder of My files (or its right-click menu) shares it with other
users of this server, makes public links to it, or both, as the administrator allows
(`FILES_SHARING`, `FILES_PUBLIC_LINKS`, see [configuration](configuration.md)). Sharing with
people on the server is on with Files; public links are off until an administrator turns them
on (`FILES_PUBLIC_LINKS=true`), and the Share dialog says so.
*Shared by me* in the sidebar lists every link and share in one place, with what each did
(downloads, last opened), to copy or remove.

- **With people on this server** (read-only): type their address. They find it under
  *Shared with me*, can open folders inside it and download its files, but not change, rename
  or delete anything. Only users who have signed in to this Rave can be chosen (not someone
  on another mail server, nor a disabled user); such an address gets the same answer as one
  nobody uses, and after ten of them in ten minutes you wait a few minutes before the next. What they see follows your copy: renames,
  new versions and moves inside the folder show at once; put in the trash or moved out of a
  shared folder, it is gone for them (restored, it is back). It counts against your quota,
  not theirs. You stop sharing with the ✕ beside their name; they can take it off their own
  list. Writing together in a shared folder is not there yet.
- **Public links**: anyone with the link can see the file (or the folder's files) and download
  it at `https://<your Rave>/s/<token>`, without an account. Choose when it expires (1, 7, 30,
  90 or 365 days, or never when the server allows it; 7 by default), optionally a password (8
  characters or more) and a download limit. The link is copied as it is made; the dialog lists the item's links to copy
  again or remove. The page shows the name, who shared it and until when; pictures (PNG, JPEG,
  GIF, WebP) are shown, everything else is a download, and a folder's files are listed with
  its subfolders. With a download limit, previews are off and each download counts; with a
  password, nothing (not even the name) is shown before it is given, and every ten wrong ones in
  a row lock the link: the first time for 15 minutes, then for an hour each time, until the
  right one is given. An expired, removed, used-up or trashed link and one that never existed
  look the same to a visitor. How this is kept safe: [privacy and
  security](privacy-security.md#public-links-to-files).
- **In mail**: *Attach from Files* in the composer has *Insert links*: the picked files get
  public links (7 days) and lines with their names, sizes and links are added at the end of the
  message, with the date they work until. Files too large to attach can be picked for this.
- Deleting a user removes their links and shares, and what was shared with them.

## Mount on your computer (WebDAV)

*My files* can be opened as a drive on a computer or phone, over WebDAV, at

```
https://mail.example.com/dav/files/
```

(with `BASE_PATH`, under it: `https://example.com/webmail/dav/files/`). Off unless Files is on,
and never in the demo.

**Sign in with an app password, not your account password.** In Settings → Security →
*Files on your computer*, create an app password for each device (name it after the device).
Creating one asks for your password again (and your second step, if you have one), as changes to
how you sign in do; you are not asked again for ten minutes. The page shows the address and your user name (your Rave login); the password is shown once.
Your account password never works for WebDAV, so two-step verification is not bypassed; the
app passwords are listed with when they were last used, and revoking one cuts that device off
at once. An app password not used for 90 days stops working and is shown as *expired*: create a
new one for that device (the administrator sets the limit with `FILES_WEBDAV_IDLE_DAYS`, 0 for
never). Changing your password in Rave revokes them all (an administrator disabling the user or
resetting their password does too). Twenty wrong passwords from one address within ten minutes
and further attempts from it are refused for a while (429).

What a drive does with your files:

- **Saving a file makes a new version**, as saving in the web app does; the history is under
  *Versions* in Files. A client that saves by writing a temporary file and moving it over the
  original (Word, LibreOffice, many editors) also adds a version of the original, which keeps
  its versions, tags and links. A save based on an older version than the current one (sent with
  `If-Match`, rclone and some sync tools do) is kept as a *conflict* version and refused, as in
  the web app. An empty file a client makes just before writing it (Explorer, Finder) does not
  stay in the history.
- **Deleting moves to the trash**, with what is inside a folder. Moving a folder over another
  one puts the replaced one in the trash. The exception is the scratch files apps write next to
  your documents (see below).
- **Scratch files** keep no versions and skip the trash, so they do not fill either: macOS's
  `.DS_Store` and `._name`, Windows' `Thumbs.db` and `desktop.ini`, Office's `~$name` owner
  files, LibreOffice's `.~lock.name#` and editors' `*.swp`. Saving one replaces it, and deleting
  one deletes it for good. A `*.tmp` file is deleted for good only when it was made over WebDAV
  in the last ten minutes and has one version; an older one, or one with versions (Word renames
  the original document to `~WRLnnnn.tmp` before it deletes it), goes to the trash. Files with
  these names that were uploaded or edited in the web app are treated like any other file. They
  are not refused: Finder fails a whole copy when it cannot write `._name`.
- The quota, the largest file (`FILES_MAX_UPLOAD_MB`) and the name rules are the web app's: a
  name with `\ : * ? " < > |`, a trailing dot or space, or a Windows device name (`CON`, `nul.txt`)
  is refused, and names are unique whatever their case. The client shows *disk full* (507) at the
  quota.
- Copies share the bytes of the original, so they take no quota.
- Locks are honoured (Office and Finder lock what they open) but kept in memory: a restart of
  Rave forgets them and clients lock again. Extra properties a client sets (Windows' file times)
  are accepted but not stored; files show Rave's modification time.
- The trash and older versions are not shown over WebDAV; use the web app for them.

### macOS

Finder → *Go* → *Connect to Server* (⌘K), enter `https://mail.example.com/dav/files/`, then
your user name and the app password (*Remember this password in my keychain*). Finder writes
`._name` and `.DS_Store` files for its own metadata; they are stored without versions and
deleted for good (see *Scratch files* above). To stop it
on network drives: `defaults write com.apple.desktopservices DSDontWriteNetworkStores -bool true`.

### Windows

File Explorer → *This PC* → *Map network drive* → *Connect to a Web site that you can use to
store your documents and pictures*, or map `https://mail.example.com/dav/files/` as a drive
letter, then the user name and app password. It needs the *WebClient* service (started by
itself on most installs) and https: Windows sends passwords only over https. By default
Windows refuses files over 50 MB on a WebDAV drive; raise
`HKLM\SYSTEM\CurrentControlSet\Services\WebClient\Parameters\FileSizeLimitInBytes` (up to
`4294967295`) and restart WebClient. Tools such as [rclone](#rclone) or WinSCP have neither
limit.

### Linux

- **GNOME Files**: *Other Locations* (or *Network*) → *Connect to Server*: `davs://mail.example.com/dav/files/`
  (not `https://`). GNOME needs its WebDAV backend: on Arch the `gvfs-dnssd` package, on Debian
  and Ubuntu `gvfs-backends`, on Fedora `gvfs-fuse`/`gvfs` (installed by default); without it the
  address turns red and `davs://` is not in the list of protocols.
  (or `gio mount davs://alice%40example.com@mail.example.com/dav/files/`).
- **KDE Dolphin**: `webdavs://mail.example.com/dav/files/` in the location bar.
- **davfs2**, a mount for every program:

  ```sh
  sudo mount -t davfs https://mail.example.com/dav/files/ /mnt/rave
  ```

  or in `/etc/fstab` with the password in `/etc/davfs2/secrets`
  (`https://mail.example.com/dav/files/ alice@example.com rave_...`). davfs2 caches files
  locally and uploads them when closed.

### rclone

```sh
rclone config create rave webdav url=https://mail.example.com/dav/files/ vendor=other \
  user=alice@example.com pass=$(rclone obscure 'rave_...')
rclone sync ~/Documents/Projects rave:Projects
rclone mount rave: ~/Rave --vfs-cache-mode writes
```

### Phones

- **Android**: a file manager with WebDAV, such as Material Files, Solid Explorer or
  CX File Explorer: add a WebDAV server with the address (https), user name and app password.
- **iPhone and iPad**: the Files app speaks SMB, not WebDAV; use an app with WebDAV (Documents,
  FE File Explorer, or the Files provider of such an app) with the same details.

## Where the files are kept

Each user's files are kept on the server as content-addressed blobs (`blobs/<ab>/<sha256>`,
each content once per user), with `thumbs/` (thumbnails, made again when missing), `tmp/`
(uploads still arriving) and `import/` (Google Takeout archives waiting to be unpacked) beside
them. By default that is `DATA_DIR/<user>/files/`. With **`FILES_DIR`** set, it is
`FILES_DIR/<user>/` instead, e.g. a NAS share, so the part that grows can live on bigger, slower
disks while the databases and search indexes stay in `DATA_DIR` (on an SSD). What moves and what
stays:

| | Without `FILES_DIR` | With `FILES_DIR` |
|---|---|---|
| The files' contents (blobs), thumbnails, unfinished uploads, Takeout archives | `DATA_DIR/<user>/files/` | `FILES_DIR/<user>/` |
| Names, folders, versions, tags, the trash (rows in the user's database), the Files search index | `DATA_DIR/<user>/` | `DATA_DIR/<user>/` (unchanged) |

The rows stay in the user's database because they change in the same transactions as the rest
of it (tags shared with mail, the quota), and a database on a network share is slow and can
break under SQLite's locking; the blobs are plain files written once, which any share holds
well. An upload is written to `tmp/` inside the same directory as the blobs and renamed into
place, so `FILES_DIR` can be on another file system than `DATA_DIR`. The quota is the same
either way.

- **At start** Rave checks that `FILES_DIR` is an absolute path, not `DATA_DIR` or inside it,
  and not inside the web app's files (`STATIC_DIR`), and that it can write there; otherwise it
  does not start, with the reason in the log. The path is checked with Files off too (deleting a
  user removes their files there). Rave never makes `FILES_DIR` itself: when it is not there
  (the share is not mounted), Rave starts and Files is refused until it is, so uploads never land
  on the disk below an empty mount point.
- **Which `DATA_DIR` it belongs to**: the user folders in `FILES_DIR` are named the same in every
  Rave, so on first use Rave writes one random id twice, as `.rave-files` in `FILES_DIR` and as
  `files-dir.id` in `DATA_DIR`, and uses `FILES_DIR` only while the two match. A `FILES_DIR`
  that belongs to another `DATA_DIR` (a reinstall or test instance pointed at the old share, a
  `DATA_DIR` restored from before `FILES_DIR` was set), a `FILES_DIR` without `.rave-files` (an
  empty mount point) while `DATA_DIR` has its id, and `FILES_DIR` unset while `DATA_DIR` has its
  id all refuse Files for everyone, with the reason in the log, and touch nothing there. Restore
  the matching `DATA_DIR` or mount the right share; to start an empty `FILES_DIR` on purpose,
  remove `files-dir.id` (the files in the old one are then not used). Keep both files in backups
  (they are inside the folders that are backed up anyway).
- **Leftovers**: the hourly clean-up removes blobs that no row lists (left by a crash between
  storing and recording an upload). It does nothing, and logs an error, when the database lists
  no file at all while the store has blobs, or when more than 20 would go: that means the
  database is not the one for these files (an older backup), and the files stay.
- **When a user's files are not where they should be**, Files is refused for that user (*Your
  files are not available right now*, `503 FILES_STORAGE_UNAVAILABLE`) rather than shown empty
  or without its contents, and nothing is written to the wrong place; the log says which
  directory and what to do. That is the case when `FILES_DIR` is set but files are still in
  `DATA_DIR/<user>/files/` (set later and not moved yet), or when the database lists files and
  `FILES_DIR/<user>/` has none (the share is not mounted). Nothing is deleted either way. Mail
  and everything else keep working.
- **Backups**: back up `FILES_DIR` together with `DATA_DIR` (a backup of `DATA_DIR` alone no
  longer has the files). The user export (Administration → Users) and deleting a user include
  `FILES_DIR`; the export's layout is the same either way (`rave-data/files/`).

**Moving existing files** to `FILES_DIR`: stop Rave, set `FILES_DIR`, run

```sh
rav-email-server files-move
```

with the same settings as the server (`DATA_DIR`, `FILES_DIR`), then start Rave. It refuses while
Rave runs on that `DATA_DIR`, from any container or host: the server holds a lock on
`DATA_DIR/rave.lock` while it runs, and `files-move` needs it too. `FILES_DIR` must exist (it
is not made). For every user it moves `DATA_DIR/<user>/files` to `FILES_DIR/<user>`: one
rename on the same file system, otherwise a copy (each file synced, its size checked and each
blob's content checked against its name) that is renamed into place before the old copy is
removed, so an interrupted move leaves the old files whole and can simply be run again. When
`FILES_DIR/<user>` has files already (a run that stopped while removing the old copy), the two
are merged: a blob on both sides is the same file (checked), what is missing is copied, then
the old copy is removed; a file that differs stops it with both kept. Links and other special
files stop it too, rather than being left behind. By hand it is the same: with Rave stopped,
`mv DATA_DIR/<user>/files FILES_DIR/<user>` for each user. The
[all-in-one image](../deploy/aio/README.md#files) does this by itself at the start after a
share is mapped to `/data/files`.

**Another `FILES_DIR`**: stop Rave, copy everything including `.rave-files` (`cp -a old/. new/`
or `rsync -a old/ new/`), point `FILES_DIR` at the copy and start Rave; remove the old folder
once all is well (on the LXC, `rave-admin files-dir <new>` refuses with these steps until the
copy is there). **To go back** to `DATA_DIR`, stop Rave, move each `FILES_DIR/<user>` to
`DATA_DIR/<user>/files`, unset `FILES_DIR`, remove `DATA_DIR/files-dir.id` and start it.

## Editing (beta)

When the administrator has set up the editors (`OFFICE_EDITOR_URL`, the
[rave-office](../deploy/office/README.md) image, on an address of its own such as
`office.example.com`: [setting up the address](../deploy/office/README.md#the-editors-address);
the address of its own keeps the editors and the documents they open walled off from your Rave
session, see [why](../deploy/stack/README.md#document-editors-beta)),
*Edit* is in the ⋯ of a file and in its preview:
Word and OpenDocument text (`.docx`, `.docm`, `.dotx`, `.dotm`, `.doc`, `.dot`, `.odt`, `.ott`,
`.fodt`, `.rtf`) in WordCraft, spreadsheets (`.xlsx`, `.xlsm`, `.xltx`, `.xltm`, `.xls`, `.xlt`,
`.xlsb`, `.ods`, `.slk`, `.csv`, `.tsv`) in GridCraft, PowerPoint (`.pptx`, `.potx`, `.ppsx`,
`.ppt`, `.pot`, `.pps`) in DeckCraft, PDF in PdfCraft, all from
[ArtCraft](https://github.com/storytold), and pictures in PhotoCraft: Photoshop (`.psd`,
`.psb`), PNG, JPEG, WebP, GIF, HEIC, TIFF, OpenEXR, camera raw files, GIMP, Krita, Paint.NET,
OpenRaster and the other formats it reads ([the full list](../deploy/office/README.md#formats)). The editors are labelled **beta**, picture
editing **experimental**; *Download* is always there, in the editor too, and the preview works
without them.

- **Where**: on a desktop the editor takes the content area beside the side rail (switching to
  another view keeps it open in the background); on a phone it is full screen, and the first
  time each editor is opened Rave asks first, as the browser downloads it once (WordCraft about
  44 MB, GridCraft and DeckCraft 14 MB, PhotoCraft 35 MB). PDFs open in the preview on phones,
  where PdfCraft's layout does not work yet.
- **New documents**: *New* beside *Upload* in a folder of My files (on a phone the round ＋,
  which then also offers *Upload files*) creates an empty Word document, Excel workbook or
  PowerPoint presentation there, named *Untitled document* and so on unless you type a name (a
  number is added when the name is taken), and opens it in its editor. The empty files are
  ordinary `.docx`, `.xlsx` and `.pptx` files (A4 page, one sheet, one 16:9 title slide) that
  Microsoft Office and LibreOffice open too, and count against the quota like an upload. Not in
  the public demo.
- **Saving**: Save (or Cmd/Ctrl+S, also the editor's own Save) stores a new version of the file.
  Unsaved changes are saved every 30 seconds and when you close the editor; these automatic
  saves take each other's place, so an afternoon of editing leaves one version of it in the
  history (plus one for each time you saved yourself) rather than one every 30 seconds against
  your quota. Opening another file while one is open saves the open one first (or asks, for a
  mail attachment's copy). The editor itself never sees your session: it runs from its own
  address, gets only the bytes of the one file, and Rave refuses its pages the live connection
  (its API answers them nothing they can read or change).
- **Conflicts**: each save says which version it was made from. When the file was saved
  elsewhere in between (another device, another tab), your save is kept as a *conflict* version
  in its history, nothing is overwritten, and the editor asks: *Open the current version*, or
  *Make mine current* (the other one stays in the history).
- **Formats**: a file is saved in its own format whenever the editor can write it (also
  `.odt`, `.rtf`, `.csv`, `.xlsm` with its macros, and a Photoshop `.psd` with its layers).
  Formats it only reads are saved in another, as a new file next to the original (a number is
  added when the name is taken), which then takes the later saves: `.doc`, `.xls`, `.ods` or
  `.ppt` as `.docx`, `.xlsx` or `.pptx`; GIF, HEIC and other flat pictures as PNG; TIFF, `.psb`,
  OpenEXR, camera raw and other layered or deep pictures as `.psd`, layers kept. The editor's
  status line says so before you save (*saves as Report.docx, next to the original*). The
  original is never overwritten with another format. A CSV keeps only the sheet that is shown.
  Affinity files open read-only (PhotoCraft cannot write them).
- **Mail attachments** (from *Mail attachments* and a message's attachment preview) open as a
  copy: Save asks where it goes, *Save to Files* (the folder picker, *Saved from mail* first;
  later saves are versions of that file) or *Attach to new draft*. Closing a copy with changes
  asks first.
- **Picture editing** has no proper link to PhotoCraft yet (it is driven like a user would), so
  it cannot tell Rave about unsaved changes: save before you close (closing asks). PNG, JPEG and
  WebP come back in their own format (flattened, as those formats are), a `.psd` as a `.psd`.
- **Fonts**: the editors bring free fonts that measure like Arial, Times New Roman, Courier
  New, Calibri and Cambria (Liberation, Carlito, Caladea) and Noto Sans and Serif, so Word and
  PowerPoint files keep their line breaks in WordCraft and DeckCraft, in every browser and
  without asking you anything ([bundled fonts](../deploy/office/README.md#bundled-fonts)).
  WordCraft's font box lists them next to its own fonts (the image carries WordCraft 0.21.0
  rebuilt with a fix for its font box until a WordCraft release has it,
  [known issues](../deploy/office/README.md#known-issues-beta)).
- **Previews from the same image**: with `OFFICE_CLI_URL` (rave-office's converter) Word,
  OpenDocument text, RTF, PowerPoint and Excel previews come from ArtCraft's command-line tools,
  many times faster than LibreOffice; `.xls` and `.odp` stay on Gotenberg (`OFFICE_CONVERTER_URL`),
  which also goes first for `.ods` and takes over when the tools cannot read a file.
