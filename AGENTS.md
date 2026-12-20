# Using termpost from an AI agent

termpost reads Apple Mail and Apple Calendar locally and acts through
Mail.app, so you never handle passwords or OAuth: whatever accounts Mail.app
has, you can use. Every command prints JSON on stdout. On failure it prints
`{"error": "..."}` on stderr and exits 1. `termpost --help` lists everything.

## Read

```sh
termpost list --unread --limit 20          # newest first; also --inbox --flagged --sent --all
termpost list --mailbox "Work/Inbox"        # "Account/Path", a name, or an ID from `termpost mailboxes`
termpost list --attachments --limit 20     # only messages with attachments (any of the above)
termpost search "budget meeting" --limit 10 # sender, subject and preview, across all mailboxes
termpost read 123456                        # headers + plain-text body + attachment names
termpost read 123456 --thread               # the whole conversation, oldest first
termpost save 123456                        # its attachments into ~/Downloads ("saved": paths)
termpost save 123456 --name a.pdf --to /tmp # one attachment, somewhere else
termpost accounts                           # which addresses you can send from
```

Message `id`s are stable; use them for `read`, `--reply`, `mark`.

## Write

Draft first when the user hasn't explicitly asked you to send:

```sh
termpost draft --to "Ada <ada@example.com>" --subject "Notes" --body-file /tmp/body.txt
termpost draft --reply 123456 --body "Thanks, Thursday works."   # recipients, Re: subject, quote filled in
termpost draft --reply-all 123456 --cc "Amy <amy@example.com>" --body-file /tmp/b.txt --save-to-mail
```

By default a draft is a termpost file the user can review and send from the
TUI (`<Space>d`). `--save-to-mail` puts it in Mail's Drafts folder instead
(in the background, no window) and returns its Mail `id`, which
`termpost send --draft <id>` sends. `--open` opens it in a Mail compose window.

With `--reply`, `--reply-all` or `--forward`, `--to` and `--cc` **add** to the
recipients filled in from the original (an address already there is not
repeated). `--replace-to` / `--replace-cc` replace that list instead
(`--replace-cc` alone empties the Cc). The JSON result lists `to`, `cc` and
`bcc` separately; check them before sending.

Drafts the user saved in Mail.app (on any device) work too:

```sh
termpost drafts                         # termpost drafts ("draft": path) and Mail drafts ("id")
termpost draft --draft 123456           # copy Mail draft 123456 into an editable file
termpost send --draft 123456 --wait     # send a Mail draft as it is
termpost send --draft ~/…/drafts/x.eml  # send a termpost draft file (after editing it)
termpost draft --reply-all 123 --body-file b.txt --save-to-mail --replace 104868  # save anew, drop the old one
termpost delete-draft 104868            # a Mail draft to Trash (or a termpost draft file by path)
```

