# Keyboard Shortcuts

Reference for key bindings in the Grok OSS TUI. Bindings are built in and cannot currently be remapped.

---

## Input Modes

Grok has two input modes that control how you navigate the scrollback:

- **Simple mode** (default): Arrow keys for navigation, `Shift+Arrow` for turn navigation, `Space` to focus the prompt, and any letter key auto-focuses the prompt.
- **Vim mode** (opt-in): `j`/`k` for navigation, `H`/`L` for selected-turn navigation, `J`/`K` for viewport-top turn jumps (same as the timeline arrows), `h`/`l` for fold, `e`/`E` for expand/collapse, and `i`/`Tab`/`Space` to focus the prompt.

Simple mode is active by default. To switch to Vim mode, set `vim_mode = true` under `[ui]` in `~/.grok/config.toml`, or toggle it at runtime with `/vim-mode`. See [Configuration](05-configuration.md) for details.

The tables below document bindings for both modes. The "Key" column shows the Vim-mode binding, and the "Alt Key" column shows the equivalent in simple mode (arrow keys, etc.).

> **Vim-mode required**: Single-letter and `Shift+letter` bindings in the
> **Scrollback** context (`j/k`, `h/l`, `g/G`, `L/H`, `y/Y`, `o/O`, `r`,
> `x`, `e/E`, and the `i` insert-mode alt) require `[ui].vim_mode = true`
> in `~/.grok/config.toml` (or `/vim-mode` to toggle). Arrow keys, `Tab`,
> `Esc`, `Space`, `PageUp/Down`, and every `Ctrl+letter` shortcut work in
> both modes.

---

## Navigation (Scrollback Focused)

Move through conversation entries in the scrollback pane.

| Key | Alt Key | Action |
|-----|---------|--------|
| `j` | `Down` | Select next entry |
| `k` | `Up` | Select previous entry |
| `⇧L` | `Shift+Right` | Jump to next turn (user prompt) |
| `⇧H` | `Shift+Left` | Jump to previous turn (user prompt) |
| `⇧J` | | Jump to next turn at viewport top |
| `⇧K` | | Jump to previous turn at viewport top |
| `g` | | Go to top of scrollback |
| `⇧G` | | Go to bottom of scrollback |
| `Ctrl+K` | | Scroll up one line (without changing selection) |
| `Ctrl+J` | | Scroll down one line (without changing selection) |
| `PageUp` | | Scroll up one page (selection moves to the top of the viewport) |
| `PageDown` | | Scroll down one page (selection moves to the bottom of the viewport) |
| `Ctrl+U` | | Scroll up half page |
| `Ctrl+D` (`Shift+D` in VSCode) | | Scroll down half page |

`PageUp` and `PageDown` also scroll the conversation while the ordinary prompt
is focused, without moving focus or changing the draft. An active prompt
history, `@` file search, slash menu, or completion dropdown keeps the keys for
its own navigation.

---

## View (Scrollback Focused)

Control how entries are displayed in the scrollback.

