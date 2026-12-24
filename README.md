# Gmail App

A personal Gmail desktop app for Windows and macOS, written in Rust with
[Tauri](https://tauri.app). Mail is fetched from Gmail when you look at it and
kept in memory only. Your sign-in is stored in Windows Credential Manager or the
macOS Keychain.

It can read, search, send, reply, forward, archive, trash, star, label and mark mail as
read or unread. Point at a conversation in the list for quick buttons. Press `?` in the app for the keyboard shortcuts. Drag the
dividers to change the column widths, or double-click one to reset it. The widths
are the only thing the app saves in a file (`layout.json` in its settings folder).

## 1. Set up Google (once, about ten minutes)

You need your own free Google "client", which identifies this app to Google.
These steps follow Google's help pages as of December 2026; button names may
differ slightly.

1. Sign in to the [Personal mode page](https://console.cloud.google.com/auth/overview/personal)
   **with the Gmail account you want to read**. Personal mode only ever works for
   the account that created it.
2. Create a Personal mode project, choose the type **Desktop app**, accept the
   terms and continue.
3. **Download the client's JSON file straight away.** Google shows the full
   secret only once. If you miss it, open the
   [Clients page](https://console.cloud.google.com/auth/clients), choose the
   client, add a new secret and download that.
4. Turn on the [Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com)
   for the same project (check the project name at the top, then **Enable**).
5. If you are asked which permissions (scopes) the app uses, add
   `https://www.googleapis.com/auth/gmail.modify`.

Then start the app, choose the JSON file, and sign in. Tick the Gmail permission
if Google shows a tick box. After that you can delete the JSON file; do not put it
in this folder or share it.

### Why Personal mode

| Google "user type" | Sign-in lasts | Warning screen | Accounts |
| --- | --- | --- | --- |
| **Personal** (use this) | No 7-day limit | None | Only the one that created it |
| External, *In production* | No 7-day limit | "Unverified app", click through once per account | Up to 100 |
| External, *Testing* | **7 days**, then sign in again | Yes | Listed test users |

The choice is permanent for a project. To use several accounts later, make a
second project with user type External and press **Publish app**; do not leave it
in Testing. If you sign in during Testing and publish afterwards, sign in again,
because the old sign-in keeps its 7-day limit.

Whatever the type, Google ends the sign-in if you change your Google password,
remove the app at [your connections page](https://myaccount.google.com/connections),
or do not use it for six months. The app then asks you to sign in again.

## 2. Build and run

### Windows

Needs Rust with the MSVC toolchain and the Visual Studio Build Tools 2022
("Desktop development with C++"). WebView2 is part of Windows 11.

```powershell
.\build-windows.cmd
```

```powershell
.\target\release\gmail-app.exe
```

The script exists because Rust uses the newest Visual Studio it finds, and one
without the C++ desktop libraries makes linking fail. The program is a single
file; copy it anywhere.

### macOS

Needs Rust and the Xcode command-line tools (`xcode-select --install`).

```sh
cargo install tauri-cli --version "^2.0.0" --locked
cargo tauri build --bundles app
open "target/release/bundle/macos/Gmail App.app"
```

macOS may ask again for Keychain access after each rebuild, because the app is
not signed with a developer certificate.

### Try it without an account

**Open a sample mailbox** on the first screen, or start the program with
`--sample`. It uses the same code as real mail, with made-up messages in memory,
and never goes online.

## Tests

```powershell
.\build-windows.cmd test
```

On macOS: `cargo test`. Nothing in the tests contacts Google.

## How it is put together

| Folder | What it holds |
| --- | --- |
| `core` | All mail logic: Gmail requests, sign-in, MIME, reply threading, HTML cleaning, undo send, the sample mailbox |
| `src-tauri` | The window, keychain, file dialogs and the commands the interface can call |
| `ui` | The interface: plain HTML, CSS and JavaScript, no Node |

**Email is treated as hostile.** Scripts, forms and frames are removed. What is
left is shown in a sandboxed frame that cannot run scripts, under a policy that
blocks all network access. Remote images stay blocked until you allow them for
that message; the app then fetches them itself, without cookies. Links open in
your browser.

**Permission.** The app asks for one scope, `gmail.modify`: read, send, label,
archive and trash. It cannot delete mail permanently.

**Sending.** A message is held for 8 seconds so you can undo it. Closing the app
in that time sends it first. If the connection drops while sending, the app does
not retry by itself, since that could send twice.

## Not in this version

- Saving drafts to Gmail. A message you are writing is lost if the app is
  force-closed (closing it normally asks first). Drafts made elsewhere can be
  read in their conversation but not edited.
- Creating, renaming, colouring or deleting labels (do that in Gmail; the app
  picks it up at the next refresh), and unread counts per label.
- Filters, settings, snooze, scheduled send, several accounts.
- On macOS, saved attachments are not marked as downloaded from the internet.
