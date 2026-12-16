# Security policy

People trust MailCraft with years of correspondence and with the sign-ins to their mail, so a
security problem is treated before feature work.

## Reporting a vulnerability

**Please don't open a public issue.** Report it privately through GitHub:
[Report a vulnerability](https://github.com/UCSLabs/mailcraft/security/advisories/new)
(the repository's Security tab, "Report a vulnerability").

Say what you found, the version (File › About, or Copy Diagnostics), the platform, and how to
reproduce it. Use synthetic mail and `example.org` addresses; never send us real mail, passwords
or tokens.

We aim to acknowledge a report within 3 working days, to agree a fix and a date for disclosure
with you, and to credit you in the advisory unless you'd rather not be named.

## Supported versions

Fixes go into the latest release only. Please check that a problem still happens there.

## The minimum we hold ourselves to

MailCraft holds itself to every applicable requirement of the App Defense Alliance's Cloud
Application Security Assessment (CASA), as an absolute minimum. Every security review checks
against it. **It doesn't meet that minimum yet:** three gaps are open, and they are fixed before
feature work. [`docs/casa-requirements.md`](docs/casa-requirements.md) lists the requirements,
where each is met and the gaps still open. A requirement there that MailCraft doesn't meet is a
vulnerability.

## What counts

Anything that breaks what MailCraft promises (see `PRIVACY.md`, the rules in `AGENTS.md` and the
CASA requirements), for example:

- something in a message that runs, fetches from the network by itself, or reaches outside its
  display (HTML, CSS, a link, a picture, an attachment, a header);
- a crash, hang or runaway memory use caused by a message, a server's answer or a mailbox file;
- a password, refresh token or access token written to a file, a log or an error, or sent anywhere
  but the provider it belongs to;
- a connection that carries mail or a sign-in without TLS, or a certificate that isn't checked;
- header injection in mail that MailCraft writes;
- a picture download that reaches a private, loopback or link-local address, or sends cookies,
  a referrer or credentials;
- the control port or the MCP server accepting a command without its key.
- a signature reported as valid when it isn't, or as coming from someone it doesn't (a wrong or
  unchecked certificate chain, a mismatched address, a part swapped after signing);
- a message shown as decrypted when it wasn't, or an encrypted part shown in the clear to anyone
  who shouldn't see it;
- a private key, a passphrase or anything the gpg agent holds written to a file, a log or an
  error, or sent anywhere at all.

## Known limits (not vulnerabilities)

- An S/MIME certificate's revocation isn't checked: MailCraft fetches no revocation list and asks
  no OCSP responder. An OpenPGP key's revocation is honoured when it comes with the key.
- Private keys are kept by the system (the Windows certificate store, the macOS keychain, a PKCS#11
  token), by a gpg agent, or, for a key file you imported (an OpenPGP key, or an S/MIME `.p12`
  where the system has no certificate store of its own), in the system's credential store, still
  protected by its passphrase. MailCraft doesn't protect against someone who already controls
  that store, token or agent.
- The mailbox file on disk isn't encrypted by MailCraft; it relies on the operating system's disk
  encryption (BitLocker, FileVault, LUKS).
- Anyone who can run programs as you on your computer can read your mailbox; MailCraft doesn't
  protect against that.
