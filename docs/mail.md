# Mail

`M-x mail` shows the mailboxes of your mail accounts and their messages in
buffers. The editor does not speak to mail servers itself: a program beside
it does, `amacs-mail`, which speaks IMAP, reads the messages as they are
sent, and keeps those that it fetched. This file says how to set it up,
what the keys do, and how the two programs talk, for whoever changes either.

It reads mail, marks messages as read or not and with a star, and moves
them: to the archive, the trash, the spam or a mailbox that is asked for.
It tells of mail that comes. Mail is written in a buffer and sent, as a new
message, an answer, or a message sent on, with files, and can be kept as a
draft. HTML, the files of a message that came, threads and searching are
not there yet; `TODO.md` has the order.

## Setting up

**The program.** `amacs-mail` is built from `crates/amacs-mail` with the
rest, and the Nix package installs it beside `amacs`. The editor runs what
the option `mail-program` names, `amacs-mail` on the `PATH` unless changed.

**The accounts.** They are an option, in the init file. The program knows
of no server by itself:

```scheme
(set-option! 'mail-accounts
  '(((address "me@example.org")
     (name "My Name")
     (imap "127.0.0.1" 1143 starttls)
     (smtp "127.0.0.1" 1025 starttls)
     (save-sent #f)
     (secret "protonmail-bridge")
     (certificate "47:CF:28:...:09:CA"))))
```

| Name | |
|---|---|
| `address` | The address of the account, which is its name here |
| `name` | Your name, for mail that you write |
| `imap` | The host, the port, and how the connection is kept from others: `starttls`, `tls` (from the first byte, as on port 993) or `none` |
| `smtp` | The same for the server that takes mail to send. An account without it can only read |
| `save-sent` | `#f` for a server that puts what was sent with the sent mail itself. Without it the program does that, and with such a server the message would be there twice |
| `user` | The name to log in with, if it is not the address |
| `secret` | The host that the password is kept under |
| `certificate` | The SHA-256 of the server's certificate, for a server that made its own |

**The password** is not in the init file. `secret-get` is asked for the
host that `secret` names with the address as the user, so with the password
store the entry is `protonmail-bridge/me@example.org` in the example.
Without a password there, `M-x mail` asks for one each time.

**The certificate.** A server on this computer, as a bridge to a mail
service is, shows a certificate that it made itself, which nothing vouches
for. Leave `certificate` out at first: `M-x mail` then says that the server
is not trusted and what the SHA-256 of its certificate is. If that is the
server's own, put it in the account. From then on that one certificate is
believed for the account and no other; when the server makes a new one,
the account says so and is to be changed. `openssl s_client -connect
127.0.0.1:1143 -starttls imap </dev/null | openssl x509 -noout -fingerprint
-sha256` shows the same number from outside the editor. An account without
`certificate` wants a certificate that the system trusts for the host, as
every program does.

**Proton Mail** is read through its bridge, which serves IMAP on
127.0.0.1:1143 and SMTP on 127.0.0.1:1025, both with STARTTLS and the same
certificate of its own, and has a password of its own for each account
(`protonmail-bridge --cli`, `info`). Two accounts of the bridge are two
accounts here, with the same `imap` and `smtp`. Proton keeps what is sent,
so they have `(save-sent #f)`.

**Other options.** `mail-mark-read`: whether a message that is shown is
marked as read on the server, which it is unless this is `#f`.
`mail-notify` and `mail-notify-program`: whether and with what mail that
comes is shown by the desktop, `notify-send` unless changed. `mail-page`:
how many messages a list gets at a time, 50.

## When something is wrong

- What the program has to say is in `*Messages*`, each line after `mail:`.
  An account that does not work says why under its address in the list of
  mailboxes.
- `M-x mail-quit` stops the program, and `M-x mail` starts it again, with
  the accounts as the option has them then.
- The messages that it fetched are under `$XDG_CACHE_HOME/amacs/mail/`
  (`~/.cache` unless set), each a file as it was sent:
  `<address>/<mailbox>/<uidvalidity>/<uid>.eml`. They can be read with any
  program for mail and deleted at any time: they are fetched again. The
  program keeps nothing else.

## Keys

