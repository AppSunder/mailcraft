**MailCraft 0.17.1 in short**: new features and fixes for the public beta (testers welcome; sign up in [#11](https://github.com/GITHUB_REPOSITORY/issues/11))
- Sign in to your own IMAP mail server through your own identity provider (Keycloak, Authentik or any OpenID Connect page) ([#1831](https://github.com/GITHUB_REPOSITORY/issues/1831)).
- Exchange server accounts: the folder you are looking at is brought up to date first ([#2367](https://github.com/GITHUB_REPOSITORY/pull/2367)).
- Archive and Move to Folder in a message's own window ([#2342](https://github.com/GITHUB_REPOSITORY/issues/2342)).
- File › Options › Mail: mark a message as read after a few seconds, and choose whether the message above or below is selected after a move or delete ([#1757](https://github.com/GITHUB_REPOSITORY/issues/1757), [#1604](https://github.com/GITHUB_REPOSITORY/issues/1604)).
- Signatures get bullets, numbering, alignment and the rest of the Basic Text buttons ([#580](https://github.com/GITHUB_REPOSITORY/issues/580)).
- Folder › Clean Up › Senders: unsubscribe from many senders at once, or delete or move all their mail ([#1207](https://github.com/GITHUB_REPOSITORY/issues/1207)).
- Safer: removing a Google account revokes its access token too, removing a Microsoft account offers Microsoft's page to end access, and no access token is trusted for more than 24 hours ([#2633](https://github.com/GITHUB_REPOSITORY/issues/2633)).
- Sturdier: a temporary SMTP sign-in refusal no longer deletes the saved password ([#2079](https://github.com/GITHUB_REPOSITORY/issues/2079)).
- And one more fix, listed below.

**What's new**
- In a message's own window, Archive and Move to Folder file that message and close the window on success; the toolbar wraps in a narrow window ([#2342](https://github.com/GITHUB_REPOSITORY/issues/2342)).
- **The folder you select in an Exchange server account comes up to date.** As Outlook's cached mode gives the selected folder priority, a folder of an Exchange server (EWS) account that stays selected for a moment is read by itself, with the Inbox, quietly in the background: once a minute at most for each folder (one whose read stepped aside, as below, is read again sooner), never while working offline or with automatic Send/Receive off, and never asking for a password. During a Send/Receive of all of an account's folders, the folder on screen is read right after the Inbox, and one selected while it runs comes next unless that run has read it already; an online archive's folders keep their own read. The background read steps aside for a Send/Receive you start and for a change you make, and reads the folder again afterwards ([#2367](https://github.com/GITHUB_REPOSITORY/pull/2367)).
- File › Options › Mail › Mark it as read can wait some seconds before a message in the reading pane is marked read, so one you only pass over stays unread ([#1757](https://github.com/GITHUB_REPOSITORY/issues/1757), [#1650](https://github.com/GITHUB_REPOSITORY/issues/1650)).
- File › Options › Mail › After moving or deleting chooses which message is selected next: the one below, as before, or the one above, for working through a folder from the bottom up ([#1604](https://github.com/GITHUB_REPOSITORY/issues/1604)).
- Sign in with your own identity provider: an IMAP account on your own mail server (Dovecot and Postfix, say) can sign in on your Keycloak, Authentik or other OpenID Connect page instead of with a password. Press Discover to find its addresses from its own, or type them; the mail servers get the token with OAUTHBEARER or XOAUTH2. Account Settings now shows every value a Microsoft, Google or own-provider sign-in uses. See [Signing in with your own identity provider](https://github.com/GITHUB_REPOSITORY/blob/main/docs/oauth-servers.md) ([#1831](https://github.com/GITHUB_REPOSITORY/issues/1831)).
- MCP has a Save Attachment tool, so an agent can get an attachment's bytes without discovering the generic `execute` command; without a path the file comes back as base64 `data`, and with `--files` it is written only inside that folder.
- Folder › Clean Up › Senders lists who writes to the folder in view: how many messages, how many unread, the last one and how to unsubscribe. Tick several to unsubscribe from all their lists at once, or to delete or move all their messages ([#1207](https://github.com/GITHUB_REPOSITORY/issues/1207)).
- File › Signatures formats a signature with the Message tab's Basic Text buttons: bullets, numbering, indent, alignment, highlight and Clear All Formatting beside the font, size, colour, bold, italic, underline and link it had, and typing goes on in the signature after a click on any of them ([#580](https://github.com/GITHUB_REPOSITORY/issues/580)).

**Fixes**
- Removing a Google account now also revokes the access token MailCraft holds in memory, alongside the refresh token (neither is revoked while another account in the mailbox signs in as the same Google user through the same application); removing a Microsoft account offers Microsoft's page to end MailCraft's access there; an access token is trusted for at most 24 hours after it was issued, and a new one is asked for when work next needs it ([#2633](https://github.com/GITHUB_REPOSITORY/issues/2633)).
- IMAP accounts can skip uploading sent copies in Account Settings when their provider already saves messages sent through SMTP ([#2326](https://github.com/GITHUB_REPOSITORY/issues/2326)).
- A temporary refusal of an SMTP sign-in ("454 4.7.0 Temporary authentication failure", or any other 4xx) no longer deletes the saved password: only a permanent refusal (5xx) asks for it again, and the outbox waits for the next Send/Receive ([#2079](https://github.com/GITHUB_REPOSITORY/issues/2079)).

**Public beta.** For Microsoft accounts (personal, or work or school) MailCraft is a working mail, calendar and contacts program, kept in step with Outlook on the web; keep Outlook to hand while you try it, and tell us in an issue if anything is lost or out of step. Much of what a daily mail program needs is still to come, and other kinds of account are welcome but not part of the beta. What works is in the [README](https://github.com/GITHUB_REPOSITORY#what-works-today).

MailCraft for Windows, macOS, Linux, FreeBSD and the web. Every file is listed with its SHA-256 in `SHA256SUMS.txt`.

| Platform | File | |
|---|---|---|
| Windows 10/11 (x64, x86, ARM64) | `mailcraft-<ver>-windows-<arch>.msi` | Installer for all users: Program Files\MailCraft and the Start menu; offers MailCraft for `mailto:` links and for `.eml`, `.ics` and `.vcf` files without taking them over (choose it in Settings › Default apps); uninstall from Installed apps. `mailcraft-cli.exe` is installed next to the app. |
| | `mailcraft-<ver>-windows-<arch>-portable.zip` | Portable: unzip anywhere and run `mailcraft.exe`; includes `mailcraft-cli.exe`. Registers nothing. |
| macOS 11+ (Apple silicon and Intel) | `mailcraft-<ver>-macos-universal.dmg` | Drag MailCraft to Applications. |
| | `mailcraft-cli-<ver>-macos-universal.zip` | The command-line tool and MCP server alone. |
| Linux x86_64 and aarch64 (glibc 2.35+) | `mailcraft-<ver>-linux-<arch>.AppImage` | `chmod +x` and run (if it does not start, add `--appimage-extract-and-run`). The `.zsync` next to it enables delta updates. |
| | `mailcraft-<ver>-linux-<arch>.deb` / `.rpm` | `sudo apt install ./mailcraft-*.deb` or `sudo dnf install ./mailcraft-*.rpm`. |
| | `mailcraft-<ver>-linux-<arch>.flatpak` | `flatpak install --user mailcraft-*.flatpak` (the freedesktop runtime comes from Flathub). |
| | `mailcraft-<ver>-linux-<arch>.tar.gz` | `bin/mailcraft`, `bin/mailcraft-cli`, the desktop entry, metainfo and icons under `share/`. |
| FreeBSD 15 (x86_64) | `mailcraft-<ver>-freebsd-x86_64.tar.gz` | The two programs, the desktop entry and the icons. |
| Any modern browser | `mailcraft-web-<ver>.tar.gz` | The app as a static site (WebAssembly). From a browser it reaches JMAP servers only, to read ([docs/jmap.md](https://github.com/GITHUB_REPOSITORY/blob/main/docs/jmap.md)): bring other mail in with File › Import. |

MailCraft keeps your mailbox in its settings folder and saves as you go; one window per mailbox. With a Microsoft 365 or Outlook.com account you sign in on Microsoft's page, and the sign-in is kept by the system's credential store (Windows, macOS, and the Secret Service of GNOME Keyring or KWallet on Linux). What works, and how far each part is from Outlook, is in the [README](https://github.com/GITHUB_REPOSITORY#what-works-today) and in `docs/gaps.md`.

The builds are not signed with a publisher certificate yet: Windows SmartScreen and macOS Gatekeeper will ask before running them.


