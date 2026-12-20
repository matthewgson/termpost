# termpost

A fast, vim-flavoured terminal client for **Apple Mail**, **Apple
Calendar** and **Apple Messages** on macOS, with a JSON command line that AI
agents can use.

![Reading mail in termpost: moving through the inbox, opening a conversation, unfolding quotes, flagging, archiving and deleting, and undoing both with u](docs/media/mail.gif)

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
| Messages | Messages' own `chat.db`, read-only; sending through Messages.app, and reactions, edits, unsending and read state through its accessibility interface, with Messages.app kept hidden |
| Writing | a built-in vim-style compose pane; drafts are plain-text files with headers |

* **Looks like Apple Mail**: a sidebar with Favorites and accounts, a
  three-line message list, and conversations with folded quotes.
* **Looks like Apple Calendar**: Day, Week, Month, Year and Agenda views,
  a mini-month, calendar colours and a red now-line. `Enter` on a Zoom,
  Teams, Meet or Webex event joins the call.
* **Feels like Neovim**: `hjkl`, counts, `gg`/`G`, `dd`, `za`, `:`
  commands in a LazyVim-style popup with completion (`Tab`) and history
  (`Up`), a LazyVim-style which-key menu for `<Space>`, `g`, `z` and
  `<C-w>`, a lualine-style statusline, and flash.nvim-style `s` jumps
  in the compose pane and when copying from a message.
  `cmdline_popup = false` puts the command line back on the bottom row.
* **Messages**: iMessage, SMS and RCS conversations with contact names,
  reactions, replies, attachments and read receipts. Send text and files,
  react with a tapback, edit or unsend your own messages, and mark chats
  read or unread, while Messages.app stays hidden.
* **Split view**: mail and calendar side by side, or the calendar in its
  own herdr pane.
* **Undo**: `u` takes back a delete, archive, move, junk, flag or read
  change, several steps back. A sent message waits as long as Mail's "Undo
  send delay" setting, and `u` (or `termpost cancel ID`) stops it too.
* **Attachments up front**: a paperclip and the file name in the list, an
  "Attachments" filter for any mailbox, and every file of a conversation
  listed at the top, one key from your Downloads folder.
