# termpost

A fast, vim-flavoured terminal client for **Apple Mail** and **Apple
Calendar** on macOS, with a JSON command line that AI agents can use.

![Reading mail in termpost: moving through the inbox, opening a conversation, unfolding quotes, flagging and archiving](docs/media/mail.gif)

<sub>All recordings use `termpost demo`, a sandbox with made-up mail and events (see [Try it](#try-it-without-your-mail)).</sub>

```sh
curl -fsSL https://raw.githubusercontent.com/matthewgson/termpost/main/install.sh | sh
termpost demo   # look around with made-up mail first
```

Mail.app and Calendar.app keep running in the background and handle your
accounts, sign-in and sync. termpost reads their local data directly and
asks Mail.app to perform actions. So any account Mail.app can use works
here too, including university and company Microsoft 365 tenants that block
third-party mail clients. termpost never sees a password or an OAuth token.

| | |
|---|---|
| Reading mail | Mail's own SQLite index and `.emlx` files, read-only, in milliseconds |
| Mail actions | Mail.app via JavaScript for Automation (send, reply, archive, flag, move…), in the background |
| Calendar | EventKit through a small Swift helper embedded in the binary |
| Writing | your `$EDITOR` (Neovim): drafts are plain-text files with headers |

* **Looks like Apple Mail**: a sidebar with Favorites and accounts, a
  three-line message list, and conversations with folded quotes.
* **Looks like Apple Calendar**: Day, Week, Month, Year and Agenda views,
  a mini-month, calendar colours and a red now-line.
* **Feels like Neovim**: `hjkl`, counts, `gg`/`G`, `dd`, `za`, `:`
  commands, a which-key leader menu, and a lualine-style statusline.
* **Split view**: mail and calendar side by side, or the calendar in its
  own herdr pane.
* **Undo send**: a sent message waits as long as Mail's "Undo send delay"
  setting. Press `u`, or run `termpost cancel ID`, to take it back.
* **23 colour schemes**, previewed live as you browse them.
* **Fast**: about 5 ms to the first frame and a third of a millisecond per
  keypress. Searching all of a 28k-message mailbox takes about 4 ms. See
  [Speed](#speed).

## See it in action

**Reply in your editor, with undo send.** `r` opens the reply in Neovim (or
your `$EDITOR`). After `:wq`, `y` sends it. The message waits out Mail's undo
delay, and `u` takes it back.

![Replying: the draft opens in Neovim, y sends, the statusline counts down, and the reply joins the conversation](docs/media/reply.gif)

**Search.** `/` filters the list as you type. `<Space>/` searches every
account and folder at once.

![Filtering the inbox, then searching all mail for an itinerary](docs/media/search.gif)

**Calendar.** Day, Week, Month, Year and Agenda views, event details, and new
events written as a short text file.

![Switching calendar views, opening an event's details, and creating an event in Neovim](docs/media/calendar.gif)

**Split view and themes.** Mail and calendar side by side. `<C-h>`/`<C-l>`
move between panes, and the focused pane is drawn in the accent colour.
`<Space>t` previews 23 colour schemes as you scroll.

![Split view with mail and calendar, moving focus between panes, then previewing themes](docs/media/split.gif)

**For scripts and AI agents.** Every command prints JSON. Sends from the
command line wait in the same outbox, so you can cancel an agent's message.

![Listing unread mail as JSON, reading a message, sending a reply and cancelling it, listing events](docs/media/agent.gif)

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/matthewgson/termpost/main/install.sh | sh
```

On Apple Silicon this downloads the latest release into `~/.local/bin`
(set `TERMPOST_DIR` to put it elsewhere). On Intel Macs it builds from
source, which needs Rust and the Xcode command line tools. Run the same line
again to update.

Or build it yourself with `cargo install --git https://github.com/matthewgson/termpost`
(macOS 14+, Rust 1.98+, Xcode command line tools for `swiftc`).

Either way you need macOS 14+ and Mail.app set up with your accounts.

On first run, macOS asks for some permissions:

* **Full Disk Access** for your terminal app (System Settings → Privacy &
  Security), so termpost can read Mail's database.
* **Calendars**: allow it when prompted.
* **Automation → Mail**: allow your terminal to control Mail when prompted
  (needed for actions and sending).

Mail.app must be running for sync and sending. It can be hidden.

## Run

```sh
termpost          # mail + calendar side by side if the terminal is wide
termpost mail     # mail only
termpost cal      # calendar only
termpost split    # force split view
termpost herdr    # mail here, calendar in a new herdr pane on the right
```

### Try it without your mail

```sh
termpost demo          # or: termpost demo mail | cal | split
```

`termpost demo` builds a sandbox in your temp folder with made-up mail,
conversations, drafts and calendar events, and runs termpost on it. It doesn't
read Mail.app or Calendar.app and needs no permissions. Sending, archiving and
new events work inside the sandbox. CLI commands work too:
`termpost demo list --unread`.

Inside the app, `?` shows every key and `<Space>` opens the leader menu.
`gt` cycles the Mail, Calendar and Split tabs, and `<C-h>`/`<C-l>` move
between panes.

## Keys (highlights)

**Mail**: `j/k` move · `l`/`Enter` open conversation · `r` reply · `R` reply
all · `f` forward · `c` compose · `e` archive · `dd` delete · `s` flag · `u`
read/unread · `m` move · `!` junk · `/` filter · `<Space>/` search all mail ·
`A` attachments · `gx` open HTML in browser · `O` open in Mail.app · `ga`
create an event from the message · `gi gu gf gs gd` jump to inboxes / unread /
flagged / sent / drafts · `zt` toggle conversations.

**Reader**: `j/k` scroll · `J/K` next/previous message in the conversation ·
`za` show/hide quoted text · `h`/`q` back.

**Calendar**: `1-5` (or `D W M Y A`) day / week / month / year / agenda ·
`h/l` day · `j/k` time (or week) · `H/L` previous/next period · `t` today ·
`Tab` cycle events · `Enter`/`K` details · `o` new event · `O` new all-day ·
`e` edit · `dd` delete · `<Space>C` show/hide calendars.

**Commands**: `:compose [to]`, `:search <text>`, `:mb <mailbox>`, `:view
week`, `:goto 2026-12-25`, `:event <title>`, `:theme [name]`, `:outbox`,
`:herdr`, `:config`, `:q`.

## Themes

`<Space>t` (or `:theme`) opens the theme list. The UI previews each theme as
you move through the list. `Enter` keeps the highlighted theme and saves it
to your config, and `Esc` puts the old one back. `:theme nord` switches to a
theme directly.

gruvbox · gruvbox-light · tokyonight (night, storm, moon, day) · catppuccin
(mocha, macchiato, frappé, latte) · kanagawa (wave, dragon) · rose-pine
(main, moon, dawn) · nord · everforest · onedark · dracula · nightfox ·
github-dark · solarized (dark, light)

`transparent = true` in the config lets your terminal's background show
through.

## Composing

`c`, `r`, `R`, `f` open a draft in your editor:

```
From: Your Name <you@example.edu>
To: Someone <someone@example.edu>
Cc:
Bcc:
Subject: Re: …
Attach: ~/Documents/report.pdf

Your message…

On …, Someone wrote:
> …
```

After you save and quit the editor, choose what happens next:

| Key | Action |
|---|---|
| `y` | send |
| `e` | edit again |
| `m` | open in Mail.app (for rich formatting) |
| `p` | postpone (resume with `<Space>d`) |
| `D` | discard |

Drafts you saved in Mail.app (on the Mac, iPhone or the web) are listed under
`<Space>d` too. `Enter` on a message in a Drafts mailbox does the same thing:
it opens the draft in your editor. When you send it, the Mail.app copy is
deleted.

The quoted original below your text is for reference. Mail.app adds its own
quote of the original when the message is sent, so edits to the quote are not
kept.

In Neovim, `<C-x><C-k>` completes addresses of people you've emailed.

When you send, the message waits in termpost's outbox for the delay set in
Mail.app's Settings → Composing → **Undo send delay** (10 s by default).
`send_delay` in the config overrides it. The statusline counts down, and `u`
cancels the send and reopens the draft. `:outbox` lists anything queued or
failed.

To send, termpost opens Mail's own compose window, pastes your text, checks
that it arrived intact, and sends it. Mail comes to the front for about half a
second and then focus returns to your terminal. This is what makes the message
look hand-written to recipients. If a script sets a message's text instead,
Mail wraps it in a hidden quote block, so it looks quoted in other mail apps
(Apple bug FB11734014). If the paste can't be verified, for example because
you typed into Mail at that moment, termpost discards that window and sends
with the scripted method. `send_method = "script"` makes it never bring Mail
forward. This needs Accessibility permission for your terminal (System
Settings → Privacy & Security → Accessibility).

Events are edited the same way, with `Title:`, `Calendar:`, `Start:`,
`End:`, `All-day:`, `Location:`, `URL:` and `Alerts:` headers, then notes.

## Command line and AI agents

Every command prints JSON, so scripts and AI agents (Claude Code, Codex,
…) can read, draft and send mail and manage the calendar. They use your
Mail.app accounts, with no tokens and no extra sign-in.

```sh
termpost list --unread --limit 20
termpost search "budget meeting"
termpost read 123456 --thread
termpost draft --reply 123456 --body "Thanks, Thursday works."
termpost drafts                       # termpost's and Mail.app's drafts
termpost send --draft 123456          # send a draft saved in Mail.app
termpost send --to ada@example.com --subject "Report" --body-file body.txt --attach report.pdf
termpost outbox                       # queued / failed
termpost cancel 3fa9c1                # within the undo delay
termpost events --days 3
termpost event add --title "1:1" --start "tomorrow 3pm" --end "tomorrow 3:30pm"
```

Sends from the command line go through the same outbox and the same undo
delay as the TUI, so you can cancel an agent's message before it leaves.
`termpost --help` has the full reference, and [AGENTS.md](AGENTS.md) (also
printed by `termpost agent-guide`) is a short guide written for agents.

## Speed

termpost reads Mail's local database instead of asking Mail.app for each
message, so it doesn't wait on the app.

**Using the app.** Measured with `termpost bench` on a 28,003-message mailbox:

| | termpost |
|---|---|
| Start-up, to the first frame | 5 ms |
| Keypress, including the redraw | 0.33 ms |
| Search all mailboxes | 4 ms |
| Open a conversation | 42 ms |
| Calendar: this week's events on screen | 130 ms |

**Scripts and AI agents.** Without termpost, a script has to ask Mail.app
through AppleScript or JavaScript for Automation. Each termpost command below
is a new process, start-up included.

| Task | termpost | Mail.app scripting | Faster |
|---|---|---|---|
| List the unread messages in the inbox | 13 ms | 4.0 s | ~300× |
| Read the newest message | 9 ms | 127 ms | ~14× |
| Find “meeting” in subjects (termpost: all mailboxes; Mail: inbox only) | 12 ms | gave up after 120 s | > 10,000× |

Medians on an Apple M2 Max with macOS 26. Mail.app's search box is much
faster than its scripting interface; the second table is about what scripts
can use. Run [`demo/bench.py`](demo/bench.py) to measure on your Mac.
`--launch` adds how long Mail.app and Calendar.app take to open.

## Config

`~/.config/termpost/config.toml`; see [`config.example.toml`](config.example.toml).
`:config` opens it.

## Limits

* macOS only, because it is built on Apple Mail and Calendar.
* A message's body shows only after Mail.app has downloaded it. `O` opens
  it in Mail.app otherwise.
* Messages are sent as plain text. Use `m` at the send prompt to finish one
  in Mail.app when you need rich formatting.
* Sending briefly brings Mail.app to the front (see Composing).
* `--no-quote` on the command line only affects the draft file. Mail.app
  still quotes the original in replies if "Include original message text"
  is on in its settings.
* EventKit can't invite attendees or send RSVPs. Invitations show everyone's
  status, and you reply in Mail.app or Calendar.app.
* Mail's database is Apple's private format and may change with macOS
  updates.

## License

MIT — see [LICENSE](LICENSE).