A Mail draft that is sent this way is removed from its Drafts folder. To
revise a draft you saved with `--save-to-mail`, save the new version with
`--replace OLD_ID` so the stale one doesn't stay behind; the result's
`replaced` is the old id (`replace_error` if it couldn't be removed).
`delete-draft` only acts on messages in a Drafts mailbox. Both wait (up to
10 s) until Mail's index has caught up, so `drafts` right after is accurate;
if it hadn't, `delete-draft` returns `"gone_from_drafts": false` and
`--replace` a `replace_note`.

### What became of a draft you saved to Mail

The user often sends, edits or deletes a draft in Mail.app (or on their
phone) after you saved it. Mail then drops that ID from its index, so
`termpost read ID` alone can't tell "still waiting" from "sent an hour ago".
termpost remembers every draft saved with `--save-to-mail` (the result has
`"tracked": true`) and works out what became of it:

```sh
termpost draft-status 105241            # one or more IDs; none = all from the last 30 days
termpost drafts                         # also lists ones saved in the last 7 days that are gone (--all: every one)
```

Each has a `status` and a `note` that says it in words:

* `live`: still in Drafts as saved. If Mail saved it again under a new ID,
  `current_id` is that ID: use it for `send --draft`.
* `edited`: still in Drafts, but the user changed it (`current_id`, and
  `changes`, below).
* `sent`: `sent_id` and `sent_at`. `matched_by` is `message-id` (certain) or
  `thread` (same subject and conversation, a recipient in common: almost
  always right, but the user could have written a separate reply).
* `replaced`: you saved a newer version with `--replace` (`replaced_by`).
* `trashed` (in Trash, `trash_id`) or `deleted` (gone, and nothing sent
  matches it).

`changes` compares the draft now, or the message as sent, with what you
saved: `to_added`, `to_removed`, `cc_added`, `cc_removed` and `body_changed`.
A dropped Cc on a sent message shows up there. `read` on a tracked draft's
old ID fails with the same explanation ("no message with ID 105241: draft
105241 was sent as 105244 at 2026-12-20 08:15"). Only a draft that is
`live` or `edited` is still pending; report the others as done, not
"waiting for your OK". Drafts saved by older termpost versions, and drafts the
user started in Mail, aren't tracked: for those, `draft-status` says
`"tracked": false`, and you can search Sent by subject.

When the user opens a Mail draft in the TUI, termpost works on a copy (a
termpost draft with `"mail_draft": <id>`). In `drafts`, each termpost draft
has a `status`:

* `local`: a termpost draft of its own.
* `live`: a copy of a Mail draft that is still in Drafts.
* `replaced`: that Mail draft was replaced with `--replace`
  (`replaced_by` is the newer id).
* `sent`: the Mail draft is gone and a message with this subject was sent
  since (`sent_id`).
* `orphaned`: the Mail draft is gone for another reason.

The last three are out of date, and their `note` says why. Don't report them
as pending, and don't send them: `send --draft PATH` refuses an out-of-date
copy unless you add `--force`, and the TUI asks twice. `open_in_termpost`
(a pid) means the user has it open in the compose pane; `delete-draft PATH`
refuses then, because the pane would save it again.

Send:

```sh
termpost send --reply 123456 --body "Confirmed, see you then." --wait
termpost send --to a@example.com --cc b@example.com --subject "Report" \
              --body - --attach ~/Documents/report.pdf  < body.txt
```

* A send waits in the outbox for the user's Mail.app **Undo send delay**
  (or `send_delay` in config). Until then `termpost cancel <id>` stops it, and
  the TUI shows a countdown with `u` to undo. The JSON result includes
  `queued` (the id) and `sends_at`.
* `--wait` blocks until Mail.app has sent it and reports `"status": "sent"`
  or `"failed"` with an `error`.
* `--at "2026-12-08 09:00"` schedules a send for later. The Mac must be
  awake then, or it goes out the next time termpost runs.
* `termpost outbox` lists queued, sending and failed messages.
* Replies come from the address the original was sent to. Use `--from` to
  override, and `--no-quote` / `--no-signature` to skip the quote or signature.
* Bodies are plain text. Literal `\n` in `--body` becomes a newline. For
  longer text prefer `--body-file` or `--body -` with stdin.
* termpost types the text into Mail's own compose window in the background
  (Mail is not brought to the front and the clipboard is not touched).
  Replies use Mail's own quote of the original, so the quote in a termpost
  draft file is only for reference: edits to it are not sent.

## Calendar

```sh
termpost events                               # next 7 days
termpost events --from 2026-12-08 --days 3
termpost calendars                            # names for --calendar; "default": true marks the default
termpost event add --title "1:1 with Ada" --start "tomorrow 3pm" --end "tomorrow 3:30pm" \
                   --calendar "Work" --location "Room 220" --alerts 10m
termpost event delete <id> [--occurrence <ts>] [--future]   # ids and occurrences come from `events`
```

An event with a video call has `"meeting": {"service": "Zoom", "url": …}`:
the join link found among the URL, location and notes (Safe Links unwrapped),
so you don't have to pick it out of the invite text.

## Messages (iMessage, SMS)

```sh
termpost chats --unread                        # conversations, newest first ("id", "name", "people")
termpost texts "Ada Lovelace" --limit 30       # a chat's messages, oldest first (CHAT: id, name or number)
termpost texts "any;-;+15550100" --mark-read   # ...and mark it read
termpost text --to "Ada Lovelace" --body "On my way"         # sends at once
termpost text --to "+1 555 0100" --body "Hi" --file ~/a.pdf  # a number not yet in `chats` works too
termpost react "Ada Lovelace" --message <guid> --with heart  # guids come from `texts`
termpost chat read "Ada Lovelace"              # or: chat unread
termpost chat edit "Ada Lovelace" --message <guid> --body "Thursday, not Tuesday"   # yours, within 15 min
termpost chat unsend "Ada Lovelace" --message <guid>        # yours, within 2 min
termpost chat save "Ada Lovelace" --message <guid> --to /tmp  # its attachments ("saved": paths)
termpost chat delete "Ada Lovelace"            # after a 10 s undo delay ("queued": id)
termpost chat cancel <id>                      # stop it until then; `chat deletes` lists pending ones
```

* A text goes out **immediately**: there is no outbox and no undo delay.
  Always show the user the recipient and the exact text first, unless they
  told you to send it.
* `texts` doesn't mark anything read unless you pass `--mark-read` (the
  sender may see a read receipt).
* `react` with the same tapback again removes it.
* `chat delete` waits out the same undo delay as `dd` in the TUI
  (`messages_delete_delay`, 10 s); report the `queued` id so the user can
  `termpost chat cancel` it. Messages then keeps the conversation in Recently
  Deleted for 30 days. Ask before deleting; `--now` skips the delay.
* Reactions, edits, unsending, read/unread and deleting go through Messages'
  own window while it stays hidden, and need Accessibility permission for the
  terminal. If termpost says the window isn't ready, ask the user to open
  Messages once and hide it again (⌘H).

## Etiquette

* Confirm recipients and content with the user before `send` unless they
  told you to send. Prefer `draft` when unsure.
* Don't send to addresses or numbers you haven't seen in the user's mail,
  messages or instructions.
* After sending, report the `queued` id so the user can `termpost cancel` it
  during the undo window.