| Key | Alt Key | Action |
|-----|---------|--------|
| `h` | `Left` | Collapse selected entry |
| `l` | `Right` | Expand selected entry |
| `e` | | Toggle fold on selected entry |
| `⇧E` | | Expand all / collapse all entries |
| `Ctrl+T` | `-` | Expand or collapse all thinking blocks (the agent's chain of thought). The last toggle is the default for the next thought and is written to `[ui] always_expand_thinking` so the next session starts the same way. Same chord on the main scrollback, a nested overlay, and while the composer is focused; it does not insert a character. `-` is an extra scrollback chord and the advertised expand key when thoughts are collapsed; it does not type a hyphen while the scrollback is focused. In the composer, `-` stays a typed hyphen. Settings → Always expand thinking is the same option. |
| `r` | | Toggle raw markdown on selected entry |

Setting `respect_manual_folds = true` under `[scrollback.scroll]` in
`pager.toml` (opt-in, off by default — see
[Configuration](05-configuration.md)) makes a hand-folded block pinned:
streaming updates and finish events (for example a thinking block ending)
leave it alone instead of resetting it, and expanding a block while
auto-scroll is following the tail stops following so you can read; resume
with `⇧G`, `j` at the last entry, scrolling past the bottom, or sending a new
prompt. `⇧E` clears all pins, and `Ctrl+T` clears pins on thinking blocks.

### Block Content

| Key | Action |
|-----|--------|
| `y` | Copy block content to clipboard |
| `⇧Y` | Copy block metadata (e.g., the shell command) to clipboard |
| `Enter` | Expand a selected collapsed or hidden block (image attachment ellipsis and other folded hidden bodies), same as `:expand`. On an already-expanded selected entry, open the fullscreen viewer. Composer `Enter` with text still sends. |
| `Ctrl+F` | Open block content in fullscreen viewer (alt binding) |

---

## Focus

Switch between the prompt input and scrollback pane.

| Key | Alt Key | Context | Action |
|-----|---------|---------|--------|
| `Tab` | `Space` (and `i` in vim mode) | Scrollback focused | Focus the prompt input |
| `Tab` | | Prompt focused | Focus the scrollback (both simple and vim scrollback modes) |
| `Tab` | `Shift+Tab` (backwards) | A blocking card is focused (question, permission prompt, cancel-turn panel) | Walk that card's rows, wrapping round at the ends. Focus stays in the card |
| `Tab` | `Space` (and `i` in vim mode) | Scrollback focused with a card parked | Hand the keyboard back to the card (the bar's focus hint names it) |
| `Enter` | | Prompt focused | Send the current prompt |

**Esc is not a focus key.** It follows the clear / rewind semantics below, and it never cancels a running turn (`Ctrl+C` does). Nothing about Esc depends on `[ui].vim_mode` (scrollback nav) or `[ui].simple_mode` (prompt editor). Overlays, modals, slash/file dropdowns, voice, search, and selection still steal Esc first.

## Blocking cards

Four surfaces block the agent on your answer and take over the keyboard while
they are open: the **question card** (`ask_user_question`), the **MCP
elicitation card** (`x.ai/mcp/elicit`), the **permission prompt**, and the
**cancel-turn panel**. When more than one is open the permission prompt has the
keyboard first, then the cancel-turn panel, then question, then elicitation —
and the shortcuts bar always shows the keys of whichever one is receiving them.

They share one contract:

- `Tab` / `Shift+Tab` walk that card's rows and wrap at both ends. They never
  move focus out of the card, so the cursor is always somewhere you can see.
- `Esc` steps back out, one rung at a time: it clears whatever the card has
  pending first, and only once there is nothing left to clear does it leave.
  Where it leaves to is the one thing that differs per card — the question card
  and the permission prompt park the keyboard in the scrollback so you can
  scroll up and read the context behind them (the card stays on screen), while
  the cancel-turn panel's "keep running" closes the panel and leaves the
  turn (and any subagents) running. Enter or `1`–`4` still pick a
  cancel-and-subagent choice.
- With the keyboard parked, the shortcuts bar shows the scrollback's own keys,
  and its focus hint names the card rather than the prompt: `Tab/Space:
  question`. That hint is pinned, so a narrow bar can never trim away the only
  route back.
- Inside the dashboard's session overlay there is one more rung: once the
  keyboard is parked, the next `Esc` returns to the dashboard, leaving the card
  pending. (`Ctrl+\` still leaves from any state.)

### MCP elicitation card (`x.ai/mcp/elicit`)

Shown when an MCP server asks for user input (form fields or URL consent).
The title always includes the MCP server name.

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k`, `Tab` | Move between fields / actions |
| `Space` / `Enter` on a field | Edit text, or toggle boolean / enum |
| `←` / `→` on actions | Accept vs Decline |
| `Enter` on Accept | Submit (form validates first; URL opens the browser) |
| `d` / Decline | Decline the request |
| `Esc` | Step back: leave text editing first, then park focus in the scrollback (`Tab` returns). Only while waiting on an accepted URL does it dismiss the card |
| `Ctrl+C` / `Ctrl+Shift+C` | Cancel the request |
| `o` | Reopen URL while waiting for completion |

### Question card (`ask_user_question`)

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k` | Move between answers (clamped at the ends) |
| `Tab` / `Shift+Tab` | Walk this question's answers in a loop — off the last answer back to the first. It never carries you into another question |
| `←` / `→`, `h` / `l`, `[` / `]` | Previous / next question |
| `1`–`9`, `a`–`f` | Pick that answer directly |
| `z` | Jump to the free-text row and start typing |
| `Space` | Toggle the focused answer (multi-select), or start typing on the free-text row |
| `Enter` | Select and advance, submit on the last question, or edit the free-text row |
| `Esc` | Unselect this question's answer; with nothing selected, park focus in the scrollback (`Tab` returns). On the *first* question inside the dashboard's session overlay it returns to the dashboard instead — from a later question `←` is still the way back, so the park comes first and the next `Esc` leaves. The shortcuts bar names whichever rung is live |
| `y` | Copy the focused answer |
| `Shift+X` | Dismiss the question (the agent continues without an answer) |
| `Ctrl+F` | Fullscreen the card |

The `/feedback` form is the one exception to this table: its report box has no
answers to walk, so it has its own keys (below).

While typing a free-text answer, `Enter` submits and `Esc` returns to the
answer rows; every other key goes to the text field.

### `/feedback` form

| Key | Action |
|-----|--------|
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Switch between the Write and Drafts tabs |
| `Esc` | Close the form (a focused label row or an open confirm is dismissed first) |

Write tab:

| Key | Action |
|-----|--------|
| `Enter` | Send the report |
| `Tab` | Focus the type/task/failure label rows (shown when a draft supplied them); `Tab` again returns to the report box |
| `←` / `→` | Pick a value on the focused label row |

Drafts tab:

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k` | Select a saved draft |
| `Enter` | Load the selected draft into Write |
| `d` | Delete the selected draft (confirm with `y`) |
| `/` | Search the drafts |

When a trace upload can be offered, `Enter` on the report first shows an upload
question (`↑`/`↓` choose, `Enter` sends with your choice, `Esc` skips the
upload and still sends the report).

### Permission prompt

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k` | Move between options (clamped at the ends) |
| `Tab` / `Shift+Tab` | Walk the options in a loop |
| `1`–`9` | Choose that option directly |
| `Enter` | Choose the focused option |
| `←` / `→` | Widen / narrow the scope an "always" answer would remember |
| `e` | Edit the always-allow pattern by hand (bash prompts) |
| `Ctrl+F` | Expand / collapse the full arguments |
| `Ctrl+O` | Turn on always-approve mode |
| `Esc` | Park focus in the scrollback (`Tab` returns). It never answers or dismisses the request |
| `Ctrl+C` / `Ctrl+Shift+C` | Cancel the request |

Typing on the "No" row starts a message back to the agent instead; `Enter`
sends it and `Esc` returns to the options.

### Cancel-turn panel

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k`, `Tab` / `Shift+Tab` | Move between the choices |
| `1`–`4`, `Enter` | Confirm that choice |
| `Esc` | Keep everything running. This resolves the panel, so it is never a dead end and never needs to park |

## Blocking cards

Three surfaces block the agent on your answer and take over the keyboard while
they are open: the **question card** (`ask_user_question`), the **permission
prompt**, and the **cancel-turn panel**. When more than one is open the
permission prompt has the keyboard first, then the cancel-turn panel, then the
question card — and the shortcuts bar always shows the keys of whichever one is
receiving them.

They share one contract:

- `Tab` / `Shift+Tab` walk that card's rows and wrap at both ends. They never
  move focus out of the card, so the cursor is always somewhere you can see.
- `Esc` steps back out, one rung at a time: it clears whatever the card has
  pending first, and only once there is nothing left to clear does it leave.
  Where it leaves to is the one thing that differs per card — the question card
  and the permission prompt park the keyboard in the scrollback so you can
  scroll up and read the context behind them (the card stays on screen), while
  the cancel-turn panel's "keep running" closes the panel and leaves the
  turn (and any subagents) running. Enter or `1`–`4` still pick a
  cancel-and-subagent choice.
- With the keyboard parked, the shortcuts bar shows the scrollback's own keys,
  and its focus hint names the card rather than the prompt: `Tab/Space:
  question`. That hint is pinned, so a narrow bar can never trim away the only
  route back.
- Inside the dashboard's session overlay there is one more rung: once the
  keyboard is parked, the next `Esc` returns to the dashboard, leaving the card
  pending. (`Ctrl+\` still leaves from any state.)

### Question card (`ask_user_question`)

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k` | Move between answers (clamped at the ends) |
| `Tab` / `Shift+Tab` | Walk this question's answers in a loop — off the last answer back to the first. It never carries you into another question |
| `←` / `→`, `h` / `l`, `[` / `]` | Previous / next question |
| `1`–`9`, `a`–`f` | Pick that answer directly |
| `z` | Jump to the free-text row and start typing |
| `Space` | Toggle the focused answer (multi-select), or start typing on the free-text row |
| `Enter` | Select and advance, submit on the last question, or edit the free-text row |
| `Esc` | Unselect this question's answer; with nothing selected, park focus in the scrollback (`Tab` returns). On the *first* question inside the dashboard's session overlay it returns to the dashboard instead — from a later question `←` is still the way back, so the park comes first and the next `Esc` leaves. The shortcuts bar names whichever rung is live |
| `y` | Copy the focused answer |
| `Shift+X` | Dismiss the question (the agent continues without an answer) |
| `Ctrl+F` | Fullscreen the card |

The bare `/feedback` pane is the one exception to this table: it has no answers
to walk, `Enter` sends the report, and `Esc` dismisses the pane.

While typing a free-text answer, `Enter` submits and `Esc` returns to the
answer rows; every other key goes to the text field.

### Permission prompt

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k` | Move between options (clamped at the ends) |
| `Tab` / `Shift+Tab` | Walk the options in a loop |
| `1`–`9` | Choose that option directly |
| `Enter` | Choose the focused option |
| `←` / `→` | Widen / narrow the scope an "always" answer would remember |
| `e` | Edit the always-allow pattern by hand (bash prompts) |
| `Ctrl+F` | Expand / collapse the full arguments |
| `Ctrl+O` | Turn on always-approve mode |
| `Esc` | Park focus in the scrollback (`Tab` returns). It never answers or dismisses the request |
| `Ctrl+C` / `Ctrl+Shift+C` | Cancel the request |

Typing on the "No" row starts a message back to the agent instead; `Enter`
sends it and `Esc` returns to the options.

### Cancel-turn panel

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k`, `Tab` / `Shift+Tab` | Move between the choices |
| `1`–`4`, `Enter` | Confirm that choice |
| `Esc` | Keep everything running. This resolves the panel, so it is never a dead end and never needs to park |

## Escape

| State | Gesture | Effect |
|--------|---------|--------|
| Turn running (every mode and pane) | `Esc` | Does **not** cancel. Shows a "Press Ctrl+c to cancel the turn" toast; the draft is untouched. Use `Ctrl+C` (or palette / other cancel entry points). |
| Turn cancelling | `Esc` | Swallowed no-op. `Ctrl+C` or `Ctrl+Shift+C` in this state escalates toward quit. |
| Idle + non-empty prompt (text or image chips), **prompt focused** | **2× `Esc` within 800ms** | Clear the prompt; the cleared draft is stashed (`Ctrl+S`, `Alt+S`, or `Ctrl+Z` pressed right after the clear restores it, images included). First press shows “press again to clear”. |
| Idle + empty prompt + conversation messages, **prompt or scrollback focused** | **2× `Esc` within 800ms** | Open the rewind picker (same as `/rewind`). First press is silent (no toast). |
| Idle + empty + no messages, **or scrollback focused with a draft / moded (`!` `#`) composer / pending needs-input overlay / open history search** | `Esc` | Swallowed no-op (does not focus scrollback). Clear is prompt-pane only; rewind requires an empty Normal-mode composer, no pending overlay, and no open history search. Reading the scrollback never mutates your draft, your composer mode, a question awaiting an answer, or an in-progress search. |

**Mid-turn Esc grace:** for about a second after a mid-turn Esc, the idle rewind arm stays suppressed — mashing Esc at a turn that then ends cannot silently open the rewind picker. Only the rewind arm is held; every other Esc behavior is unaffected.

**Steal-Esc (runs before the mid-turn hint and clear / rewind):** overlays, modals, slash/file/completion dropdowns, history search, scrollback search, text selection, link highlight, voice, and **Bash / Remember mode exit** when the prompt is empty (Esc leaves `!` / `#` mode and returns to the normal prompt, even while a turn is running). Bare `/feedback` opens the feedback form; Esc closes it.

**Ctrl+C vs Esc:** with a non-empty draft while a turn is running, Ctrl+C or Ctrl+Shift+C clears the draft and keeps the turn; a second Ctrl+C or Ctrl+Shift+C on an empty prompt cancels. A second Ctrl+C or Ctrl+Shift+C inside the confirm window always quits, including while nested agents are still running. Esc never cancels: mid-turn it only points you at Ctrl+C and leaves the draft alone. Idle non-empty Ctrl+C clears in one press; Esc requires two presses within 800ms. The two clears differ in what they leave behind: `Esc Esc` stashes the draft, so `Ctrl+S` (or `Ctrl+Z` pressed right after) brings it back, while `Ctrl+C` discards it (`Ctrl+Z` still undoes that clear, text only).

---

## Agent-Level

Actions that affect the agent session, available from the agent screen.

| Key | Context | Action |
|-----|---------|--------|
| `Ctrl+P` | Agent screen | Open the command palette |
| `?` (Shift+/) | Agent screen | Open the command palette (alt binding) |
| `Ctrl+M` | Agent screen | Open the model picker / switch model |
| `Ctrl+M` | Prompt focused | Toggle multiline input mode |
| `Ctrl+C` / `Ctrl+Shift+C` | Agent screen | Hard cancel the current turn (or clear a non-empty draft first; see Escape table). Same action as the turn-status **`[stop]`** chip while a turn is running. A second press inside the confirm window always quits, including while nested agents are running. |
| `Ctrl+Shift+Space` | Always | Pause or resume **all** in-process agent sessions (not only the focused one). Cancels in-flight turns, holds queues, then resumes unfinished work once. Status is meant to show **`[pause]`** / **`[resume]`** for the same action. Soft-stop paint is not this control. `/start` also unpauses or continues interrupted work; it does not toggle pause on. |
| `Ctrl+Shift+S` | Always | **Soft stop** (chord only): after the current top-level turn finishes, queued work does not start. Does not cancel mid-flight. There is no soft-stop button. |
| `F9` | Always | Capture the current TUI frame as a PNG (`/screenshot`). When plan approval is open, the PNG auto-attaches to the plan composer. |
| `Ctrl+O` | Agent screen | Toggle always-approve (YOLO) mode |
| `Ctrl+R` | Agent screen | Open the session picker (resume a previous session, same as `/resume`) |
| `Ctrl+;` (alt: `Ctrl+'`) | Agent screen | Toggle the prompt queue pane (when non-empty). **Local macOS** VS Code family only: primary **`Ctrl+4`** (`;` / `'` still alts). SSH and non-Mac keep **`Ctrl+;`** / **`Ctrl+'`**. |
| `Shift+Tab` | Prompt focused | Cycle mode (Normal → Plan → Auto-review (when enabled) → Always-approve) |
| `Ctrl+B` | Agent screen | Send the running foreground command to the background |
| `Ctrl+Shift+T` | Agent screen | Toggle the todos pane. The status-row **tasks N/M** badge is the same toggle (click it). Nested L2 overlays keep that nested session's badge and Ctrl+Shift+T. `Ctrl+T` expands or collapses thinking. |
| `X` | Todo pane focused | **Clear finished:** archive completed and cancelled rows from the live session board. Same action as clicking `[−]` in the todo header or running `/clear-completed-todos`. Tasks and catalog do not use this key. |
| `Ctrl+G` | Agent screen (full TUI) | Toggle the tasks pane |
| `Ctrl+G` | Ordinary composer (minimal mode) | Edit the current draft in an external editor without sending it. If the terminal reserves this chord, choose **Edit Prompt in External Editor** from the command palette. |
| `Ctrl+L` | Agent screen | Open the extensions modal (**non–VS Code family only**; on VS Code / Cursor / Windsurf / Zed, `Ctrl+L` is mid-turn **interject** and extensions open via `/plugins` / `/hooks`) |
| `↑` | Prompt focused (empty prompt, normal input mode) | With prompts queued, move focus into the queue pane with the last row highlighted (`e` edits it, `Enter` sends it now). Otherwise open the history panel with your last prompt filled in; `↑`/`↓` step through entries (each lands in the input), `↓` at the newest closes the panel, and typing edits the recalled prompt in place. Recalled `!` shell commands re-enter shell mode. `↓` never opens history. |
| `Ctrl+S` (alt: `Alt+S`) | Prompt focused | Stash / pop the draft, `git stash`-style. With text or images in the composer: stash it and start fresh. On an empty composer: restore the newest stash (images and `!` shell mode included). After restore, the cursor is at the end of the restored draft. `Ctrl+Z` pressed right after the stash restores it too (any other key you type into the prompt disarms that). A chord-stashed draft also **restores automatically after you send your next prompt** (a double-Esc-cleared draft stays stashed, since that gesture is a discard). One draft at a time: a new stash replaces the old one. |
| `!` | Prompt focused | Enter shell mode (type `!` on an empty prompt) |
| `Ctrl+.` (alt: `Ctrl+X`) | Agent screen | Open the keyboard shortcuts help |
| `F2` (alt: `Ctrl+,` / `Cmd+,`) | Agent screen | Open the settings modal |

**Note:** While a **nested fullscreen view** is open, the L2 floor prompt sends to that L2. The L3 view has no prompt. `q` or `Esc` from the L3 returns to the L2. `q` or `Esc` from the L2 returns to L1. Root-only chords (`Ctrl+P`, `Ctrl+M`, `Ctrl+R`, `Ctrl+O`, `Ctrl+B`, settings, extensions, Shift+Tab) do nothing. `Ctrl+C` or `Ctrl+Shift+C` cancels the **nested session's** turn. A second press inside the confirm window always quits. `Ctrl+Q` still quits (`Ctrl+D` on VS Code family). See [Viewing Subagents in the TUI](16-subagents.md#fullscreen-framed-view-the-nested-transcript).

**Note:** `Ctrl+M` is context-dependent. When the prompt is focused, it toggles multiline input mode. Otherwise, it opens the model picker.

**Note:** While a draft is stashed, the prompt's top border reads `Stashed` (next to the `/rename` title, if you set one). Minimal mode draws no border, so it prints a line in the scrollback each time you stash or restore. The stash lives in memory only: it is gone when you quit, and it does not travel to a resumed session. A new stash replaces the old one; the replaced draft is discarded.

**Note:** External editing works in every render mode: minimal mode binds `Ctrl+G`, and the full TUI uses `/edit-prompt` or the command palette. Grok resolves `$VISUAL`, then `$EDITOR`, then `vi`. Values may include quoted arguments. Saving replaces only the draft (the final newline editors append on save is stripped); an empty file clears it. Drafts with pasted/file/image chips must be edited in the composer so attachments are not flattened.

**Note:** `Ctrl+'` is a Windows alt for `Ctrl+;` — some Windows consoles drop the `Ctrl` modifier on punctuation keys.

**Note:** `Ctrl+.` needs the Kitty keyboard protocol (or tmux `extended-keys on` so that protocol can pass through). On VS Code / Cursor / Windsurf / Zed integrated terminals, VTE, Apple Terminal, Windows Terminal, JetBrains, tmux with `extended-keys off`, screen, and similar no-KKP setups, Grok advertises **`Ctrl+X`** as the primary shortcuts-cheatsheet key instead. **`Ctrl+X` always works** as a classic control character even when `Ctrl+.` does not. Run `/doctor` if modified keys misbehave in tmux.

**Clear finished** lives on the todo pane, not the tasks pane. When the todo board is open and at least one completed or cancelled row exists, the header paints a compact **`[−]`** (U+2212 minus) next to close. The icon is there whether or not the todo pane has keyboard focus. It does not paint when the board is hidden or nothing is finished. Click it, press `X` while the todo pane is focused, or run [`/clear-completed-todos`](04-slash-commands.md#clear-completed-todos). That archives finished rows. It does not hide them with `h` (hide done), and it does not wipe open work. Hints still say **Clear finished**. The chrome itself is the compact minus, not the long words.

---

## Image Paste & Drag-and-Drop

| Action | macOS | Linux | Windows |
|---|---|---|---|
| Drag image from file manager into the prompt | Finder ✓ | Files / Dolphin ✓ | Explorer ✓ |
| Copy a file in the file manager, then paste | `Cmd+V` | `Ctrl+V` | `Ctrl+V` |
| Screenshot or "Copy Image" in clipboard, then paste | `Cmd+V` | `Ctrl+V` | **`Alt+V`** |

Non-image files insert their absolute path as text instead of a chip.

Pasted screenshots are stored under the session `images/` directory and sent as vision content parts. They do not charge the context window as if the base64 data URL were ordinary text. Compact summaries keep a short `[image]` placeholder instead of copying those bytes. `view_image` is only for images found during web or X search.

> **`Alt+V` on Windows** is grok-specific. Windows Terminal's default `Ctrl+V` only pastes plain text and silently drops image clipboards; `Alt+V` bypasses the interceptor. To use `Ctrl+V` for images too, add `{ "command": null, "keys": "ctrl+v" }` to `actions` in your Windows Terminal `settings.json`.

### Linux PRIMARY and CLIPBOARD

Linux X11 has two independent text selections:

- `Ctrl+V` reads **CLIPBOARD**, the explicit copy/cut selection. It never falls back to PRIMARY. To put text there with `xclip`, use `printf %s "text" | xclip -selection clipboard`.
- An unmodified middle click in Grok reads **PRIMARY**, the current mouse selection, only when `DISPLAY` is non-empty. Pure X11 can use its native reader fallback; XWayland requires `xclip` or `xsel` on `PATH` so Grok reads the X11 selection rather than Wayland PRIMARY. The press is handled once; the release does not paste again.
- `Shift+Insert` is the terminal-native way to paste selected text. Many terminals also use `Shift+middle click` to bypass application mouse reporting.

Over SSH, the remote Grok process usually cannot access the terminal's local X11 selection. Use terminal-native `Shift+Insert` or `Shift+middle click` so the local terminal sends the selected text through the PTY.

---

## Plan approval keys

When plan approval is open, letter keys type into the prompt and the plan pane box. Mouse is the primary path for idle **Approve**, **Comment**, **Revise**, and **Exit**. **Clarify** is only after **Comment**. See [Plan mode](19-plan-mode.md).

| Key | Action |
|-----|--------|
| letters | Type (including `a` / `A`). They do not Approve or open notes. |
| `?` | Clarify (focus the box for a question) |
| `Tab` | Move focus between the plan preview and the prompt. When the slash dropdown is `/model` or `/m` and exactly one model row is highlighted, Tab applies the switch now (model plus effort), clears the composer, and does not send Operator chat. |
| first `Ctrl+C` with text or image chips | Clears the Isolated Preview / mill composer draft. Isolated Preview stays. Does not Exit, cancel the turn, quit, or leave plan mode. |
| empty `Ctrl+C` | Second press: Isolated Preview Exit / abandon the plan, or cancel a running turn. |

Empty `Enter` never Approves. Clickable Approve only ([GitHub #122](https://github.com/SurmountSystems/grok-oss/issues/122)). Use the clickable **Approve** button.

Isolated Preview has a magnifying-glass search control on the title bar, immediately left of copy and the fullscreen arrow. Search is case-insensitive by default (`plan` matches `Plan` and `PLAN`). After you accept the query, `n` / `N` jump hits. Isolated Preview composer `/` stays slash; the glass click opens search. Reuse line-viewer search. Do not dump a screenshot paste into that search bar.

GNOME All Markup Copy is an image, not the dialog title. Clipboard image paste is an image chip in the Operator box. Isolated Preview must not put that paste into line-viewer search. Paste-chip Enter still sends ([GitHub #114](https://github.com/SurmountSystems/grok-oss/issues/114)).

A collapsed paste chip paints `[Pasted: N lines]`. Enter sends or interjects that body. It does not only expand the chip. Expanding the chip is paste-again or double-click.

- **Plain `Enter`** (with text in the composer) **queues** a follow-up for later. By default (`[ui].follow_up_behavior = "queue"`) those follow-ups run after the current turn ends — and they deliberately **hold** while the agent is blocked waiting on background tasks or a subagent (a hint explains the hold and how to send one now). With `"steer"`, the same Enter still shows the row in the queue, then the shell injects it mid-turn at the next tool or model safe gap (see [Configuration](05-configuration.md)).
- **`Enter` again on the emptied composer** (double-Enter) sends the **top** queued follow-up now.
- The **send now** chord is **cancel-and-send**: it stops the current turn (background tasks, subagents, and the rest of the queue keep running) and sends your message as the next turn, so it always appears at the bottom of the transcript:
  - **Non-empty composer** → cancel and send that text now.
  - **Empty composer** + a queued follow-up → send the **top** queued follow-up now (no need to focus the queue pane). On the queue pane, the same chord (or the **[Send now]** button) sends the **selected** row.
  - **Idle with live background nested sessions** + held queue (or typed text) → force-start the next turn without waiting for those nested sessions.
  - **Idle** with nothing held / nothing to force → toast (never a silent no-op).
- While the agent is **blocked waiting** (on task output or a subagent), plain `Enter` with text also delivers immediately when nothing else is already queued — the shell cancels the blocked turn and runs your message next.
- While L1 is **idle with live background nested sessions**, plain `Enter` with text **queues and holds** (does not start a conflicting L1 turn). Use **send now** to force, or wait for those nested sessions to finish.

| Terminal | Primary | Alternates | Action |
|----------|---------|------------|--------|
| Default | `Ctrl+I` | queue **[Send now]** | Soft interject / send-now (injects into the current turn; never cancels) |
| Apple Terminal | `Ctrl+O` | `Ctrl+I`, queue **[Send now]** | Soft interject / send-now |
| VS Code family (VS Code, Cursor, Windsurf, Zed) | **`Ctrl+L`** | queue **[Send now]** | Soft interject / send-now (`Ctrl+I` not used. Tab / host chat. Plugins via `/plugins`) |

`Ctrl+Enter` interjects when interjection is appropriate, and otherwise inserts a newline (the `Shift+Enter` analog). Interjection is appropriate when a sampler turn is running, the Operator box has text or images, and the target can take `x.ai/interject` (this session, or an open L2 overlay). It is not appropriate when idle, when the composer is empty, or when an L3 specialist overlay is open (specialists stay unbothered). Cancel-and-send is not this chord. Empty `Ctrl+Enter` does not send. Soft interject remaining chords are still `Ctrl+I`, Apple Terminal `Ctrl+O`, VS Code family `Ctrl+L`, the queue **[Send now]** control (plain prompt rows), and empty-composer mid-turn `Enter` on a queued row. A queued `/goal` row is a goal action after **[Send now]**, not an interjected string.

While a turn is running, Enter with text in the L1 Operator box is a soft interject into that turn. Empty Enter does not approve a plan. Enter in the L2 floor prompt sends to that L2.

In session Multiline (`Ctrl+M` / `/multiline`), `Shift+Enter` (or `Alt+Enter`) still sends. Plain `Enter` at the end of the last composer line sends immediately (or interjects if a turn is running). It does not insert a silent extra newline. Plain `Enter` in the middle of a multiline draft still inserts a newline. Empty composer mid-turn with a queued follow-up still force-sends the top row. When `[ui] composer_multiline = false`, Enter and Shift+Enter send or interject and never insert a newline. `Ctrl+Enter` still inserts a newline when interjection is not appropriate, and still interjects when it is. When `[ui] allow_session_multiline = false`, you cannot turn session Multiline on. Plan Preview still inserts a newline on session-Multiline Enter even at the end of the last line; the main Operator box submits there.

To hand the agent a note **without** stopping it, queue with plain `Enter` or use the soft-interject chord.

**Background subagents alone do not force queue-only.** When the primary turn is idle, plain `Enter` **sends** a normal main turn even if status shows subagents still running.

### Pause vs stop

Three work controls exist. They are not interchangeable:

| Control | How to find it | What it does |
|---------|----------------|--------------|
| **Hard stop / cancel** | Status-row **`[stop]`**, `Esc` (see Escape), or empty-prompt `Ctrl+C` / `Ctrl+Shift+C` | Cancels the focused session's current turn. A second `Ctrl+C` or `Ctrl+Shift+C` inside the confirm window always quits, including while nested agents are running. |
| **Global pause** | **`Ctrl+Shift+Space`**. Status is meant to show **`[pause]`** / **`[resume]`** for the same action. | Pauses **all** sessions in this process: cancels in-flight turns, holds queues, then resumes only unfinished work. Not a freeze of a single stream. |
| **Soft stop** | **`Ctrl+Shift+S` only** (no status-row button) | Lets the **current** turn finish, then holds the queue. |

Soft stop is **chord-only** even if status-row paint is still landing after a restack. Fearless pause that cancels a running turn writes continue interrupted turn (`canceled_turn_resume.json`) so last-session on start and `/start` can continue if this process dies. The pause gate itself stays in this process in RAM. See [Sessions](17-sessions.md#continue-interrupted-turn-on-restart).

> **WezTerm**: Modified Enter / Ctrl chords that need Kitty keyboard protocol still want `enable_kitty_keyboard = true` in your WezTerm config. Full steps are in the [terminal support guide](21-terminal-support.md). Mid-turn `Ctrl+Enter` with text interjects when that is appropriate; otherwise it inserts a newline.

> **Windows (non–VS Code family)**: Prefer `Ctrl+I` for soft interject. Letter-key Ctrl chords are stable everywhere. On VS Code family, use **`Ctrl+L`**.

> **VS Code family `Ctrl+L`**: Grok uses it for soft interject / send-now and leaves the extensions shortcut unbound (open plugins with `/plugins` or the command palette). If your terminal profile still maps **Clear** (or another command) to `Ctrl+L`, that host binding can steal the chord — rebind or remove it so the PTY receives form feed (`\x0c`).

---

## Global

Actions available from any screen.

| Key | Alt Key | Action | Confirmation |
|-----|---------|--------|-------------|
| `Ctrl+N` | | Create a new session (optionally in a git worktree) | Yes (double-press within 1000ms) |
| `Ctrl+\` | | Open or toggle the [Agent Dashboard](23-dashboard.md) | No |
| `Ctrl+Q` | `Ctrl+D` | Quit the application | Yes (double-press within 1000ms) |
| `F9` | | Capture the current TUI frame as a PNG (`/screenshot`). When plan approval is open, auto-attach that PNG. | No |

**VS Code family terminal** (VS Code, Cursor, Windsurf, Zed integrated terminals): `Ctrl+Q` is captured by the host, so Grok makes **`Ctrl+D` the sole quit key** (`Ctrl+Q` is not bound). Half-page-down is rebound to bare **`Shift+D`**. Mid-turn soft interject / send-now uses **`Ctrl+L`** (plus queue **[Send now]**). `Ctrl+Enter` interjects when appropriate and otherwise inserts a newline. Extensions are opened via `/plugins` instead of `Ctrl+L`.

> **Returning to the welcome screen has no key binding** — use the `/home` slash command (alias `/welcome`) from inside a session. See [Slash Commands](04-slash-commands.md).

### Destructive Action Confirmation

Actions marked with "Yes" in the confirmation column require a double-press within 1000ms. Press the key once to see a confirmation prompt, then press again to confirm. This prevents accidental session loss.

---

## Welcome Screen

Bindings that only fire on the welcome screen (before any agent session is open).

| Key | Action |
|-----|--------|
| `Ctrl+P` | Open the command palette and leave home |
| `?` | Type `?` when the welcome prompt is focused |
| `Ctrl+R` | Resume session (open the session picker) |
| `Ctrl+W` | Open the New Worktree dialog (only inside a git repository) |
| `Ctrl+I` | Import Claude settings (when available) |
| `Ctrl+Shift+I` | Dismiss the Claude import row (when available) |

`Ctrl+W`, `Ctrl+I`, and `Ctrl+Shift+I` are only active on the welcome screen. `Ctrl+R` opens the session picker on both the welcome screen and inside an agent session (where it opens as a modal overlay, same as the `/resume` command). With `ui.mouse_reporting_toggle` enabled, `Ctrl+R` toggles mouse capture while the scrollback pane is focused; the picker is still on `Ctrl+R` from the prompt. `Ctrl+S` is the prompt stash inside a session (it does nothing on the welcome screen, which has no draft to set aside). `Ctrl+Q` is the same global Quit binding documented above, not a welcome-specific handler.

---

## Agent Dashboard

Bindings while the [Agent Dashboard](23-dashboard.md) is focused (`Ctrl+\` or `/dashboard`).

| Key | Action |
|-----|--------|
| `↑` / `↓`, `j` / `k` | Navigate agent rows (selecting a row opens peek) |
| `Enter` | Open the selected agent, or send a typed peek reply / dispatch prompt |
| `Ctrl+S` | Reply or dispatch **and** attach to that agent |
| `Ctrl+/` | Toggle search / filter mode |
| `Ctrl+R` | Rename the selected agent |
| `Ctrl+T` | Pin / unpin |
| `Ctrl+G` | Toggle grouping (state ↔ working directory) |
| `Ctrl+X` | Cancel a running turn, or press twice within 2s to permanently delete |
| `Ctrl+O` | Toggle always-approve on the selected agent |
| `Tab` | Toggle focus between the list and the dispatch / peek input |
| `Esc` | Step back (cancel search → close peek → clear filter → unfocus → unselect → exit) |
| `Ctrl+\` | Exit the dashboard (or return from an attached agent) |
| `Ctrl+.` (alt: `?`) | Shortcuts cheatsheet |

Details (peek vs dispatch, search prefixes, persistence): [Agent Dashboard](23-dashboard.md).

---

## Command Palette

Press `Ctrl+P` or `?` to open the command palette -- a searchable list of common actions, each showing its key binding or slash command. It includes session actions, the extensions modal tabs (Hooks, Plugins, Marketplace, Skills, Workflows, MCP Servers), and more.

Type to filter, then press `Enter` to execute the selected action.

---

## Shortcuts Bar

The bottom of the TUI displays a contextual shortcuts bar showing the most relevant key bindings for the current state. The hints change based on:

- Which pane is focused (scrollback vs. prompt)
- Whether the agent is currently running
- What type of entry is selected

---

## Mouse Support

The TUI supports mouse interaction:

- **Click** on a scrollback entry to select it
- **Double-click** a collapsed or hidden block (image attachment ellipsis and other folded hidden bodies) to expand it, same as `:expand`
- **Scroll wheel** to scroll through the scrollback
- **Click** on the prompt area to focus it
- **Hover** over the prompt to see a highlight (configurable via `pager.toml`)
- **Middle click** on Linux X11/XWayland to paste the PRIMARY selection
- **Click** **`[−]`** in the todo header (board open, at least one completed or cancelled row) to **Clear finished**. Idle is quiet gray. Hover is a stronger gray, not Operator green and not agent magenta. Tasks pane open/kill chrome (`[↗]` / `[x]`) wins if the hits overlap. Compact layout still keeps one chrome row above the todo body so this control cannot paint into the tasks model/timer.

---

## Quick Reference Card

### When scrollback is focused (Simple mode — default)

```
Navigation:       Up/Down (prev/next entry)  Shift+Left/Right (prev/next turn)
Scrolling:        Ctrl+J/K (line)  PgUp/PgDn (page)  Ctrl+U/D (half page)
Focus prompt:     Space or any letter key (auto-focuses and types)
```

### When scrollback is focused (Vim mode)

```
Navigation:       j/k (up/down)  H/L (prev/next turn)  K/J (viewport-top turn)  g/G (top/bottom)
Scrolling:        Ctrl+J/K (line)  Ctrl+U/D (half page; D=Shift+D in VSCode)  PgUp/PgDn (page)
Folding:          h/l (collapse/expand)  e (toggle)  E (all)
Content:          y (copy)  Y (copy cmd)  Enter (expand hidden, else fullscreen)
View:             r (raw markdown)  Ctrl+T (thinking)
Focus prompt:     i, Tab, or Space
```

### When prompt is focused

```
Send:             Enter
Newline:          Shift+Enter, Alt+Enter, or Ctrl+Enter when interject is not appropriate
Multiline:        Ctrl+M (toggle; blocked when allow_session_multiline is false)
Soft interject:   Ctrl+I (Apple Ctrl+O; VS Code family Ctrl+L; queue [Send now])
Buffer start:     Ctrl+Home or Ctrl+PageUp (whole draft)
Buffer end:       Ctrl+End or Ctrl+PageDown (whole draft)
Paste:            Ctrl+V (text, files, screenshots on macOS/Linux)
Selected text:    Middle click or Shift+Insert (Linux X11/XWayland PRIMARY)
Paste image:      Alt+V (Windows only — for screenshots / "Copy Image")
Select all:       Cmd+A (macOS, Ghostty only — see note below)
Select text:      Shift+←/→ (char) · Alt+Shift+←/→ (word) ·
                  Cmd+Shift+←/→ (visual row) · Shift+Home/End (logical line) ·
                  Shift+↑/↓ (row)
Copy / Cut:       Cmd+C / Cmd+X (with a selection; Kitty-protocol terminals)
Leave:            Tab (back to scrollback)
Cancel (running): Ctrl+C or Ctrl+Shift+C (empty prompt; non-empty draft clears first; second press inside the confirm window always quits)
Clear (idle):     Esc Esc within 800ms (non-empty prompt)
Rewind (idle):    Esc Esc within 800ms (empty prompt + messages)
```

The composer footer shows the newline chord next to `Enter:send` (or
`Enter:queue` while a turn is running) once the draft is non-empty
(including `/btw` and other arg-required slash commands). Over SSH, old
tmux, or terminals that cannot tell Shift+Enter from Enter, the footer
prefers `Alt+Enter`.

`Cmd+Enter` is not an advertised send or newline chord. Many terminals
bind it to fullscreen, so `SUPER` is excluded from the Shift/Alt newline
matcher and from the agent's bare-Enter send binding. When a terminal
that speaks the Kitty keyboard protocol delivers `SUPER+Enter`, the
composer still inserts a newline: the key misses send and lands in the
textarea, which treats any Enter as a line break. Apple Terminal is a
separate local path: CoreGraphics rescue treats held Cmd as modified
Enter and inserts a newline on what arrives as bare Enter. Over SSH the
Cmd/`SUPER` modifier never arrives (iTerm2 + tmux included), so the
chord looks like bare Enter and sends. Remotely, use `Alt+Enter`, a
trailing `\` then Enter, or `/ml`.

With a selection active, typing / `Enter` / paste replace it, delete and
word-kill chords delete just the selection, arrows collapse it to the
matching edge (word/line moves continue from that edge), and `Esc` or `Tab`
drop the highlight while still performing their normal action. Note
`Shift+←/→` only selects while the **prompt** is focused; with scrollback
focused the same chords jump between turns (see Navigation above).

> **Cmd+A is gated to Ghostty.** Grok's in-app `Cmd+A` handler is only
> wired up when the detected terminal is Ghostty. Other terminals
> either swallow `Cmd+A` at the terminal layer (Apple Terminal, default
> iTerm2) or apply their own in-terminal "Select All" behaviour (Kitty,
> WezTerm). On a non-Ghostty terminal, the binding does nothing and the
> key falls through to the terminal's native behaviour.
>
> On Ghostty, add the one-line unbind to `~/.config/ghostty/config` so
> the keystroke reaches the running TUI:
>
> ```ini
> keybind = cmd+a=unbind
> ```
>
> After Ghostty reloads (it watches the config file), `Cmd+A` in the
> prompt selects every character in the prompt buffer, including pasted
> image chips. Image chips are always path-free (`[Image #N]`); the
> filepath (when known) appears only in the image preview overlay on
> hover or when the cursor is on/right after the chip. `[Image #N]` text
> that comes back as plain text (Ctrl+K then Ctrl+Y, undo, a plain-text
> paste) re-attaches as a chip while the composer still holds the image;
> a placeholder for an image it no longer holds is sent as text with a
> toast saying so.

### Always available

```
Command palette:  Ctrl+P or ?
Model picker:     Ctrl+M (from scrollback)
Cancel:           Ctrl+C or Ctrl+Shift+C (see Escape table; second press inside the confirm window always quits)
Always-approve:   Ctrl+O (toggle YOLO)
New session:      Ctrl+N (press again, then choose normal/worktree)
Quit:             Ctrl+Q (or Ctrl+D in VSCode)
```
