# Using termpost from an AI agent

termpost reads Apple Mail and Apple Calendar locally and acts through
Mail.app, so you never handle passwords or OAuth: whatever accounts Mail.app
has, you can use. Every command prints JSON on stdout. On failure it prints
`{"error": "..."}` on stderr and exits 1. `termpost --help` lists everything.

## Read

```sh
termpost list --unread --limit 20          # newest first; also --inbox --flagged --sent --all
termpost list --mailbox "Work/Inbox"        # "Account/Path", a name, or an ID from `termpost mailboxes`
termpost search "budget meeting" --limit 10 # sender, subject and preview, across all mailboxes
termpost read 123456                        # headers + plain-text body + attachment names
termpost read 123456 --thread               # the whole conversation, oldest first
termpost accounts                           # which addresses you can send from
```

Message `id`s are stable; use them for `read`, `--reply`, `mark`.

## Write

Draft first when the user hasn't explicitly asked you to send:

```sh
termpost draft --to "Ada <ada@example.com>" --subject "Notes" --body-file /tmp/body.txt
termpost draft --reply 123456 --body "Thanks, Thursday works."   # recipients, Re: subject, quote filled in
```

The user can review and send drafts from the termpost TUI (`<Space>d`).
`--open` puts the draft in a Mail.app compose window instead.

Drafts the user saved in Mail.app (on any device) work too:

```sh
termpost drafts                         # termpost drafts ("draft": path) and Mail drafts ("id")
termpost draft --draft 123456           # copy Mail draft 123456 into an editable file
termpost send --draft 123456 --wait     # send a Mail draft as it is
termpost send --draft ~/…/drafts/x.eml  # send a termpost draft file (after editing it)
```

A Mail draft that is sent this way is removed from its Drafts folder.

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
* termpost pastes the text into Mail's own compose window, so Mail.app
  flashes to the front for about half a second when a message goes out.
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

## Etiquette

* Confirm recipients and content with the user before `send` unless they
  told you to send. Prefer `draft` when unsure.
* Don't send to addresses you haven't seen in the user's mail or instructions.
* After sending, report the `queued` id so the user can `termpost cancel` it
  during the undo window.
