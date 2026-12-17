# RustTorrent visual design guideline

This is the reference for how every part of the window looks. Read it before you add or
change anything that draws (`crates/app`). When the code and this file disagree, the code
is wrong unless the change to this file is part of the same pull request.

The goal is one app, not a set of screens: the same text sizes, colours, spacing, buttons
and window layout wherever the user looks, in the dark and the light theme alike.

`scripts/check-design.sh` (run in CI) catches hard-coded colours, text sizes, fonts, gaps,
margins and in-window dialogs. `scripts/shots.sh <dir>` pictures the main tabs, Settings
pages and dialogs in both themes. It does not cover passing states: the quit and
downloads-finished windows, banners, partial progress or a torrent being created. Check
those by hand when you change them.

---

## 1. Principles

1. **One source of truth.** Sizes, colours, spacing and radii come from `crates/app/src/theme.rs`.
   No `Color32::from_rgb`, `.size(n)`, `FontId::proportional(n)`
   or bare spacing numbers anywhere else. If a value is missing, add a token; do not inline it.
2. **Meaning, not paint.** Code asks for a role (`danger`, `section`, `caption`), never a
   colour or size. The theme decides what that role looks like in dark and light.
3. **Hierarchy by size and colour.** egui's default font has a single weight, and
   `.strong()` only picks the brighter text colour — it is not bold. So the levels of the
   type scale differ in size, and emphasis comes from the strong/normal/weak colours.
4. **Quiet by default.** Colour is for state and for things that need attention. Plain
   text is the normal text colour; labels and help are weak; only state, errors and the
   one primary button carry colour.
5. **Readable first.** Nothing smaller than 11 px. Text contrast at least 4.5:1, fills
   and graph lines at least 3:1, in both themes.
6. **Every window is a native window.** Dialogs, Settings, Statistics and the Log open
   through `crate::window` so they all have the same frame, padding and close behaviour.

---

## 2. Typography

### 2.1 Type scale

The whole app uses five sizes. Each has a role; pick by role, never by look.

| Token (role)        | egui text style                | Size  | Colour            | Used for |
|---------------------|--------------------------------|-------|-------------------|----------|
| `title`             | `TextStyle::Heading`           | 18 px | strong            | Settings page title, dialog heading in an in-window modal, the "could not start" screen |
| `section`           | `TextStyle::Name("Section")`   | 15 px | strong            | A heading for a part of a page or dialog; the selected torrent's name in the details panel |
| `body`              | `TextStyle::Body` / `Button`   | 13 px | normal            | All ordinary text, buttons, inputs, table cells, tabs, list items |
| `caption`           | `TextStyle::Small`             | 11 px | weak              | Help notes under a control, status bar, legends, progress-bar text, graph labels, file sizes in dense lists |
| `mono`              | `TextStyle::Monospace`         | 12 px | normal            | The log, hashes, certificate fingerprints, addresses the user may copy |

Group labels (the small headings over lists: sidebar "Status", "Categories", "Tags";
Settings nav "General", "Transfers", …) are `body` size in the **weak** colour,
written in sentence case. No all-caps headings.

Rules:

