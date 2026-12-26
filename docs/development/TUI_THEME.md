# TUI theme

This is the visual reference for contributors changing the TUI: colour tokens,
the screen grid and how each element is drawn. For how to use the interface, see
[Terminal interface](../usage/INTERFACE.md) and [Tool activity](../usage/TOOL_ACTIVITY.md).

The interactive TUI runs on the terminal's alternate screen. Cells without a
surface keep the terminal's own background (SGR 49), and the terminal palette
is never changed. Every colour role has an ink for dark terminals and an ink
for light terminals, chosen when the role is painted, so call sites never
depend on the theme. `NO_COLOR` is ignored.
The terminal still chooses the font and how bold, italic, underline and
strikethrough look. Tokens live in
[`src/tui/theme.rs`](https://github.com/giovannijecha/jecode/blob/main/src/tui/theme.rs).

## Choosing the inks

The `appearance.theme` setting (`auto`, `dark` or `light`; see
[Configuration](../reference/CONFIGURATION.md#the-configuration-file)) chooses which
inks are used. `dark` and `light` fix the choice. `auto`, the default, follows
the terminal: the TUI queries OSC 11 once after setup, and a complete
`rgb:R/G/B` reply with relative luminance above 0.5 selects the light inks. The
query accepts BEL or ST termination and one to four hex digits per channel. If no
valid reply arrives within 800 ms on Windows, the native console adapter uses
`GetConsoleScreenBufferInfoEx` to read the main screen's background palette
entry, captured before entering the alternate screen. Without any answer the
terminal counts as dark. The answer only picks inks; it never adds a background.

`Settings › Theme` saves the choice once a default model exists; before that
it lasts for the session. It applies at once to the current conversation and
to new ones, and repaints the screen.

Colour is 24-bit on Windows and on Linux terminals that declare it through
`COLORTERM`, `TERM`, `TERM_PROGRAM` or their own variable. Other terminals, such as
an SSH session without `COLORTERM`, get the nearest entry of the 256-colour
palette: its cube and grey ramp, never the first 16 colours a theme can change.
Dark diff tints would turn grey there, so added and removed surfaces map to
palette greens and reds (22, 52). Setting `COLORTERM=truecolor` asks for 24-bit
colour on a terminal Jecode does not recognize. Palette tests check contrast
ratios of at least 4 for the tested text and surface pairs, except for `MUTED`
on an added row, where the minimum is 3.

## Tokens

Text roles, with the ink for each kind of terminal:

| Role | Dark | Light | Use |
| --- | --- | --- | --- |
| `STRONG` | `#EFF0F3` | `#191B1D` | Drafts, submitted answers to questions, titles, option names, field values and keys. |
| `LIT`, `ACCENT` | `STRONG` | `STRONG` | Neutral emphasis for chips, links, matches and current values. |
| `BODY` | `#D1D2D6` | `#2C2E31` | Assistant reply dots, prose and diagnostics. |
| `CODE_TEXT` | `#D1D2D6` | `#2C2E31` | Default code, inline code and diff text. |
| `GOOD` | `#7CD992` | `#066F32` | Added diff markers and checked Markdown tasks. |
| `KEYWORD` | `#8CBEEF` | `#245B92` | Code keywords. |
| `CODE_STRING` | `#82CDBC` | `#096858` | Code strings. |
| `CODE_NUMBER` | `#E4BB85` | `#854A10` | Code numbers. |
| `WARNING` | `#EDC06B` | `#875500` | Warnings, retry countdowns, blocked tasks and context near compaction. |
| `BAD` | `#F48684` | `#B32228` | Errors and removed diff markers. |
| `MUTED` | `#A4A6AA` | `#515256` | Sent requests (italic), elapsed time, secondary facts, link hosts, quotes, list markers and footer labels. |
| `DIM` | `#8C8E92` | `#616367` | Completed Trace rows, token and cache figures, key labels, placeholders and the footer path. |
| `FAINT` | `#6D6F72` | `#84868A` | Table borders, code rails, scrollbar tracks and thematic breaks. |
| `HAIRLINE` | `#3B3D40` | `#CFD1D5` | Decorative rules. |

Contrast is measured against typical terminal backgrounds:
`#0C0C0C`, `#17161F` and `#1E1E1E` for the dark inks, `#FFFFFF`,
`#FAFAFA` and `#FDF6E3` for the light inks. Tests in `theme/tests.rs` hold these
floors on each: `STRONG` 13, `BODY` 11, `ACCENT` 8.5, `MUTED` 6.5, `DIM` 5,
`GOOD`, `BAD` and `WARNING` 4.5, and `FAINT` 3. `HAIRLINE` has no floor.
These ratios depend on the terminal's background. A lighter dark theme such
as One Half Dark (`#282C34`) reduces contrast for `DIM` and `FAINT`.

The activity shimmer uses `S0` (`MUTED`), `S1` (`BODY`) and `S2` (`STRONG`)
over `S_BASE` (`DIM`). The software block caret (`CURSOR`) is
`#0C0C0C` on `#EFF0F3` for dark inks and `#FFFFFF` on `#191B1D` for light ones.

Use a surface only for the content it identifies:

| Surface | Dark | Light | Use |
| --- | --- | --- | --- |
| `BASE` | terminal default | terminal default | Every cell without a surface, in both themes. |
| `USER_SURFACE` | `#292A2F` | `#E6E8EC` | Full rows for sent requests; only the text of submitted answers to questions. |
| `SELECTED_SURFACE` | `#3A3B42` | `#D8DBE0` | The focused option row. |
| `BADGE_IDLE` | `#3A3B42` | `#D8DBE0` | Attachments, references and folded pastes. |
| `CODE_SURFACE` | `#212226` | `#EEF0F4` | Inline code (`INLINE_CODE_SURFACE`). |
| `DIFF_ADDED_SURFACE` / `DIFF_REMOVED_SURFACE` | `#1A2A1F` / `#312026` | `#DCF2DF` / `#FFE4E4` | Added and removed diff rows. |
| `DIFF_ADDED_STRONG` / `DIFF_REMOVED_STRONG` | `#2C4A33` / `#523039` | `#C8ECCE` / `#FFD5D5` | Paired changed fragments. |

The diff surface tokens are distinct from the syntax inks. Fenced diffs use
coloured `+` and `-` markers on the terminal background.

## Screen and grid

The conversation starts at the top without a header. A new conversation
opens directly on the empty composer after setup. The bottom of the screen
holds the composer between two `HAIRLINE` rules and the footer.
[Panels](#panels) open in the same space. The draft and
its block caret start at column 0 with no prefix. Wrapped lines align with
the draft. A long draft scrolls around the caret.

The footer shows the active mode and working directory at the left, the model,
effort and context percentage at the right. It wraps to two rows on narrow
screens. When height is tight, the caret and confirmation take priority over
the footer. The context percentage uses `WARNING` within three percentage
points of auto-compaction. It measures the input budget, not cache reuse.

## Activity and motion

Show live activity after the latest message. Model activity starts at column 0
without a marker. A live [tool row](#tool-rows) starts with `↳`. Keep elapsed
time and the Esc hint on the right when space permits. A retry countdown uses
`WARNING`. The live label disappears when that activity ends.

One motion frame is 100 ms. A neutral five-cell band (`S0 S1 S2 S1 S0`) moves
one cell per frame through the active label. On tool rows only the verb
shimmers. The arrow, target, time, shortcut and completed rows stay still.

Place the turn summary directly below the reply at the same inset. Show wall time,
then `↑` input and `↓` output tokens and the share of input served from cache
when available. Omit cache share for incomplete coverage or zero input. Drop
whole facts when space runs out. Don't add a success glyph or status word.

## Conversation

Start sent requests at column 0 in `MUTED.italic()`. Fill each row with
`USER_SURFACE`, including the space after the last word and empty lines
between paragraphs. Don't add padding. Attachment and reference chips
use `LIT` on `BADGE_IDLE`, with one cell of padding on each side.
Keep the `$` and `@` prefixes. Shorten
long references on screen only. The draft uses the same surface for folded
pastes, with the original line count.

Start each reply with `●` in `BODY` at column 0 and a space. Keep the
[Markdown](../reference/MARKDOWN.md) at column 2 throughout the reply. Don't
repeat the dot on wraps or later paragraphs, or add another when streaming
finishes. Below four columns, omit both the dot and the inset.

Leave one blank row between messages and Trace rows. When a completed turn
fills the screen, its summary can sit directly above the draft rule. Keep the
separator when reading older output, showing a live status, opening a panel
or displaying a queued draft, provided a content row still fits.

Reasoning stays hidden. A failed turn keeps its diagnostic as the turn's
last row: `✕` in bold `BAD`, then the text in `BODY`.

## Tool rows

Consecutive calls between messages share one neutral Trace row. Start with
`↳` and show the actual operation and target. Completed rows use `DIM`. Show
a command's exit code without changing the row's colour, even for a nonzero
exit. Distinguish a root exit from a final outcome. A nonzero exit takes
priority if space is limited. `+N` counts calls not shown. The row doesn't
expand; [process output](../usage/INTERFACE.md#processes) belongs in `/process`.
See [Tools](../usage/TOOLS.md) for the execution boundary.

### Code and diffs

In [Markdown](../reference/MARKDOWN.md), use a `FAINT` vertical rail and a
muted language label for fenced code. Leave the terminal background visible.
Keywords, strings and numbers use dedicated syntax roles. In unified diffs,
colour the added `+` in `GOOD` and the removed `-` in `BAD`, leaving the body in
`CODE_TEXT`. File headers, hunk headers and context are not changes. Rails
and language labels are display only; see [Copy](../usage/COPY_AND_EXPORT.md#copy).

## Panels

A panel takes the composer's place; see
[Terminal interface](../usage/INTERFACE.md#menus-and-panels). Keep the title,
filter, selected row, primary action and cancel hint together. Drop optional
movement hints first on narrow screens. A `┃` thumb in `MUTED` on a `│` track
in `FAINT` marks the visible part of a long list.

- **Commands.** Slash completion and Ctrl+G use a continuous list with
  descriptions. Align names with the first input cell. Highlight the focused
  row across its width, with a bold name and no leading chevron. Keep the
  description column fixed. A waiting command in Ctrl+G shows `after this turn`
  and cannot be selected. Slash completion can queue it.
- **Choices.** Focus is not the current setting or a recorded answer. Use
  `current` for the active value. In a question, `○` means unselected, `●`
  selected. `recommended` is a suggestion, not a selection. The title shows
  the question and its position in the request. In the transcript, inset each
  question and its highlighted answer by two cells. Leave a blank row between
  pairs. Markdown task lists still use `○` and `◉` with hanging wraps.
- **Work views.** Insert details immediately below the selected row, before
  the next item. Count items, not detail rows, for the list scrollbar.
  `/todo` shows the current plan, the completed count over non-cancelled tasks
  and the selected note (automatic for blocked tasks). `/agents` shows open
  assignments and their results or reasons for waiting. `/process` lists
  running processes before recent ones. Keep the selected output or error
  stream separate from the stop confirmation.

## Reading back and exit

A queued or paused draft owns the upper composer rule. When reading older
output, the lower rule shows `N below`, adding `· new` when more output arrives,
and the Alt+End shortcut. Use a free rule for a short notice. A warning or
error can move above the composer when both rules are occupied. An open menu
uses the rules for its own title and hints.

After the alternate screen closes, print only the resume command for a saved
conversation with messages. An empty exit prints nothing. A save failure
reports the error instead; see [Terminal interface](../usage/INTERFACE.md#quit).
