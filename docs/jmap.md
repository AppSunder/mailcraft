# JMAP accounts

> **Last reviewed:** 2026-10-28 · **Last updated:** 2026-12-06 · **Change:** minor

A JMAP account is one whose server speaks JMAP (RFC 8620 and RFC 8621) over HTTPS. MailCraft reads
such an account in the desktop app and in the browser build, takes what you change in its mail up
to its server, and sends mail through it. The command line has no way to reach a JMAP server yet:
`mailcraft-cli sync` refuses it.

## What works

- **Send/Receive** lists the server's mailboxes and reads the newest messages of each, as many as
  Messages to download per folder says (500 at the most): headers, marks and a preview. It runs when
  you ask for it and every few minutes by itself (then the Inbox and the folder on screen only),
  takes its turn in a Send/Receive of all accounts, and shows in Send/Receive Progress; Cancel stops
  it at once, the request under way with it (in the desktop app, nothing more is asked once you
  press it, and a request already on its way is let finish within its time limit).
- **A message comes whole** when you open it, before Reply, Reply All, Forward, saving it or one of
  its attachments, and in the background for the Inbox's forty newest (one larger than 10 MB waits
  until it is opened).
- **A server that stores every message encrypted** (#1520) says so in its session, with the
  capability `urn:mailcraft:params:jmap:encrypted-bodies` and the list of the properties it serves
  of a message (`emailProperties`). It is asked for those alone: who a message is from and to, its
  subject, dates, size and marks. (A list that can't be used, or one without the id, the blob, the
  mailboxes, the marks, the size or the arrival date, stands for `id`, `blobId`, `threadId`,
  `mailboxIds`, `keywords`, `size`, `receivedAt`, `sentAt`, `subject`, `from`, `to`, `messageId` and
  `references`.) The rest is in the message, which comes down whole as any other does and is opened
  as any Encrypted message is: in the desktop app, when you open it, with a key GnuPG has on
  this computer. Then the list shows its first words and its paperclip, and the message its Cc; all
  of that is in memory only and goes when the app closes, or sooner when many others are opened
  after it. Until then its row says neither. With no key at hand the message says that it
  can't be opened and why, and stays as it is; the browser build has no keys, so there the bar above
  every such message says so. What the server listed stays, also where the header
  of the encrypted message says less or something else (raw `headers` it may list too are read only for
  a field it doesn't list). Only a list of recipients or a subject too long to be kept whole is gone on
  with from that header, when the header begins with it; a rule on it then does nothing, as for what isn't listed. A sender listed by name without an address stays
  so: the header's address isn't put to the name, and isn't known to a rule. What the server doesn't list is shown as that
  header has it, and isn't taken for known.
  - **A reply goes to who the server lists.** A Cc or a Reply-To known only from inside the
    encryption is not put into a reply, as a draft is saved and an agent may read it: the window the
    reply is written in says that people were left out, without naming them, while the message has
    been open in this run of the app, and no longer once they were all added. (A draft closed and
    opened again doesn't say it. Nor can it be said of a message that couldn't be opened, with no key at hand or in the browser build: who its Cc
    names isn't known then.)
  - **What the server can't say is never taken for "no".** Whether such a message has files, what its
    text and header say, whether it is a meeting request or an automatic reply, its sensitivity and who
    its Cc names are not known, downloaded or not. A rule with a condition or an exception on an
    attachment, on words in the body, on a header, on a meeting request, on an automatic reply or on
    sensitivity does nothing to these messages. The same goes for "sent only to me", "my name is in the
    Cc box" and "in the To or Cc box", and for people or words in the recipients unless the To has them;
    and for importance, unless it is known to be high or low. A sender, a To or a subject that such a server
    doesn't list, or lists as nothing at all (`null`), isn't known either, whatever the header of the encrypted
    message says, so a rule on it does nothing; a To or a Cc listed as nobody (an empty list) is known, and
    with a Cc it does list the rules on the Cc work. (Words in the subject or the body are
    found in the subject; as an exception, not finding them there settles nothing.) Rules on the sender,
    the subject, the To alone ("not sent to me" too), the date and the size work; the size is that of the
    encrypted message. A rule that can't be decided doesn't stop the rules after it either, though it
    says "stop processing more rules": they run as if it didn't apply, but copy or move nothing into
    another account. Elsewhere that ends when the message is downloaded; here it lasts, for a rule on
    the text or on attachments say. (A message such a server hands over unencrypted says itself what it has, once it
    is downloaded, and rules go by that.)
  - **A search** runs on this computer, as it does for every JMAP account, and finds such a message by
    what the server lists of it, not by its encrypted text. So a search for what doesn't have a word
    (`-word`) finds it unless what is listed has the word, though its text may. Neither `hasattachment:yes` nor
    `-hasattachment:yes` finds it, the list's filter for attachments leaves it out, and Arrange By
    Attachments puts it with the messages that show none.
  - **Its pictures on the web come through the server** (#1524), when the capability names where
    (`imageProxyUrl`, an address template with `{url}`), so that a sender never sees your internet
    address. You still ask for them as for any message's; then each is asked of that address with the
    account's password or token in the `Authorization` field, never in the address, and checked like any
    other picture (8 MB at the most, and a picture by its own bytes). The address must be an `https://` one
    at the session's own server, port included. **Nothing is ever downloaded past the server**: when it is busy,
    fails, sends the request on elsewhere or names an address that can't be used, while you aren't signed in
    (after a restart too, until the password or token is typed), and when the session can't be read, the
    picture stays a placeholder that says why, with Try again. Only when the session names no such address does the desktop app download the picture
    itself, as for any account; the browser build can't. The account a message is in now decides: one you
    move or copy to another account, or save and open from a file, has its pictures downloaded as that account's
    are, and one you move into such an account has them come through its server. The pictures of a reply's
    or a forward's original go the way the original's do, whichever account you write from. A picture kept on this
    computer from before, for whatever account, is shown without asking anyone. In the browser build the
    window decodes the bytes itself, so no `blob:` address is made.
    **MailCraft learns that a server does this from a Send/Receive that reaches it**, and goes by the last one:
    until the first one that says so (an account just added, a server that begins to do it, a mailbox file from
    before MailCraft knew of it), the pictures you ask for in that account are downloaded directly, as in
    any JMAP account, and their senders' servers see your internet address. Asking every JMAP server before each
    picture would leave an ordinary account without pictures whenever it isn't signed in. What was learnt stays through an
    undo and a redo, and a server that can't be reached changes nothing. An account whose session address you change
    (which you can until its mail is here) is a new account in this: its pictures are downloaded directly until
    the new server's first Send/Receive says otherwise, unless the old server already had them come through it.
    A password or token the server turns down **when the session is read** for a picture is turned down for the
    account, as in a Send/Receive: it is forgotten, you are told, and no more pictures are asked for with it until you
    sign in again with Send/Receive (the few already on their way finish). A 401 **to the picture's own request**
    (or a 403 whose problem details say 401) holds only that account's pictures: you stay signed in, mail comes and goes
    as before, and no more pictures are asked for with that password or token until you give another or the
    next Send/Receive with it has gone well; then Try again loads them. An account whose server says it is busy (429 or
    503) has no more of them asked for until the time it names has passed, an hour at the most, a minute when it
    names none (in the browser build also when it names a date and not a number of seconds); other accounts, also at the
    same server, go on.
    **A server that offers this must not pass on the 401, 403, 429 or 503 of a picture's own host** as its own answer:
    they would be about somebody else's server, and the sender chooses it. One that does has the account's pictures held as
    above, and nothing else of the account; a plain 403 fails that one picture. 502 or 404 says what is meant.
- **What the server changes comes down**: new mail, read marks, flags, answered and forwarded marks,
  and mail gone from a mailbox small enough to be read whole in a run (no more messages than
  Messages to download per folder, nor than the server takes in one request).
- **New mail the moment the server has it** (#1522), in the browser build: while the page is open and
  Send/Receive runs by itself, an account whose server offers push (an `eventSourceUrl` in its session, RFC 8620
  §7.3) keeps one request to that address open, and hears there what changes: its mailboxes, mail
  delivered, its address books and contacts. When the server says something changed, the account's
  Send/Receive is queued quietly, once, as a change made here is; it brings the mail the way it
  always does. A Send/Receive follows each opening of the stream, for what came while it was closed
  (or before it was first opened); a change heard while that Send/Receive still waits its turn queues
  nothing more. The request asks for a ping every minute; one that says nothing for over two minutes
  (or twice the server's own ping interval), ends, or brings more than 16 MB is opened again after a
  wait that doubles from five seconds to five minutes (or the longer wait the stream asks for, up to
  five minutes). More than twelve openings in an hour that didn't last five minutes, and the account
  is left alone for an hour; a server that has no event source, or answers with anything but an event
  stream, for a day (both until then, or until the account's server, address or password changes); one
  whose session turns the password or token down is treated as a Send/Receive that was turned down: the
  password or token is forgotten, the account's problems and the status bar say so, and it waits until
  you press Send/Receive, which asks for it again (a page that holds it is asked instead), or change the
  account.
  An event source that alone turns it down, while the session takes the same one, counts as no push: the
  account is left alone for a day, and its mail is read with it as before. So is a page that hands over no
  password or token once a stream has been open (its hook failed while the network was down, say): only
  before the first opening does that count as turned down. Without push, or while it is left
  alone, the timer reads the account as before. It is the same rule as for an IMAP account's IDLE: only with the password
  or token in memory (or held by the page), never while Send/Receive is off or you work offline, and
  stopped when the account changes, is removed or another mailbox is opened. The desktop app has no
  push for JMAP accounts.

- **What you change goes up** (#1074): a read mark, a flag, the answered and forwarded marks, a
  move between two of the server's mailboxes (Delete is a move into its Deleted Items) and a
  deletion for good. They go with the next Send/Receive, before it reads, and one starts by itself
  a few seconds after the change once the password or token is at hand. Only the marks you changed
  are touched; the server's other keywords stay. A change the server refuses is put back to how
  the server has it and said once, in the status bar and in Send/Receive Progress, and so is a
  change to a message the server no longer has.
- **A flag is the server's `$flagged` and nothing else.** A JMAP server keeps no due date and no
  "complete": a follow-up's due date stays on this computer, and one marked complete is not flagged
  there. So whether a flag was changed here is told by that one bit. A flag you didn't change since
  the last Send/Receive follows the server: cleared on another device, it is cleared here with its
  due date; flagged again there after you marked it complete, it is flagged here. One you changed
  here goes up, whatever the server said meanwhile. Changed on both sides between two runs, the two
  can only have gone the same way, and the due date or the "complete" kept here stays.
- **A move takes the message out of the mailbox it was in and puts it into the other**, and says
  nothing of any other mailbox (`mailboxIds/<from>` and `mailboxIds/<to>`, never the whole of
  `mailboxIds`). That way it doesn't undo what another program did to the message meanwhile, and
  never takes it out of a mailbox this computer didn't know it was in (a server may keep a message
  in several). The other side of it: a message another program moved on in the meantime, or one
  that lay in a second mailbox already, ends up in both. The next Send/Receive that reads those
  mailboxes lists it where the server has it, and it is shown there (in one of them, when the
  server keeps it in two).
- **Mail is sent** (#1074): a message written from the account waits in its Outbox and goes with
  the next Send/Receive, which starts by itself a few seconds after Send; Send asks for the
  password or token when it isn't at hand. The server itself sends it (JMAP submission, RFC 8621):
  the message is uploaded, filed in the server's Sent mailbox (in Drafts where it has none) and
  submitted, as the identity the server has for the account's address. Who is named in Bcc is told
  to the server as recipients only; the message names none of them. A message the server refuses
  is held in the Outbox with the reason, and so is one whose answer was lost, which may have gone:
  neither is sent again by itself. The copy is filed in Sent (or Drafts) marked as a draft before
  it is submitted, and the mark comes off once it is sent: for one whose answer was lost, a copy no
  longer marked as a draft went, and one still marked may have gone too (the mark stays when the
  server sends it and then fails to change the copy), and the message held says so. A server that
  offers no submission, or has no identity for the
  account's address, sends nothing: the message is held and says so. Only Send sends: a message
  moved into the account's Outbox (a draft, or mail only this computer has) is held there until
  Send Again, and a copy doesn't go into it. A message that was never dated is dated before its
  first try and keeps that date, and what is read or flagged here is not in the message, so that a
  try after one that ended early uploads the same message; a copy the server has from that earlier
  try is sent instead, and filed in Sent as well wherever else it lies (moved into Sent on a server
  that keeps an email in one mailbox).
  The identity is the one the server has for the account's own address, or failing that one for
  its whole domain (`*@domain`); an alias the server keeps an identity of its own for is not used,
  so a message written from that alias is refused by the server (`forbiddenFrom`) and held. The
  copy in Sent names no Bcc recipients either, and once the server has the message this
  computer's own copy is let go of, so after sending nothing here records who got a blind copy
  (an IMAP account's copy in Sent keeps them).
- **Mail sent through a server that stores every message encrypted** (#1523) goes up twice, in the
  desktop app. The copy for Sent is encrypted on this computer to your own OpenPGP key (PGP/MIME)
  and is the one the server is asked to keep (`Email/import`); the message itself is uploaded
  beside it, only once you pressed Send, for the server to send on (`EmailSubmission/set`, its
  `plaintextBlobId`), and is never filed. If that message was itself signed, it is the signed one
  that goes, and that is what is inside the copy.
  - **What the server is told of the copy** (the import's `header`) is what it lists of any message:
    the subject, who it is from and to, when it was sent, its Message-ID and what it answers. Who is in Cc is
    inside the encryption only; who is in Bcc is in neither, only among the recipients the server is told.
    A message to more people than MailCraft can tell the server (2,000 entries) is held and says so.
    (It does see the whole message at the moment it sends it, as any server that sends mail does.)
  - **The key** is one GnuPG on this computer has the secret half of, whose User ID has the account's address
    and which can be used now. (With several, the first GnuPG lists.) A Public key that only came in with
    mail is never used for it. Nor is an encryption subkey whose secret half GnuPG says isn't on this computer, as
    this copy couldn't be read here: an older one that is here is used, and without one the message is held and says
    so.
  - **Without an encrypted copy nothing goes up at all.** No such key, an expired one, an encryption
    that failed, the browser build (which has no keys), or a server whose session doesn't say that it
    takes both (`emailImportArguments` with `header`, `emailSubmissionArguments` with
    `plaintextBlobId`): the message is held in the Outbox with the reason. The message isn't sent without a copy,
    and the copy is never filed unencrypted. An account whose only keys are kept another way than in GnuPG is
    held the same way.
  - **An upload the server lost** before it used it is made once more, when the server says so and nothing was
    sent. Any other lost answer holds the message as above.
  - **A server that takes one call to a request** is given the copy first and asked to send after it. Turned away
    then (a busy server, say), the copy is deleted again and the message waits. If it can't be deleted, or the run
    ended or was stopped between the two, one encrypted copy of a message not sent yet stays in Sent, marked as a draft.
  - **A server that no longer says it stores every message encrypted** would keep what you send as it can read
    it. So nothing more is sent from the account, what you gave a later Send time included, until you agree: each message is held in
    the Outbox when it is due, and says so. **Send Again** on one held for that is your yes, for the account: that message
    goes, and so does what you send after it; another one already held waits for its own Send Again. No
    Send/Receive takes the question away, nor does an Undo. If the server says again that it stores everything
    encrypted, what was held for that goes by itself, encrypted as before.
- **Drafts on such a server** (#1523), in the desktop app, where its session says that it takes both
  arguments named above (otherwise drafts stay on this computer): a draft you save goes up with the next
  Send/Receive, which starts by itself a few seconds later, encrypted on this computer to the same key and
  imported into the server's Drafts. Its text, files, Cc
  and Bcc are inside the encryption only; its subject, From, To and date are told to the server, which lists
  them, and so is a Message-ID, another for each copy that goes up (the message keeps its own when it is sent). The
  server can change nothing in an encrypted message, so a draft saved again is a new message there, and the
  one before is deleted with the Send/Receive after the one that stored the new: a draft is there twice for a
  while, never not at all.
  - **The one before is looked at first**: it is deleted only while the server says that it is a draft still and lies
    in Drafts alone. If another program sent or moved it meanwhile, it stays and is shown where it is. The copy
    of a draft you sent or discarded here is deleted as long as it is a draft still, wherever it lies but in Sent:
    one there may be what another program sent. (Deleted for good from Sent here, it goes from there.) Which
    mailbox is Sent is the server's word at that moment; where it names none, the copy is deleted only while it
    lies in Drafts alone. The same
    holds for a draft that went up to a server which has stopped saying that it stores every message encrypted.
  - **The draft on this computer stays as you wrote it**; the server's copy is never read back over it, whatever
    the server lists of it. Only when that copy turns up in Sent, a draft no more, has another program sent
    it, and the draft here is that message then. If you saved it again since, or go on writing in its window, what you wrote stays in Drafts
    as a draft of its own, and the message sent is neither written over nor deleted.
  - Sent or discarded, it is deleted from the server too. (Sent or discarded in the very moment it was going
    up, the copy just made stays in Drafts.) Undo brings a discarded one back, and it goes up as a new one.
  - Saved from another account (you changed From), it goes from the first one's server once it is stored in the
    other: on its server, or on this computer where drafts stay here.
  - **When it can't go up**, the draft stays on this computer and the status bar names it and says why, once for each
    reason. An upload the server lost before it used it is made once more first. It isn't tried at every
    Send/Receive, but when you save it again and when MailCraft next starts; and one that couldn't be
    encrypted, also when your keys are looked at anew (you come back to the window, at most once a minute, or
    open the list of your keys). A draft the server fails at (an HTTP status like 500, 502 or 504) is one that can't go up, and the
    others still do; that one is tried again by itself, with the first Send/Receive a quarter of an hour later or
    more, after the drafts that haven't failed. Each further failure doubles the wait, up to 16 hours: a failed try may have
    left a copy in Drafts there. A server that is busy or can't be reached is simply asked again with the next one.
  - If the answer to a save was lost, or MailCraft was closed before it was kept, the server may have the copy or
    not. Nothing is deleted for it, and the draft goes up again as above, so one copy too many may stay in Drafts
    there, which you can delete. Nothing is lost.
  - A draft that is to be Encrypted to others stays here, as on every account.
  - Not yet: opening a draft saved from another computer. It comes down encrypted, and MailCraft doesn't decrypt
    drafts yet, so it is listed and can be deleted, not read or gone on with here: go on where you began it.
- **Contacts are kept in step both ways** (#1068, #1076), when the server offers JMAP for
  Contacts (RFC 9610): with each Send/Receive, after the mail. Every address book the account may
  read is a contacts folder in People (its default one is the account's main Contacts), and so is
  each one a person shared with you, kept in under their address; one you may not write to (the
  server's rights say so) can only be read here. The first run reads them whole, the next only what
  changed since, and whole again when the server can't say. A contact you make, change or delete in
  one of them goes up with the next run: only the fields you changed are written, each worked out
  from the card as the server has it then, so what the card holds and MailCraft doesn't show (instant
  messaging addresses, a title in a name, an entry's preference) stays. A change made on both sides
  keeps yours for the fields you changed and the server's for the rest. A change the server refuses
  is put back to how the server has it and said once; one it can't take now (busy, failing) is tried
  again later. A contact deleted from one folder leaves only that address book: the server deletes
  the card when it was in no other. An address book gone from the server takes its folder with it;
  a contact in it with a change not yet sent stays, On this computer, and you are told. Contact
  groups aren't read; photos aren't read or sent.
- **Calendars are read** (#1072), when the server offers JMAP for Calendars (written from
  draft-ietf-jmap-calendars-35, events as JSCalendar, RFC 8984): with a Send/Receive, the one that
  runs by itself every few minutes too, after the contacts, at most every quarter of an hour, a
  month back and a year ahead. Each calendar of the account you subscribe to and may read is in
  Calendar under the account, its default one ticked and the others listed to be ticked, and so is
  each calendar a person shared with you, under their name (when the account has no calendar of
  its own, the first shared one is ticked in its place); 100 calendars in all at the most, the
  account's own first. A
  repeating event comes as its occurrences, each an event of its own (the server works them out).
  An event shows its title, place, text, times and time zone, whole days, the organizer and the
  people invited with their answers, free or busy, private, cancelled, its reminder and its
  keywords as categories. They can only be read here: an event in them is not changed, deleted or
  made from here, and a new event made without saying where stays in a calendar on this computer.
  A calendar the server no longer lists goes, with its events, and so does an event it no longer
  has in the stretch; when it lists none at all, the one that was its default stays here, and its
  events in the stretch go. A series isn't kept as a series, and calendars you haven't subscribed
  to on the server aren't read. An invitation to the account is answered by mail, as before its
  calendars were read, never on the server: a meeting already shown from there (one occurrence of
  a series too, known by the time the series has it, as the server says; when the server doesn't
  say, by its start or else as the only one of the series on that day, never one of two) stays as
  the server has it, and the invitation says the answer you gave from here;
  one that isn't there yet goes into a calendar on this computer until the server's copy comes, which
  then takes its place, so the meeting shows once (what you changed in the copy here, a reminder or
  categories, goes with it). A whole series answered here gives way to the server's occurrences, so
  its dates before or after the stretch no longer show.

Not yet: what you change in an account's folders doesn't go up.
Renaming, moving or deleting one of the server's mailboxes, deleting a folder that holds the
server's mail, and moving the server's mail into a folder the server hasn't got (one made here,
another account's) are refused with the reason, since the next Send/Receive would bring them back.
What you write in a draft stays on this computer, but for a server that stores every message encrypted
(above).

## The password, or the access token

The first Send/Receive asks for the account's password, or for its access token when the account
says the server takes a bearer token. It is kept in memory only: until the desktop app closes, or
in the browser build until you close the page, and in either sooner when the server turns it down,
the account's server address changes, the account is removed or another mailbox is opened. It is
never put in the operating system's credential store, whatever File › Options says of remembering
sign-ins, nor written to the browser's storage, the mailbox or any other file, so the desktop app
asks for it again at the next start. A password (never an access token) also goes to a calendar
and contacts server you set up for the account without a password of its own. A server
that turns it down is not asked again by itself: its messages say so when you open them, and the
next Send/Receive you start asks for it again.

## Adding an account

There is no JMAP page in Add Account yet. An account comes into the desktop app from a mailbox file
(below), and into the browser build in one of two ways:

- **The page names it.** A site that serves MailCraft can name the accounts of its users before
  MailCraft starts. Those it holds the credential for are never asked for one (see
  [For a site that serves MailCraft](#for-a-site-that-serves-mailcraft)).
- **A mailbox file brings it.** Make one with the command line, then open it with File › Open
  (in the browser build it takes the place of the mailbox kept there) and confirm its servers:

  ```text
  mailcraft-cli run --cmd 'account.add={"email": "you@example.org", "kind": "jmap", "jmap": {"session": "https://mail.example.org/jmap/session"}}' --save jmap.mailcraft
  ```

  `"bearer": true` beside `"session"` when the server takes an access token rather than the
  password. Without it, the password goes with the account's address as the user name (Basic).

The session address is the address of the server's session resource, such as
`https://<server>/jmap/session`. It must be `https://` (plain `http://` only to this computer, for
trying things). The desktop app follows a redirect of the session within the same server (scheme,
name and port), at most four, and sends the credential nowhere else. In the browser build it must
be the address itself: the browser build follows no redirect, so
`https://<server>/.well-known/jmap` will do only on a server that answers with the session there
rather than redirecting to it. Where the server redirects, the account's Send/Receive says to give
the session's own address.

## What the server has to allow

The desktop app needs nothing of the server beyond JMAP over HTTPS, with a certificate the
operating system trusts: one it doesn't is refused, and there is no way yet to trust a server's own
certificate for a JMAP account, as there is for an Exchange server account.

In the browser build, the browser asks the server from the page's own address, so the server has to let that page in
(CORS):

- answer the preflight (`OPTIONS`) of `GET` and `POST` with the fields `Authorization`,
  `Content-Type` and `Accept` allowed, for the page's origin;
- send `Access-Control-Allow-Origin` with every answer, the session's, the API's, a download's and
  an upload's (a message that is sent is uploaded first, a `POST` with `Content-Type: message/rfc822`);
- send `Access-Control-Expose-Headers: Retry-After`, so that what a busy server asks is read: the
  status line then says how long it asked to wait, and the background download of whole messages
  and the reopening of the event stream wait at least that long.

For push, the event source (`eventSourceUrl`) is asked for with a `GET` from the page, like the
session:

- the address must be on the session's own origin (scheme, name and port), or MailCraft doesn't
  listen; its query is the session's template filled in with
  `types=Mailbox,EmailDelivery,AddressBook,ContactCard` (the commas percent-encoded, as RFC 6570
  has it), `closeafter=no` and `ping=60`;
- the credential goes in the `Authorization` field, never in the address (the browser's own
  `EventSource` can't send that field, so MailCraft reads the stream with `fetch`): the preflight
  of that `GET` has `Authorization` and `Accept` (`text/event-stream`) to allow, which the list
  above already does;
- the answer is `200` with `Content-Type: text/event-stream` and `Access-Control-Allow-Origin`, and
  is sent as it is written: a proxy in front of the server must pass it on without holding it back
  (no response buffering, no compression that waits for more), or the changes and the pings arrive
  late and the stream is taken for gone;
- `Last-Event-ID` is not sent (a Send/Receive after each reopening reads what was missed), so it
  needn't be allowed.

MailCraft sends no cookies (`credentials: "omit"`), keeps nothing in the browser's HTTP cache and
sends no `Referer`. Every address the session names (the API, downloads, uploads) must be on the
same origin as the session address (scheme, name and port): MailCraft sends the credential nowhere
else.

## For a site that serves MailCraft

A page that serves the browser build can name JMAP accounts, and hold their credential itself, with
an object it sets before MailCraft starts:

```js
window.mailcraftJmap = {
  accounts: [
    { email: "ada@example.org", session: "https://mail.example.org/jmap/session", bearer: true, name: "Work" },
  ],
  // Optional: the credential of one of those accounts, a string or a promise of one, within
  // thirty seconds.
  secret(email, session) { return currentToken(email); },
};
```

- The accounts are added to the mailbox when it has none at that address. With accounts named, a
  first visit starts from an empty mailbox rather than the sample.
- With `secret`, MailCraft never asks the owner for the credential of one of those accounts, at the
  server the page named (an account the owner points at another server is the owner's to sign in
  to); each Send/Receive and each download asks the page for it, and a run the server turns it
  down for asks once more before it ends, so that the page can hand over a renewed one. MailCraft
  keeps none of it beyond the job. When the server still turns it down, no Send/Receive starts by
  itself for that account until the owner asks for one.
- Without `secret`, the owner types the credential as for any JMAP account.

## Trying it

The command line's tests have the JMAP server they test against, in the process, served over HTTP on
this computer, for the desktop app or a browser:

```text
cargo test -p mailcraft-cli --test jmap_loopback -- --ignored --nocapture
```

It serves `http://127.0.0.1:8780/jmap/session` with a few mailboxes and messages, lets in the bearer
token `standin-token`, and answers a page from any origin. Name the account for the browser build
in a script at the top of the `<head>` of `apps/mailcraft-web/index.html` (for the try only):

```html
<script>
  window.mailcraftJmap = { accounts: [{ email: "ada@example.org", session: "http://127.0.0.1:8780/jmap/session", bearer: true }] };
</script>
```

then serve it (`trunk serve` in `apps/mailcraft-web`) and open it: Send/Receive asks for the token.
The stand-in names an event source too, but it has no clock and no connection to keep: its stream
says what changed since the last one and ends there, so the page opens it again after a wait, as it
does for a stream that dropped.

For the desktop app, make a mailbox file with the account as [Adding an account](#adding-an-account)
says, with `"session": "http://127.0.0.1:8780/jmap/session"` and `"bearer": true`, open it with
File › Open, and give the token when Send/Receive asks.

## How it is built

- `crates/jmap` (`mailcraft-jmap`): the JMAP client, with no sockets and no browser APIs; it builds
  each request and judges each answer, and holds every answer to sizes. The in-process server
  (`standin`) is behind the `stand-in` feature, for tests.
- The engine works out what a run reads (`sync.jmapRequest`) and takes in what it brought
  (`sync.applyJmap`), contacts and calendars among it (`mailcraft_jmap::mail::contacts`,
  `mailcraft_jmap::mail::calendars`), and the same for messages fetched whole, only for the account and from the
  server it was asked for; it never reaches a server ([control-protocol.md](control-protocol.md)).
- The window hands a run to its host (`Services::jmap`, `Services::jmap_fetch`) with the
  credential, and takes the pieces in as they come.
- The desktop app is that host (`apps/mailcraft/src/jmap_runner.rs`), over `mailcraft_net::https`,
  each job on a thread of its own, the changes, the upload and the submission of mail that goes
  out included; Stop is heard before each request.
- The browser build is that host too (`apps/mailcraft-web/src/jmap.rs`), over `fetch`
  (`apps/mailcraft-web/src/fetch.rs`).
- Push: `mailcraft_jmap::push` holds what a watch decides (the request, the event stream read by an
  I/O-free parser of its format, what a StateChange and a ping say, when to open it again) and runs
  over a host that does the I/O; the window starts and stops watches by the IDLE watch's rules
  (`Services::jmap_push`, `crates/ui-egui/src/idle_watch.rs`); the browser build is the host
  (`apps/mailcraft-web/src/push.rs`), reading the stream with `fetch` a chunk at a time.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-06 | patch | #1522: an account whose session turns the password or token down while push listens is treated as a turned-down Send/Receive: the password or token is forgotten, the owner is told, and the next Send/Receive asks for it again |
| 2026-12-06 | patch | #1072: a whole series answered here gives way to the server's occurrences, so its dates outside the stretch no longer show |
| 2026-12-06 | patch | #1072: an invitation to one occurrence of a series is about the occurrence the server says the series has at that time, and of two on that day it can't tell apart, about neither |
| 2026-12-06 | patch | #1072: a meeting answered before the server's calendar showed it shows once when the server's copy comes, which takes the place of the copy made here |
| 2026-12-05 | patch | #1522: a page that hands over no password or token once the event stream has been open counts as no push, not as turned down |
| 2026-12-05 | patch | #1522: the wait before the event stream is opened again is said to be five minutes at most, also when the stream asks for longer |
| 2026-12-03 | patch | #1522: an event source that alone turns the password or token down, while the session takes it, counts as no push: the account is left alone for a day and its timer goes on, instead of waiting for the owner |
| 2026-12-01 | patch | #1522: a Send/Receive follows every opening of the event stream, the first too; a change heard while it still waits its turn queues nothing more; an account whose password or token is turned down waits for the owner's Send/Receive |
| 2026-12-01 | minor | Calendars read over JMAP for Calendars, read only (#1072) |
| 2026-11-28 | minor | #1522: new mail the moment the server has it in the browser build, through the event source read with `fetch` and the credential in the `Authorization` field; what the server has to allow for the stream |
| 2026-11-25 | minor | Contacts kept in step both ways over JMAP for Contacts (#1068, #1076) |
| 2026-11-20 | minor | #1014: the desktop app reads JMAP accounts too, takes changes up and sends mail, over HTTPS on a thread of its own: what it keeps of the credential, the redirects it follows and the certificate it takes; trying it against the stand-in |
| 2026-11-14 | patch | #1074: which identity a message is sent as (not an alias with an identity of its own), and that who got a blind copy isn't kept after sending |
| 2026-11-13 | patch | #1074 part 2: a copy still marked as a draft may have gone too, and it may be in Drafts; what is read or flagged here is not in the message sent; a copy is moved into Sent on a server that keeps an email in one mailbox |
| 2026-11-13 | patch | #1074 part 2: a message whose answer was lost says to look in Sent for a copy no longer marked as a draft, since a copy is there either way |
| 2026-11-13 | patch | #1074 part 2: a message never dated keeps the date of its first try; a copy left by an earlier try is filed in Sent as well |
| 2026-11-13 | patch | #1074 part 2: a message moved into a JMAP account's Outbox is held there until Send Again; a copy doesn't go into it |
| 2026-11-12 | patch | #1074 part 1: a flag is the server's `$flagged` alone (a due date and "complete" stay here, and a flag not changed here follows the server); why a move names two mailboxes and not all of them, and what follows from it |
| 2026-11-11 | minor | #1074 part 2: mail is sent from a JMAP account through its server; what the server has to allow for an upload |
| 2026-11-11 | minor | #1074 part 1: what you change in a JMAP account's mail goes up (marks, moves between the server's mailboxes, deletions for good); what is still refused |
| 2026-10-28 | major | First version: reading a JMAP account in the browser build (M6, #226) |