* **23 colour schemes**, previewed live as you browse them ([see them all](#themes)).
* **Fast**: about 5 ms to the first frame and a third of a millisecond per
  keypress. Searching all of a 28k-message mailbox takes about 4 ms. See
  [Speed](#speed).

## See it in action

**Reply in the compose pane, with undo send.** `r` opens the reply in a pane
beside the conversation, where you write with vim keys (it opens in Normal
mode). After `:wq`, `y` sends it. The message waits out Mail's undo delay,
and `u` takes it back.

![Replying: the draft opens in the compose pane, y sends, the statusline counts down, and the reply joins the conversation](docs/media/reply.gif)

**Attachments.** Messages with files show a paperclip, the count and the
first file's name. `gA` (or "Attachments" in the sidebar) keeps only those,
in All Inboxes or any single mailbox. A conversation lists all its files on
top, with who sent each one; `Enter` opens a file and `D` saves it to
Downloads, fetching it through Mail if it isn't downloaded yet.

![The paperclip in the message list, the attachments filter, a conversation's files, and saving one to Downloads](docs/media/attachments.gif)

**Search.** `/` filters the list as you type. `<Space>/` searches every
account and folder at once.

![Filtering the inbox, then searching all mail for an itinerary](docs/media/search.gif)

**Calendar.** Day, Week, Month, Year and Agenda views, event details, and new
events written in the compose pane as a few `Field: value` lines.

![Switching calendar views, opening an event's details, and creating an event in the compose pane](docs/media/calendar.gif)

**Split view, commands and themes.** Mail and calendar side by side.
`<C-h>`/`<C-l>` move between panes, and the focused pane is drawn in the
accent colour. `:` opens a command popup where `Tab` completes commands and
their arguments, and `<Space>` shows every leader key in a which-key menu.
`<Space>t` previews 23 colour schemes as you scroll. To quit, press `<Space>qq` (or
`:q`, `ZZ`); `q` alone doesn't quit, so a stray keypress can't close
termpost.

![Split view with mail and calendar, moving focus between panes, the command popup completing a theme name, the which-key leader menu, then previewing themes](docs/media/split.gif)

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
all · `f` forward · `w` write a new message · `e` archive · `dd` delete · `s`
flag · `U` read/unread · `u` undo (the last delete, archive, move, junk, flag
or read change; several steps back) · `m` move · `!` junk · `/` filter · `<Space>/` search
all mail · `A` attachments · `gA` only messages with attachments (also
"Attachments" in the sidebar; works in any mailbox) · `gx` open HTML in
browser · `O` open in Mail.app · `ga` create an event from the message ·
`gi gu gf gs gd` jump to inboxes / unread / flagged / sent / drafts · `zt`
toggle conversations · `c` calendar only.

Messages with attachments show a coloured paperclip (with the number of
files) and the first file's name at the start of the preview.

**Reader**: `j/k` scroll · `J/K` next/previous message in the conversation ·
`za` show/hide quoted text · `h`/`q` back.

**Copying text**: `v` in the reader shows a cursor. Move it to where the
text starts with `h j k l w b e 0 ^ $ { } gg G` and the page keys, or click
there, then press `v` again to select (or `V` for whole lines). `o` jumps to
the other end of the selection and `ip` takes the whole paragraph; `s`
jumps like flash.nvim (type a letter or two, then the label). `y` copies
it to the system clipboard and leaves the cursor at its start; `Esc` goes
back to the cursor, and `Esc` again leaves. Dragging with the mouse selects too, and
the selection is copied when you let go, as with a terminal's own selection.
termpost captures the mouse, so the terminal can't select by itself; most
terminals (Ghostty included) still do their own selection with `Shift` held
down.

**Links**: links are highlighted in the text, HTML mail included, and a click
opens one in your browser. Without a mouse (or inside tmux), `Tab`/`Shift-Tab`
move between the links of the open conversation and the statusline shows
where the chosen one goes; `Enter` (or `o`, `gx`) opens it, `Y` copies it,
`Esc` clears the choice. `gl` lists every link to pick from. Outlook Safe
Links are shown as their real destination but opened through Safe Links;
`mailto:` links start a new message in termpost.

**Attachments**: each message shows its attachments right under its header,
and a conversation with several messages lists them all at the top, with who
sent each one and when. Click a name to open it, or the download button next
to it to save it to your Downloads folder (`download_dir` in the config).
From the keyboard, `Tab` in the message list goes to the reader with the
first attachment chosen; `]a` / `[a` move between attachments (skipping
links) and `Tab` in the reader cycles through links and attachments. `Enter`
opens the chosen attachment in its app (also in a draft, where `Enter`
otherwise continues writing) and `D` saves it; `D` with nothing chosen saves
every attachment in the conversation. `A` lists them (`Enter` opens, `Ctrl-S`
saves). Attachments Mail hasn't downloaded yet ("on server") are fetched
through Mail in the background. A file that is already in Downloads is not
saved twice; a different file with the same name gets ` (1)` added.

**Calendar**: `1-5` (or `D W M Y A`) day / week / month / year / agenda ·
`h/l` day · `j/k` time (or week; with an event chosen, the slot just after
or before it) · `H/L` previous/next period · `t` today ·
`Tab` cycle events · `K` details · `o` new event · `O` new all-day ·
`e` edit · `dd` delete · `<Space>C` show/hide calendars.

Events with a video call show 󰕧 and the service. `Enter` on one joins it:
termpost finds the join link among the invite's links (unwrapping Outlook
Safe Links) and opens Zoom and Teams meetings straight in their app when it
is installed (`meetings_in_app = false` for the browser), the others in the
browser. On an event without a call, `Enter` shows the details. `gx` opens
the event's meeting or link, and `<Space>j`, from any tab, joins the meeting
that is on now (from 15 minutes before it starts).

**Messages** (`<Space>i`, `gt`, or `termpost messages`): `j/k` chats ·
`l`/`Enter` open · `i` write (`Enter` sends, `Alt-Enter` new line) · `w` new
message · in a conversation, `j/k` choose a message, then `t` react · `e`
edit · `u` unsend · `Enter`/`D` open or save its attachment · `U` read/unread
· `/` filter · `dd` delete a conversation (`u` takes it back for 10 s;
then it is in Messages' Recently Deleted for 30 days) · `:attach <file>` send a file.

**Commands**: `:compose [to]`, `:search <text>`, `:mb <mailbox>`, `:view
week`, `:goto 2026-12-25`, `:event <title>`, `:theme [name]`, `:outbox`,
`:herdr`, `:config`, `:q`.

## Themes

`<Space>t` (or `:theme`) opens the theme list. The UI previews each theme as
you move through the list. `Enter` keeps the highlighted theme and saves it
to your config, and `Esc` puts the old one back. `:theme nord` switches to a
theme directly.

All 23, on the same demo mailbox (click one for the full size):

<table>
<tr>
<td align="center"><a href="docs/media/themes/gruvbox.png"><img src="docs/media/themes/gruvbox.png" alt="termpost in the gruvbox theme" width="290"></a><br><code>gruvbox</code> <sub>dark, warm retro</sub></td>
<td align="center"><a href="docs/media/themes/gruvbox-light.png"><img src="docs/media/themes/gruvbox-light.png" alt="termpost in the gruvbox-light theme" width="290"></a><br><code>gruvbox-light</code> <sub>light, warm retro</sub></td>
<td align="center"><a href="docs/media/themes/tokyonight.png"><img src="docs/media/themes/tokyonight.png" alt="termpost in the tokyonight theme" width="290"></a><br><code>tokyonight</code> <sub>night: deep blue</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/media/themes/tokyonight-storm.png"><img src="docs/media/themes/tokyonight-storm.png" alt="termpost in the tokyonight-storm theme" width="290"></a><br><code>tokyonight-storm</code> <sub>storm: blue-grey</sub></td>
<td align="center"><a href="docs/media/themes/tokyonight-moon.png"><img src="docs/media/themes/tokyonight-moon.png" alt="termpost in the tokyonight-moon theme" width="290"></a><br><code>tokyonight-moon</code> <sub>moon: soft violet</sub></td>
<td align="center"><a href="docs/media/themes/tokyonight-day.png"><img src="docs/media/themes/tokyonight-day.png" alt="termpost in the tokyonight-day theme" width="290"></a><br><code>tokyonight-day</code> <sub>light</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/media/themes/catppuccin.png"><img src="docs/media/themes/catppuccin.png" alt="termpost in the catppuccin theme" width="290"></a><br><code>catppuccin</code> <sub>mocha: darkest</sub></td>
<td align="center"><a href="docs/media/themes/catppuccin-macchiato.png"><img src="docs/media/themes/catppuccin-macchiato.png" alt="termpost in the catppuccin-macchiato theme" width="290"></a><br><code>catppuccin-macchiato</code> <sub>macchiato: dark</sub></td>
<td align="center"><a href="docs/media/themes/catppuccin-frappe.png"><img src="docs/media/themes/catppuccin-frappe.png" alt="termpost in the catppuccin-frappe theme" width="290"></a><br><code>catppuccin-frappe</code> <sub>frappé: muted dark</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/media/themes/catppuccin-latte.png"><img src="docs/media/themes/catppuccin-latte.png" alt="termpost in the catppuccin-latte theme" width="290"></a><br><code>catppuccin-latte</code> <sub>latte: light</sub></td>
<td align="center"><a href="docs/media/themes/kanagawa.png"><img src="docs/media/themes/kanagawa.png" alt="termpost in the kanagawa theme" width="290"></a><br><code>kanagawa</code> <sub>wave: ink and indigo</sub></td>
<td align="center"><a href="docs/media/themes/kanagawa-dragon.png"><img src="docs/media/themes/kanagawa-dragon.png" alt="termpost in the kanagawa-dragon theme" width="290"></a><br><code>kanagawa-dragon</code> <sub>dragon: dark, earthy</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/media/themes/rose-pine.png"><img src="docs/media/themes/rose-pine.png" alt="termpost in the rose-pine theme" width="290"></a><br><code>rose-pine</code> <sub>main: dark, soho vibes</sub></td>
<td align="center"><a href="docs/media/themes/rose-pine-moon.png"><img src="docs/media/themes/rose-pine-moon.png" alt="termpost in the rose-pine-moon theme" width="290"></a><br><code>rose-pine-moon</code> <sub>moon: dark violet</sub></td>
<td align="center"><a href="docs/media/themes/rose-pine-dawn.png"><img src="docs/media/themes/rose-pine-dawn.png" alt="termpost in the rose-pine-dawn theme" width="290"></a><br><code>rose-pine-dawn</code> <sub>dawn: light</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/media/themes/nord.png"><img src="docs/media/themes/nord.png" alt="termpost in the nord theme" width="290"></a><br><code>nord</code> <sub>arctic blue-grey</sub></td>
<td align="center"><a href="docs/media/themes/everforest.png"><img src="docs/media/themes/everforest.png" alt="termpost in the everforest theme" width="290"></a><br><code>everforest</code> <sub>dark, soft green</sub></td>
<td align="center"><a href="docs/media/themes/onedark.png"><img src="docs/media/themes/onedark.png" alt="termpost in the onedark theme" width="290"></a><br><code>onedark</code> <sub>Atom's classic dark</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/media/themes/dracula.png"><img src="docs/media/themes/dracula.png" alt="termpost in the dracula theme" width="290"></a><br><code>dracula</code> <sub>dark, vivid</sub></td>
<td align="center"><a href="docs/media/themes/nightfox.png"><img src="docs/media/themes/nightfox.png" alt="termpost in the nightfox theme" width="290"></a><br><code>nightfox</code> <sub>dark blue, from nightfox.nvim</sub></td>
<td align="center"><a href="docs/media/themes/github-dark.png"><img src="docs/media/themes/github-dark.png" alt="termpost in the github-dark theme" width="290"></a><br><code>github-dark</code> <sub>GitHub's dark default</sub></td>
</tr>
<tr>
<td align="center"><a href="docs/media/themes/solarized-dark.png"><img src="docs/media/themes/solarized-dark.png" alt="termpost in the solarized-dark theme" width="290"></a><br><code>solarized-dark</code> <sub>Solarized dark</sub></td>
<td align="center"><a href="docs/media/themes/solarized-light.png"><img src="docs/media/themes/solarized-light.png" alt="termpost in the solarized-light theme" width="290"></a><br><code>solarized-light</code> <sub>Solarized light</sub></td>
</tr>
</table>

<sub>Made with `python3 demo/record.py themes`.</sub>

`transparent = true` in the config lets your terminal's background show
through.

## Composing

`w` (write), `r`, `R`, `f` open a draft in the compose pane. It takes the right side
of the screen (where the calendar sits in split view), so the conversation
stays in view while you write; `<C-h>`/`<C-l>` move between them. On a narrow
terminal it fills the screen. New events (`o`) open there too, next to the
calendar.

The pane is a small vim: Normal, Insert, Replace, Visual and Visual-line
modes, counts, motions (`w b e f t % { }`…), operators with motions and text
objects (`ciw`, `dap`, `yi(`…), registers, `.`, `u`/`<C-r>`, `/` search and
`:%s/old/new/g`. `y` also copies to the macOS clipboard, and `p` pastes
what you copied in another app since; deletes stay in termpost's registers
(`yank_to_clipboard = false` keeps yanks in termpost too; `"+y` / `"+p` always
use the clipboard). `s` jumps like flash.nvim: type a letter or two of where
you want to go, and each match on screen gets a label; type the label to jump
there. It works after an operator too (`ds…` deletes up to the match) and in
visual mode (`flash = false` gives `s` back to vim's substitute). The cursor is a bar in
Insert mode and a block in Normal mode. A message opens in Normal mode
(`compose_insert = true` in the config starts new ones in Insert mode on the
To: line). `?` lists the keys.

The draft is a plain-text file with headers:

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

The headers work like form fields. In Insert mode, `Tab` completes addresses
on To/Cc/Bcc (from people you've written to or heard from), file paths on
Attach, and calendar names on an event's Calendar line. `Enter` moves to the
next field and then into the body.

`:w` saves the draft and `:q` closes the pane (a draft you never changed is
thrown away; a saved one waits under `<Space>d`). `:q!` drops unsaved
changes. `:nvim` hands the draft to your external editor. If you'd rather
always use Neovim (or your `$EDITOR`), set `inline_editor = false`.

After `:wq` (or `ZZ`), choose what happens next:

| Key | Action |
|---|---|
| `y` | send |
| `e` | edit again |
| `m` | open in Mail.app (for rich formatting) |
| `p` | postpone (resume with `<Space>d`) |
| `D` | discard |

Drafts you saved in Mail.app (on the Mac, iPhone or the web) are listed under
`<Space>d` too. `Enter` on a message in a Drafts mailbox does the same thing:
it opens the draft in the compose pane. To send a draft as it is, press `S`
on it instead (in the list or while reading it): the send popup above shows
its recipients, subject and first lines, `y` sends it and `e` still opens it
for editing. When you send it, the Mail.app copy is deleted.

`<Space>` and the other which-key menus (`g`, `z`, `d`, `[`, `]`) show what
applies where you are: the draft's `S` on a draft, the calendar's keys in the
calendar, the Messages keys in Messages.

The bottom line lists the main keys for where you are (the list, the reader,
a draft, the calendar, a Messages conversation…), and after `g`, `z` or
`<Space>` it lists the keys that can follow, before the which-key popup
opens. `key_hints = false` turns it off.

The quoted original below your text is for reference. Mail.app adds its own
quote of the original when the message is sent, so edits to the quote are not
kept.

With `inline_editor = false`, `<C-x><C-k>` in Neovim completes addresses of
people you've emailed.

When you send, the message waits in termpost's outbox for the delay set in
Mail.app's Settings → Composing → **Undo send delay** (10 s by default).
`send_delay` in the config overrides it. The statusline counts down, and `u`
cancels the send and reopens the draft. `:outbox` lists anything queued or
failed.

To send, termpost opens Mail's own compose window, types your text into it
and checks that it arrived intact, then sends it. All of this happens in the
background: Mail is hidden (as with ⌘H) while the window is open, so it is
never drawn, even under a tiling window manager; focus stays in your terminal,
the clipboard is not touched, and Mail is put back as it was afterwards. If
Mail isn't running, termpost starts it hidden. Typing into
the window is what makes the message look hand-written to recipients. If a
script sets a message's text instead, Mail wraps it in a hidden quote block,
so it looks quoted in other mail apps (Apple bug FB11734014). If the text
can't be verified, termpost discards that window and sends with the scripted
method (`send_method = "script"` always uses it). Sending needs Accessibility
permission for your terminal (System Settings → Privacy & Security →
Accessibility). Mail's Smart Quotes setting (Edit → Substitutions) applies,
just as when you type in Mail.

With a tiling window manager you can also keep Mail's windows on their own
workspace, so the compose window has nowhere to tile even for the instant
before Mail is hidden. For AeroSpace, add to `~/.aerospace.toml`:

```toml
[[on-window-detected]]
    if.app-id = 'com.apple.mail'
    run = 'move-node-to-workspace mail'
```

When you open a Mail draft here, termpost works on a copy and keeps the link.
Opening the same Mail draft again continues that copy. If the Mail draft was
replaced in the meantime (an agent's `draft --replace`), was sent, or is gone,
`<Space>d` marks the copy "out of date", and sending it takes a second `y`
after a warning that names the newer version's recipients.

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
termpost draft-status 123456          # a draft saved with --save-to-mail: live, edited, sent (as which id), deleted
termpost delete-draft 123456          # move a Mail.app draft to Trash
termpost send --to ada@example.com --subject "Report" --body-file body.txt --attach report.pdf
termpost outbox                       # queued / failed
termpost cancel 3fa9c1                # within the undo delay
termpost events --days 3
termpost event add --title "1:1" --start "tomorrow 3pm" --end "tomorrow 3:30pm"
termpost chats --unread               # Messages conversations
termpost texts "Ada Lovelace" --limit 20
termpost text --to "+1 555 0100" --body "Running 5 min late"
termpost react "Ada Lovelace" --message <guid> --with heart
termpost chat read "Ada Lovelace"     # also: unread, edit, unsend, save, delete, cancel
```

Mail sends from the command line go through the same outbox and the same
undo delay as the TUI, so you can cancel an agent's message before it leaves.
Deleting a conversation waits the same way (`termpost chat cancel ID`). Texts
go out at once, as in Messages, so AGENTS.md asks agents to confirm them first.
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
  updates. So is Messages' `chat.db`.
* Messages: termpost needs Full Disk Access for your terminal to read
  `chat.db`, and Accessibility permission for reactions, edits, unsending,
  read/unread and deleting. These work through Messages.app's own interface, so a
  future Messages update can break them.
* Messages: replying inside a thread isn't possible while Messages.app is
  hidden; replies go to the conversation. A text can't be called back once
  sent, except by unsending it within 2 minutes (iMessage only).
* Messages: reactions, edits, unsending, read/unread and deleting need
  Messages.app to have a window that has been on screen once since it
  started (it can be hidden after that). If you close Messages' window or
  restart it, open it once and hide it with ⌘H. Acting on a chat Messages
  isn't showing takes a few seconds while termpost switches to it, in the
  background.
* Chats Messages filed as junk aren't listed, as in Messages itself.

## License

MIT — see [LICENSE](LICENSE).