They are those of mu4e in Emacs where it has a key for the thing, with two
differences: a key acts at once, on the message of the line or on those of
the lines of the region, where mu4e marks first and acts on `x`; and not
read is `u`, because `?` is help in every such buffer here. The lists of
feeds mark with the same `!` and `u`.

In the list of mailboxes, `*mail*`:

| Key | |
|---|---|
| `RET` | Show the messages of the mailbox of the line |
| `j` | Show the messages of a mailbox that is asked for |
| `g` | Ask the servers for the mailboxes again |
| `n`, `p`, `q` | The next line, the one before, leave |

In a list of messages:

| Key | |
|---|---|
| `RET` | Show the message of the line |
| `>` | List earlier messages |
| `g` | Ask the server for the newest messages again |
| `j` | Go to a mailbox of the account that is asked for |
| `C` | Write a new message |
| `R`, `W` | Answer the message; answer all that it went to |
| `F` | Send the message on |
| `E` | Go on with a draft |
| `!`, `u` | Mark as read, as not read |
| `+`, `-` | Put a star on, take it off |
| `r`, `d`, `S` | Move to the archive, the trash, the spam |
| `m` | Move to a mailbox that is asked for |
| `n`, `p`, `q` | The next line, the one before, the list of mailboxes |

The archive, the trash and the spam are the mailboxes that the server says
are for that.

In a message:

| Key | |
|---|---|
| `n`, `p` | The message after and before it in the list |
| `q` | Go back to the list |
| `SPC`, `DEL` | A screen on, a screen back |
| `u` | Mark as not read |
| `+`, `-`, `r`, `d`, `S`, `m`, `j` | As in the list, for this message; after a move the next one is shown |
| `C`, `R`, `W`, `F` | As in the list, for this message |

A message that is shown is marked as read.

In a message that is being written:

| Key | |
|---|---|
| `C-c C-c` | Send it |
| `C-c C-d` | Keep it as a draft, in the mailbox for drafts |
| `C-c C-a` | Ask for a file to send with it |
| `C-c C-k` | Give it up |

## Writing

A message is written as Emacs writes one: the lines of the header, a line
that says where the text starts, and the text.

```
From: My Name <me@example.org>
To: Ada <ada@example.org>, brook@example.org
Cc:
Bcc:
Subject: Tea
Attach: ~/report.pdf
--text follows this line--
Will you come?
```

- Who it is from says which account sends it: change the line to send from
  another of your accounts.
- `To`, `Cc` and `Bcc` take addresses with commas between, with or without
  names. Who is after `Bcc` gets the message and is not named in it.
- A file is a line `Attach:` with its name. `C-c C-a` writes one; so can
  you, and deleting the line takes the file off.
- An answer (`R`) is to who the message asks answers to go to, or else to
  who it is from. Its text is under yours, each line after `> `, and the
  message that is answered is marked as answered when yours is sent. `W`
  also gives a copy to the others that the message went to, without you.
- A message that is sent on (`F`) has the text of the other under a line.
  If the other has files, it goes with the new one as a file itself, so
  that they are not lost.
- A draft (`C-c C-d`) is kept on the server, in the mailbox for drafts,
  and `E` on it there goes on with it. When that is sent, the draft goes
  to the trash. Who was after `Bcc` and the files are not got back from a
  draft.
- When the server does not take a message, the buffer stays as it is, to
  be sent again.

## How the two programs talk

Lines of JSON, one object each, on the standard input and output of
`amacs-mail`. What it has to say to a person goes to standard error, which
the editor puts in `*Messages*`. The end of its input ends it.

```
{"id": 1, "method": "messages", "params": {"account": "me@example.org", "mailbox": "INBOX"}}
{"id": 1, "result": {"messages": [...], "total": 7, "more": false}}
{"id": 2, "error": "The message is not in the mailbox any more."}
{"event": "account", "account": "me@example.org", "state": "ready"}
```