- `TextStyle::Small` is set to 11 px (egui's default of 9 px is too small to read).
  Keep using `.small()`; it now means `caption`.
- Do not call `.size(n)` or build `FontId`s outside `theme.rs`. Painter text (graphs,
  piece map) uses `theme::font::caption()`.
- `.strong()` is for: the torrent name in the details panel, the primary button label
  (until the button is filled, see 5.1), and the speeds in the toolbar. Nothing else
  needs it: a heading already has its own style.
- `.weak()` is for: keys in key/value lists, group labels, notes, empty states,
  "none"/"–" placeholders, and secondary columns (file size next to a file name).
- Italics are not used.

### 2.2 Font

egui's built-in font (`default_fonts`) plus system fonts loaded on demand for scripts it
lacks (`system_fonts`). This is a deliberate choice (see `docs/designs/rusttorrent.md`):
the app does not try to look native. If the font is ever changed, change it in
`theme::install` only and re-take every screenshot.

### 2.3 Numbers

- Sizes and speeds come from `rusttorrent_core::format` (`bytes`, `speed`, `ratio`,
  `duration`). Never format them by hand.
- Nothing / not known is an en dash `–`, weak.
- Percent: one decimal in progress bars (`42.5%`), none elsewhere.
- Units go with the value (`0 KiB/s` as the field's suffix), not in a heading above it.

---

## 3. Colour

### 3.1 Base surfaces (egui visuals, set in `theme::install`)

| Role                | Dark                 | Light                | egui field |
|---------------------|----------------------|----------------------|------------|
| Panel / window      | `#1B1B1B` (27)       | `#F8F8F8` (248)      | `panel_fill`, `window_fill` |
| Inset (fields, tracks, graph background) | `#0A0A0A` (10) | `#FFFFFF` | `extreme_bg_color` |
| Striped row         | egui `faint_bg_color` | egui `faint_bg_color` | — |
| Separator / border  | egui default         | egui default         | `widgets.noninteractive.bg_stroke` |
| Text strong / normal / weak | egui defaults | egui defaults       | — |

These stay egui's defaults; they are listed so nobody hard-codes them.

### 3.2 Accent and selection

The accent is the app's blue, the same blue as "Downloading". It replaces egui's
teal selection so the selected row, the selected tab, the selected sidebar item and
focused fields all match the state colours.

| Role                    | Dark        | Light       | egui field |
|-------------------------|-------------|-------------|------------|
| `accent`                | `#409CFF`   | `#1F6FD1`   | — (palette) |
| Selection fill          | `#1F4F85`   | `#CFE3FF`   | `selection.bg_fill` |
| Selection text / stroke | `#FFFFFF`   | `#0B3D7A`   | `selection.stroke` |
| Hyperlink               | = accent    | = accent    | `hyperlink_color` |
| Focus ring of a field   | = accent    | = accent    | `widgets.active/hovered` stroke as egui draws it |

Rule: a selected row keeps its normal text colours; only the fill changes. The state dot
in a selected row keeps its state colour.

### 3.3 Semantic colours

Every coloured thing in the app takes one of these roles. Each role has its own dark and
light value, chosen by hand — there is no runtime darkening (`comfort::ink` goes away).

| Role        | Dark       | Light      | Means | Used for |
|-------------|------------|------------|-------|----------|
| `danger`    | `#F05A5A`  | `#C9372C`  | Something failed or is blocked | Error state, error notices, "Feeds !", settings problems, the destructive button |
| `warning`   | `#F08C32`  | `#AD5600`  | Works, but the user should know | Low availability, notification permission missing, copies < 1 |
| `success`   | `#34C77B`  | `#1B7F48`  | Done / healthy | Seeding state, upload speed, "many peers" |
| `info`      | = accent   | = accent   | In progress | Downloading state, download speed, pieces done |
| `busy`      | `#E6AA3C`  | `#9A6400`  | Working on its own, wait | Fetching info, Checking, Moving |
| `neutral`   | `#96969E`  | `#6B6B73`  | Stopped by the user | Paused |
| `queued`    | `#AA8CEB`  | `#7A55C9`  | Waiting its turn | Queued, Scheduled, slow-mode notice |
| `complete`  | `#78C8BE`  | `#257A72`  | Finished, not seeding | Completed |
| `highlight` | `#FFCC00`  | `#B07F00`  | Happening right now (fills only, never text) | Pieces being downloaded on the piece map |

Light values meet these targets against `#F8F8F8` and `#FFFFFF`; `theme.rs` has a test
that checks it (text ≥ 4.5:1, fills ≥ 3:1). Change a colour here and there together.

State → role, the only mapping (`theme::state_color(State)`):

| State | Role |
|-------|------|
| Downloading | `info` |
| Seeding | `success` |
| Paused | `neutral` |
| Queued, Scheduled | `queued` |
| FetchingInfo, Checking, Moving | `busy` |
| Completed | `complete` |
| Blocked, Error | `danger` |

Download is always `info` blue and upload always `success` green: in the toolbar, the
graph, Statistics and the peers list.

### 3.4 How to use colour on text

- Coloured text is `body` or `caption` in a role colour. Never a role colour on a
  `section` or `title`.
- Errors in a form go right under the field they are about, `caption`, `danger`.
- A whole-window problem is a banner (5.6), not coloured text in an empty panel.
- Fills derived from a role use the role colour itself; do not dim it with
  `gamma_multiply` to make a "softer" variant. If a softer fill is needed, add a token
  (`theme::tint(role)` = role at 15 % over the panel) and use that everywhere.

---

## 4. Spacing, size and shape

### 4.1 Spacing scale

Use only these steps: **2, 4, 8, 12, 16, 24** (tokens `space::XXS … XL`).

| Use | Value |
|-----|-------|
| Between a control and its note | 2 |
| Between related controls in a group (egui `item_spacing.y` is 3; leave it) | default |
| Between groups inside a section | 8 |
| Before a `section` heading | 16 (after it: 4) |
| Window padding (every dialog, Settings page, Statistics, Log) | 16 |
| Settings nav padding | 12 |
| Top bar / status bar vertical padding | 8 / 4 |
| Empty state from the top of its panel | 24 |

Grids:

- **Form grid** (label column, control column): `spacing([12, 8])`, labels in normal
  colour, left aligned, one label column per dialog so every field lines up.
- **Key/value grid** (read-only facts: details Overview, Statistics): `spacing([24, 6])`,
  keys weak.
- Use one grid per section, not one per row, so columns line up across a section. When
  several sections must line up (the Limits dialog), give the label column a fixed
  width (`theme::LABEL_W` = 180).

### 4.2 Sizes

| Thing | Size |
|-------|------|
| Main window | opens 1180 × 760, min 860 × 520 |
| Sidebar | 170 wide |
| Details panel | 230 high, min 140 |
| Settings window | 760 × 560, nav 200 wide |
| Dialog width S — confirm, rename, name | 380 |
| Dialog width M — forms (Add torrent, Limits) | 480 |
| Dialog width L — lists (Add choices, Create torrent, Feeds) | 560 |
| Statistics | dialog width M, height follows contents |
| Log | 680 × 420 |
| Control height | egui `interact_size.y` (20) |
| Settings nav item | 28 high |
| Progress bar in a list row | 12 high |
| Progress bar in the details panel | 16 high |
| Piece-map strip | 12 high |
| Toolbar graph | 90 × 20 |

### 4.3 Shape

| Thing | Radius |
|-------|--------|
| Buttons, fields, selectable items, progress bars | egui widget default (4) |
| Windows, menus, popups | egui default (6) |
| Painted strips, graph background | 3 (`theme::RADIUS_PAINT`) |
| Legend swatches (9 × 9) | 2 |

Strokes: 1 px for separators and borders, 1.5 px for graph lines, 1 px dashed for peaks.

---

## 5. Components

Each of these has one helper in `theme.rs` (or the named module) and is drawn only
through it.

### 5.1 Buttons

| Kind | Look | When |
|------|------|------|
| Primary | light-theme accent fill (`#1F6FD1`) in both themes, white text (`theme::primary_button`) | The one action a dialog exists for: Add, Save, Create, Quit. At most one per window. |
| Destructive | light-theme danger fill (`#C9372C`) in both themes, white text (`theme::danger_button`) | Primary action that deletes: "Remove and delete files". Plain "Remove" (keeps files) stays primary. |
| Secondary | egui default button | Everything else: Cancel, Close, Preview, Reload |
| Small | `ui.small_button` | Inline in dense lists only: "+" by a group label, All/None, Play/Copy link |
| Toolbar | egui default button, no ellipsis | Top bar |

Button row of a dialog: right aligned, primary rightmost, Cancel/Close left of it,
spacing 8, separated from the content above by 12. Extra actions ("+ Add feed",
"Read all now") sit at the left end of the same row. A message about why the primary
button is disabled sits left of the buttons, `caption`, `danger`.

Labels: sentence case, a verb ("Save", "Add", "Remove"), never "OK". End with "…" when
the button opens another window or a file picker that asks for more before anything
happens ("Settings…", "Show log…", "Choose file…", "Edit trackers…"). Toolbar buttons
and menu headers (`Change ▾`) have no ellipsis.

### 5.2 Text fields and numbers

- Single-line fields: `desired_width(f32::INFINITY)` in a dialog, unless the value is
  short (ports, numbers): then 80.
- Hint text says what goes there ("/path/to/program", "optional"), not instructions.
- Number fields are `DragValue`s with the unit as suffix (`" KiB/s"`, `" min"`); "0 means
  no limit" is a note under them, not part of a heading.
- Times use `settings::time_edit` everywhere (Settings and the Limits dialog).

### 5.3 Choices

- On/off: checkbox, label says what "on" does.
- One of a few (≤ 4) visible options: radio buttons, vertical unless they are short
  words that fit one line (the theme choice).
- One of many: `ComboBox`.
- Day-of-week pickers: selectable labels in a row, the same widget in Settings and
  Limits.
- Options that only apply when a box is ticked stay visible but disabled
  (`add_enabled`), indented 16 under it.

### 5.4 Lists and tables

- Lists of many rows with columns use `egui_extras::TableBuilder`, striped. Row height:
  26 in the torrent list (it holds a progress bar), 20 in the peers and files lists.
  The files list puts the name first, then size, progress, priority and actions.
- Column headers: `body`, strong colour, 24 high; the sorted column shows ` ▲`/` ▼`
  after its name.
- Numbers line up on the right in their column; text lines up on the left.
- The first column of a torrent row is the state dot `●` in its state colour.
- Selected rows: selection fill only (3.2).
- Empty list: the empty state (5.8) in the table area.

### 5.5 Progress

One widget, `theme::progress(ui, fraction, fill, height, text)`. `fill` is a colour,
usually `theme::state_color(ui, state)`. `text` is an `Option<String>`: `None` draws no
text.

- Track: inset colour with a 1 px border (the inset colour is white in the light theme).
  The border is drawn over the fill, so a full bar keeps it.
- Fill: the state's role colour, full strength. Radius 4.
- The fill is clipped to the track, so at 0–3 % it is a thin sliver, never a round blob.
- Text inside: `caption`, centred: the strong text colour over the track, and white or
  near-black (whichever contrasts more, `theme::text_on`) over the fill. In rows: `42.5%`, or the
  state word plus percent when the state matters (`Queued 30%`). Files list: no text.
- Heights: 12 in rows (torrent list, files), 16 in the details panel.

### 5.6 Banners

For a problem that affects the whole window (traffic blocked, engine stalled, an update
ready): `theme::banner(ui, role, text, action)`.

- A full-width frame under the top bar, fill = `theme::tint(role)`, inner margin
  `[16, 8]`, no border.
- Text `body`, normal colour (not coloured text), action button at the right end.
- At most one banner per role; the most severe one first.

### 5.7 Notes and messages

- Help text under a control: `theme::note(ui, text)` — `caption`, weak, 2 px below the
  control, starting at the control's left edge. One or two sentences.
- Inline error: `theme::error_note(ui, text)` — `caption`, `danger`.
- Inline warning: `theme::warning_note(ui, text)` — `caption`, `warning`.
- Status bar notices: `caption`; weak for news, `danger` for errors.
- Tooltips: `body`, plain sentences, explain the number or the control. Every
  custom-painted widget also gets an accessible name (`comfort::name`).

### 5.8 Empty states

`theme::empty(ui, text)`: centred across, 24 px from the top, `body`, weak, one or two short lines that say what
is missing and how to fill it ("No torrents yet. Drop a .torrent file here, or click
“+ Add torrent”.").

### 5.9 Sections and pages

- A Settings page: `title` (18) at the top, separator, then sections.
- Every part of a page or dialog that has a name starts with `theme::section(ui, text)`
  (16 above, `section` style, 4 below). This includes the Limits dialog, Statistics,
  "When downloads finish", "Appearance and system" and "Remote control" — they must not
  use weak body text as a heading.
- A page with only one part has no section heading.

### 5.10 The details panel

- Torrent name: `section` style, truncated, full name on hover.
- Tabs: selectable labels (Overview, Files, Peers, Trackers), then a separator, then the
  state word in its state colour.
- Overview: progress (16 high), piece map, then a three-pair key/value grid.

### 5.11 Graphs and the piece map

- Background: inset colour, radius 3. Download line `info`, upload line `success`,
  area under the download line = `info` at 25 % alpha. Peaks: dashed, role colour at
  70 % alpha. Labels: `caption`, weak; peak values in their role colour.
- Idle graph: draw the "idle" label and a weak baseline only — no coloured line along
  the bottom, which reads as a focused text field.
- Piece map: done = `info`, now = `highlight` (3 px band along the top), availability
  `danger` (no peer) → `warning` (one peer) → `success` (many). Legend: 9 × 9 swatches,
  radius 2, `caption` labels.

### 5.12 Windows

- Any dialog: `crate::window::dialog(ctx, id, title, width, body)` with a width from 4.2.
- Statistics: `crate::window::dialog`, width M; its contents have a fixed size.
- Settings, Log: `crate::window::show`.
- The window title is the dialog's question or name ("Remove torrent?", "Create torrent");
  the body does not repeat it as a heading.
- No `egui::Window` or `egui::Modal` for app dialogs. (Exception allowed only while a
  native window cannot be used, and then it must use the same widths, padding and
  button row.)
- Esc closes any window; the close button equals Cancel.

---

## 6. Words

- Sentence case everywhere: buttons, tabs, headings, columns, menu items.
- Short plain sentences; say what happens, not how it is built.
- "torrent" for the item, "download" for the transfer, "files" for its contents.
- Use "Mac" in macOS-only text and "computer" otherwise, as the code already does.
- Glyphs in use, and only these: `●` state dot, `↓` `↑` directions, `▾` menu, `▲` `▼`
  sort, `+` add, `!` problem marker, `·` separator in a line of facts, `–` nothing, `…`.

---

## 7. Checklist for any UI change

1. No new `Color32::from_rgb`, `.size(`, `FontId::`, or spacing number outside
   `theme.rs` (`scripts/check-design.sh` checks this).
2. Every heading is `title` or `section`; every help line is a note; every error uses
   `danger`.
3. Dialog: right width class, 16 padding, button row as in 5.1, opened through
   `crate::window`.
4. Pictures of the changed screen in **both** themes, taken with the `shot` feature:

   ```bash
   cargo build -p rusttorrent --features shot
   RUSTTORRENT_DATA_DIR=<scratch data dir> RUSTTORRENT_SHOT=out.png \
     RUSTTORRENT_SHOT_THEME=light RUSTTORRENT_SHOT_TAB=settings \
     RUSTTORRENT_SHOT_PAGE="Network" target/debug/rusttorrent
   ```

   `RUSTTORRENT_SHOT_TAB` takes `overview`, `files`, `peers`, `trackers`, `settings`,
   `feeds`, `add`, `quit`, `limits`, `stats`, `log`, `create`, `creating`.
5. `cargo clippy --workspace --all-targets -- -D warnings`.
