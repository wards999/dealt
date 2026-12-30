# Dealt

A desktop app for Gmail that helps you get through your mail, for Windows and macOS, written in Rust with
[Tauri](https://tauri.app). Mail is fetched from Gmail when you look at it and
kept in memory only. Your sign-in is stored in Windows Credential Manager or the
macOS Keychain.

![Home, with new mail first](docs/home.png)

| | |
| --- | --- |
| ![Working through mail one at a time](docs/work.png) **Work through**: one mail at a time | ![The last seven days side by side](docs/week.png) **Week**: the last 7 days |
| ![Reading a mail beside the list](docs/read.png) **Inbox**: read beside the list | ![Home in dark colors](docs/home-dark.png) **Dark** |

All mail in these pictures is made up. To look around without an account, start the
app with `--sample`.

## Download

From the [latest release](https://github.com/wards999/dealt/releases/latest):

- **Windows 11**: the file ending in `windows-setup.exe` installs it. The one ending in
  `windows.exe` runs without installing.
- **macOS 13.3 or later**, Apple Silicon and Intel: the `.dmg`. Drag the app to Applications.

The downloads are not signed with a paid certificate, so both systems warn the first
time. Windows: **More info**, then **Run anyway**. macOS: try to open the app once, then
**System Settings**, **Privacy & Security**, **Open Anyway**. **Check for
updates** in Settings gets newer versions; the app never looks for them by itself.

**Before you use it:** this is a personal project, and you need your own free Google
client ([steps below](#1-set-up-google-once-about-ten-minutes)). It is used on Windows;
on macOS it has only been started with its made-up mail. Outlook is new: it has been tested against a
pretend Microsoft, not yet with a real mailbox.
Not made by or connected with Google or Microsoft. Gmail is a
trademark of Google LLC.

## What it does

It can read, search, send, reply, forward, archive, bin, star, label and mark mail as
read or unread. Point at a conversation in the list for quick buttons. They are pale at first, and a click opens the mail; rest the pointer on them for a moment to use them. Press Ctrl+K to do anything or find any conversation by typing, and `?` for the other keyboard shortcuts. Drag the
dividers to change the column widths, or double-click one to reset it. The widths
are kept in `layout.json` in the app's settings folder.

**Settings** (at the bottom of the sidebar, or Ctrl+,) changes light or dark, theme,
main color, density, size, mail text size, font, colored buttons, preview lines, glow and animations.
Everything shows at once and is kept in `look.json` in the same folder.

## Home

The app opens on **Home**. New mail comes first, then the rest of the newest 50
conversations in your inbox:

- **Reply to**: someone wrote to you last and asked something.
- **Waiting for**: you asked something in the last 30 days and nobody has answered.
- **Everything else**: other mail from people, bills, newsletters and updates.

The sorting is a set of fixed rules that run on this computer: question marks and
a few English phrases, and the headers and categories that newsletters and
automatic mail carry. It will sometimes be wrong. **No reply needed** takes a
conversation off the list until a new message arrives, and **Sort…** moves a
conversation or everything from one sender. Those choices are kept in
`sorting.json` in the settings folder, as Gmail's own IDs and hashed senders,
without mail text. Only your **safe senders**, whose pictures always show, are kept there
by address, so that Settings can list them. **Inbox** still shows everything unsorted.

**Move to…** (`v`) puts a label on and takes the mail out of the inbox, and out of the
label you are looking at. **Label…** (`l`) only changes the labels.
You can also drag mail from the list onto a label, **Inbox** or **Bin** in the
sidebar. Tick several first to drag them together. Shift+click ticks everything
from the last one ticked to there, Ctrl+click ticks one more.

With a mail open beside a list, **Archive**, **Bin**, **Move to…** and **Mark unread** go on to
the next one. On the home screen that is the next in the same part; after its last one the mail closes.

In a wide window, **Work through** shows the next mails at the right and the ones you dealt
with at the left. Click one to go to it; what you did with it is undone first.

Gmail allows an app 6,000 units a minute, and opening a mail costs 60 to 120. The app
counts along and waits for a moment when that runs out; opening mail goes before
filling lists.

## Week

**Week** shows the last 7 days side by side with the mail of each: strong colors
are unread, pale ones read. Click a mail to open it, or a day to see everything from
that day. **All mail** leaves out what you sent; **Inbox** shows only what is still
there. `←` and `→` go 7 days back and forth, `t` goes to today. A conversation is on
every day it got mail. A day starts with its first eight, because Gmail limits how
much an app may read per minute; `+20 of 37` below them shows the next 20 in the same place.

## New mail

The app looks for new mail every 30 seconds and when you come back to it. That also
shows what was read, archived or deleted elsewhere, such as on Gmail's site; in Week
only for today, until you press the refresh button. New mail
shows at the top of the window in any view, and the taskbar button gets a dot and
flashes. It sends no system notifications, because Windows would store their text.

## Working through mail

**Go through the new ones** and **Work through** show a pile of mail one
conversation at a time. What you decide brings up the next:

| Key | |
| --- | --- |
| `Delete` or `#` | Move to the bin; the next mail opens |
| `e` | Archive |
| `→` or `j` | Next mail, leaving this one as it is |
| `←` or `k` | Back to the last mail you left as it was; what you archived or deleted since stays so |
| `Shift+U` | Next mail, leaving this one unread |
| `1` to `9` | Put on or take off one of the labels shown: the ones you used last |
| `l` | All labels, or a new one |
| `v` | Move to a label: puts it on and takes the mail out of the inbox |
| `r` | Reply, to the sender only |
| `z` | Undo, as often as you like |
| `Esc` | Stop |

When more mail in the pile is from the same sender, it can be archived or deleted
in one go. Opening a mail marks it as read; **New** or
**Read before** above the subject says what it was. `w` starts this in any list, also in a
label or a search.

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

Then start the app, choose the JSON file, and sign in. More mailboxes can be added
under **Accounts** in Settings, where you also sign out of one, sign in again and
choose which one opens first. Each keeps its own client, so a second Gmail account
can have its own Personal one. Tick the Gmail permission
if Google shows a tick box. After that you can delete the JSON file; do not put it
in this folder or share it.

### Why Personal mode

| Google "user type" | Sign-in lasts | Warning screen | Accounts |
| --- | --- | --- | --- |
| **Personal** (use this) | No 7-day limit | None | Only the one that created it |
| External, *In production* | No 7-day limit | "Unverified app", click through once per account | Up to 100 |
| External, *Testing* | **7 days**, then sign in again | Yes | Listed test users |

The choice is permanent for a project. To use several accounts with one client, make a
second project with user type External and press **Publish app**; do not leave it
in Testing. If you sign in during Testing and publish afterwards, sign in again,
because the old sign-in keeps its 7-day limit.

Whatever the type, Google ends the sign-in if you change your Google password,
remove the app at [your connections page](https://myaccount.google.com/connections),
or do not use it for six months. The app then asks you to sign in again.

## 2. Build it yourself

Not needed if you use a download.

### Windows

Needs Rust with the MSVC toolchain and the Visual Studio Build Tools 2022
("Desktop development with C++"). WebView2 is part of Windows 11.

```powershell
.\build-windows.cmd
```

```powershell
.\target\release\dealt.exe
```

The script exists because Rust uses the newest Visual Studio it finds, and one
without the C++ desktop libraries makes linking fail. The program is a single
file; copy it anywhere.

### macOS

Needs Rust and the Xcode command-line tools (`xcode-select --install`).

```sh
cargo install tauri-cli --version "^2.0.0" --locked
cargo tauri build --bundles app
open "target/release/bundle/macos/Dealt.app"
```

macOS may ask again for Keychain access after each rebuild, because the app is
not signed with a developer certificate.

### Try it without an account

**Open sample mailboxes** on the first screen, or start the program with
`--sample`. It uses the same code as real mail, with made-up messages in memory,
and goes online only if you press **Check for updates**.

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
blocks all network access. Links open in your browser.

**Pictures on the sender's server** stay blocked until you allow them, for one
message or always for that sender. The app then fetches them itself, without
cookies, but the sender can see that you opened the mail and your internet address.
**Always** counts only when Gmail confirmed that the mail really comes from that
sender, and never in Spam. It is kept in `sorting.json` as a hashed address.
Hidden trackers are left out even then: images too small to see, hidden ones, and
the addresses of some well-known tracking services. A normal picture can track too,
and that cannot be told from the mail.

**Permission.** The app asks for one scope, `gmail.modify`: read, send, label,
archive and move to the bin. It cannot delete mail permanently.

**Sending.** Every message is first shown as it will go out, with everyone who gets
it. Only **Send** in that preview sends it, and no shortcut does. It is then held
for 8 seconds so you can undo it. Closing the app in that time stops it. If the connection drops while sending, the app does
not retry by itself, since that could send twice.

**Drafts.** What you write is saved to Gmail's Drafts a second or two after you
stop typing, and replaced there on each save. Closing the app saves first, and
asks only if that fails.

**Opened attachments.** **Open** needs a real file, so the app puts one in the
system's temporary folder and removes it when the app closes. Only documents,
pictures and media can be opened; save anything else.

## Outlook

**Settings**, **Add Outlook** connects a personal account (outlook.com, hotmail.com,
live.com) through Microsoft Graph. It needs an application ID; [OUTLOOK.md](OUTLOOK.md)
has the steps, and the app leads you through them.

An Outlook mail is in one folder and can have several categories. **Archive** moves it
to the Archive folder, **Move to** changes the folder, and categories mark it. What you sent stays in
Sent. The app deletes nothing for good, apart from older versions of a draft that it has
just saved again, and drafts you discard. After a restart, taking mail out of the bin
puts it in the inbox, because Outlook does not say where it was before.

## Not in this version

- Google Drive links for files over 25 MB, confidential mode and scheduled send.
  Drive needs a separate permission; Gmail's API does not offer the other two.
- Creating, renaming or deleting labels (do that in Gmail; the app
  picks it up at the next refresh), and unread counts per label.
- Gmail's filters and settings, and snooze.
- With Outlook: files over 2 MB in all in one mail, work and school accounts, and remote
  images shown by themselves for senders you chose (there is a button for each mail).
- On macOS, saved attachments are not marked as downloaded from the internet.