| Method | Parameters | |
|---|---|---|
| `start` | `accounts` | Take these accounts, and connect to each. `account` events follow, and `mailboxes` for each that works |
| `mailboxes` | `account` | Ask the server again: a `mailboxes` event follows |
| `messages` | `account`, `mailbox`, `count`?, `before`? | The newest messages of a mailbox, or those before the one with the uid `before`. The result has `messages`, the newest first, `total`, and `more`, whether there are earlier ones |
| `message` | `account`, `mailbox`, `uid` | One message with its text |
| `flag` | `account`, `mailbox`, `uids`, `seen`?, `flagged`?, `answered`? | Say of messages that they are read or not, starred or not, answered or not. What is left out stays. With `seen`, a `mailboxes` event follows |
| `send` | `account`, `from`, `to`, `cc`?, `bcc`?, `subject`, `text`, `attachments`?, `in_reply_to`?, `references`?, `answers`? | Send a message. `from`, `to`, `cc` and `bcc` are as a header has them; `attachments` are paths; `answers` is the `mailbox` and `uid` of the message that it answers, which is then marked. The result has `message_id` and `note`: what did not go well after the message was sent, or null |
| `draft` | as `send` | Put the message into the mailbox for drafts. It needs nobody that it is to |
| `move` | `account`, `mailbox`, `uids`, `to` | Move messages to the mailbox with the id `to`. A `mailboxes` event follows |

An account of `start`: `address`, `host`, `port`, `security` (`starttls`,
`tls` or `none`), `user`, `password`, `certificate` or null, `smtp` (`host`,
`port`, `security`) or null, and `save_sent`, true unless said.

| Event | Fields | |
|---|---|---|
| `account` | `account`, `state`, `message`? | `connecting`, `ready` or `error`, with why |
| `mailboxes` | `account`, `mailboxes` | All the mailboxes of the account |
| `new-mail` | `account`, `mailbox`, `messages` | Messages that came while the program ran, the newest first, as a list has them |

A mailbox: `id`, the name as the server has it, which requests name it by;
`name`, its last part, for people; `path`, the names of the mailboxes that
it is in; `role`, where the server says what it is for (`inbox`, `sent`,
`drafts`, `trash`, `junk`, `archive`, `flagged`, `all`); `selectable`,
whether it holds messages; `messages` and `unseen`.

A message of a list: `uid`, `subject`, `from`, `to` and `cc` (each a list
of `name`? and `address`), `date` (seconds since 1970: when it says that it
was written, or else when the server got it), `size`, `seen`, `flagged`,
`answered`, `draft`, `reply_to` (who an answer goes to, if the message
says), `message_id`, and `references`, the ids of the messages that it
answers, the first of the talk first.

A whole message has the same, and `text`, `html` (whether it has a part in
HTML: of a message that is HTML only, `text` is the text of that),
`attachments` (`name`, `kind`, `size`) and `file`, where it is in the cache.

Some finer points of what `amacs-mail` does:

- To read, a mailbox is opened to read only (`EXAMINE`), and a message is
  fetched without the server noting it (`BODY.PEEK`). Only `flag` and
  `move` open one to change it, and change what they say and no more.
- `move` is the server's `MOVE`. A server without it gets a copy, the
  old messages marked as deleted, and those removed by their uids, which
  needs `UIDPLUS`; a server with neither cannot move.
- A second connection for each account waits in the inbox (`IDLE`) and
  says to the server every nine minutes that it still waits. When the
  server says that something happened, the program asks what the inbox
  has now, tells of the messages with a new uid, and tells the mailboxes
  anew. A connection that fails is made again, after five seconds at
  first and five minutes at most. Other mailboxes are not watched: `g`
  asks for them.
- One connection for each account, made when it is first needed. A
  connection that the server closed is made again, once, for the request
  that found it gone.
- A uid names a message of a mailbox for as long as the mailbox has its
  `UIDVALIDITY`. The cache is keyed by both, and what is kept under another
  validity is removed when the mailbox is opened.
- The names of mailboxes are decoded from IMAP's UTF-7 for `name` and
  `path`; `id` is as the server wrote it.
- A message is sent on a connection of its own, made for it: SMTP with a
  login by name and password (`AUTH PLAIN`), and never without TLS unless
  the account says `none`. The certificate that the account names is
  believed there too. What the server is told of this computer is
  `[127.0.0.1]`, and the id of a message is made from the time and ends in
  the domain of the address that it is from: the name of the computer is
  in neither.
- Who is after `Bcc` is told to the server and not written into the
  message; a draft keeps them.
- After the server has taken a message, what follows cannot fail the
  sending: if the copy for the sent mail or the mark on the answered
  message does not work, the result says so in `note`, and the editor
  says it. The message is not sent again for that.
- Requests run beside each other; those of one account take their turns.
