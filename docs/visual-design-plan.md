# Plan: one consistent look

This plan brings the app in line with [visual-design.md](visual-design.md). It starts
with what the audit found (December 2026, version 0.15.5, every screen pictured in both
themes with the `shot` feature), then lists the work in phases. Each phase is one pull
request that leaves the app working and looking at least as good as before.

Delete this file once every phase has landed; the guideline stays.

---

## Part A. What the audit found

The app is close: it uses egui's widgets throughout, the main window is well laid out,
and the Settings window is already structured. What makes parts feel "not of the app" is
that each file chose its own sizes, colours and headings. Nothing sets them centrally —
there is no `set_style`/`set_visuals` call; everything is egui's defaults plus local
overrides.

### A1. Text sizes: eight sizes, two of them too small

| Size | Where |
|------|-------|
| 9 px (egui `Small`) | All `.small()` text: notes under settings, status bar, sidebar "STATUS"/"CATEGORIES", piece-map labels and legend, Statistics footnote — about 40 places. Hard to read on a normal display. |
| 10 px | Graph labels (`comfort.rs:501`) |
| 11 px | Progress-bar text (`app.rs:310`, `app.rs:719`), the log (`comfort.rs:384`) |
| 13 px | Body (egui default); Settings nav group labels (`settings.rs:248`) |
| 14 px | Settings section headings (`settings.rs:88`) |
| 15 px | Torrent name in the details panel (`app.rs:683`) |
| 18 px | `ui.heading` in the Quit dialog (`app.rs:1557`) and the start-failure screen |
| 20 px | Settings page title (`settings.rs:296`) |

### A2. Headings: four different ways to start a section

- Settings pages mostly use `part()` — 14 px strong (`settings.rs:86`).
- "When downloads finish" (`comfort.rs:810`, `comfort.rs:835`), the "Look" part of
  "Appearance and system" (`comfort.rs:872`), the Limits dialog (`limits.rs:33,80,94`)
  and Statistics (`comfort.rs:245,253,266`) use **weak body text** as headings, so they
  look like help text. "Appearance and system" mixes both styles on one page.
- The sidebar uses 9 px ALL CAPS ("STATUS", "CATEGORIES", "TAGS", `app.rs:576,596`);
  the Settings nav uses 13 px sentence case, with a comment that small capitals read as
  cramped (`settings.rs:246`). Same job, two looks.
- "Remote control" has no headings at all.

### A3. Colour: no palette, and light mode darkens at run time

- State colours live in `app::color` (`app.rs:14`); download/upload colours are copied
  again in `comfort.rs:427-428`; piece-map and warning colours are literals in
  `comfort.rs:577-591,771,817`; `make.rs:139` has its own red.
- **Three different error reds:** `color(State::Error)` (240, 90, 90),
  `visuals.error_fg_color` (egui's pure #FF0000, in `add_dialog.rs:162`, `feed_ui.rs:24,66`,
  `network.rs:77`, `settings.rs:234`), and `make.rs:139` (220, 80, 70).
- **Two warning colours:** amber (230, 170, 60) for "notifications don't work"
  (`comfort.rs:817`) and orange (240, 140, 50) for low availability (`comfort.rs:771`).
- Light theme: `comfort::ink` multiplies every colour by 0.72. Some come out muddy
  (the purple and teal states), and the egui default selection makes the selected row
  light blue with **blue text**, which competes with the blue "Downloading" state.
- Selection is egui's teal (0, 92, 128) — a different blue from the app's own blue
  (64, 156, 255) right next to it in the same row.

### A4. Windows: three kinds of dialog

- Most dialogs are native windows through `crate::window` (good).
- "Quit RustTorrent?" is an in-window `egui::Modal` (`app.rs:1555`) with a 18 px heading
  inside the body — it looks like it belongs to another app.
- "All downloads finished" (error and countdown) are in-window `egui::Window`s
  (`comfort.rs:159,185`).
- Widths are all different: 320, 360, 380, 420, 460, 480, 520, 560.
- Padding: 8 px in dialogs (`window.rs:7`), 20 × 16 on Settings pages — the dialogs
  feel cramped next to Settings.

### A5. Components drawn differently in each place

- **Progress bars:** 14 px with fill at 75 % strength in the list (`app.rs:299`),
  18 px at 80 % in Overview (`app.rs:716`), 10 px with egui's own fill in Files
  (`app.rs:953`). At 0 % egui draws a round blob at the left end.
- **Primary buttons** are only distinguished by `.strong()` text, which in egui is a
  slightly brighter grey: Save and Cancel look almost the same. "Remove and delete
  files" looks like any other button.
- **Whole-window problems** (traffic blocked, engine stalled, `app.rs:2193-2216`) are
  coloured bold text on the plain panel, not a banner.
- **The Limits dialog** repeats part of Settings ("Speed and schedule", "Queue and
  seeding") but differently: units in the heading ("in KiB/s") instead of as a field
  suffix ("0 KiB/s"), three grids whose columns don't line up (fields at three different
  x positions), different help-text style.
- **Files tab:** the file name comes last, after the checkbox, progress, priority, size
  and two buttons, so names don't line up with the details above and are cut first.
- **Toolbar graph** when idle draws its download line along the bottom edge in blue,
  next to the search field, so it reads as a second, focused text field.

### A6. Words

- Ellipses are used inconsistently: "Show log…", "Settings…" (banner), "Edit trackers…"
  have them; "Show Log" (stalled banner, `app.rs:2211`, also title case) does not.
- "0 means no limit" appears as a heading in Limits and as a note next to the field in
  "Queue and seeding".

---

## Part B. The work

Order matters: phase 1 creates the tokens every later phase uses. Phases 2–6 are
independent of each other after phase 1 and can be done in any order (or in parallel
branches that touch different files, as noted). Phase 7 locks it in.

Before starting, take the **baseline pictures** (B.0) so every phase can be compared.

### B.0 Baseline pictures (no code change)

A throwaway data folder with three sample torrents (one downloading, two seeding) and one
category, then every screen in both themes:

- Main window on each details tab: `overview`, `files`, `peers`, `trackers`.
- Dialogs: `add` (with `RUSTTORRENT_SHOT_ADD` set to a `.torrent` file), `create`,
  `feeds`, `limits`, `quit`, `stats`, `log`.
- Settings, each page: `RUSTTORRENT_SHOT_TAB=settings RUSTTORRENT_SHOT_PAGE="<page name>"`.

A small script for this goes in `scripts/shots.sh` (part of phase 7, but it is fine to
write it first). Pictures are not committed; they are for comparing before and after.

### Phase 1 — `theme.rs`: tokens and install (foundation)

Files: new `crates/app/src/theme.rs`; `main.rs` (module); `comfort.rs` (call
`theme::install` where the theme is set today, `comfort.rs:96-104`).

1. `theme::install(ctx)` — for **both** `egui::Theme::Dark` and `Light`
   (`ctx.style_mut_of(theme, …)`):
   - text styles: Small 11, Body 13, Button 13, Heading 18, Monospace 12, and
     `TextStyle::Name("Section")` 15;
   - selection fill/stroke and hyperlink colour from 3.2 of the guideline.
   Call it once at start-up (in `App::new` via the creation context) — not every frame.
2. `Palette` with the roles from 3.3 for dark and light; `theme::palette(ui)` picks by
   `ui.visuals().dark_mode`. `theme::state_color(ui, State)` replaces `app::color`.
3. Tokens: `space::{XXS=2, XS=4, S=8, M=12, L=16, XL=24}`, `LABEL_W`, `RADIUS_PAINT`,
   dialog widths `DIALOG_S/M/L`, `font::caption()` for painter text.
4. Helpers with no callers yet: `section`, `note`, `error_note`, `warning_note`,
   `group_label`, `empty`, `primary_button`, `danger_button`, `button_row`, `banner`,
   `tint`, `progress`.
5. Unit tests: every palette colour meets its contrast target against the panel and
   inset colours of its theme (WCAG relative luminance, ≥ 4.5 for text roles, ≥ 3 for
   `highlight`). This test is what keeps the light theme readable.

Visible change: all `.small()` text grows from 9 to 11 px, selection colour changes.
Check the status bar, piece-map legend and Settings notes still fit at 860 px width.

### Phase 2 — colour pass

Files: `app.rs`, `comfort.rs`, `make.rs`, `add_dialog.rs`, `feed_ui.rs`, `network.rs`,
`app/settings.rs`, `app/limits.rs`, `menu_bar.rs` if it draws colours.

- Replace `color()` and `ink()` with `theme::state_color` / `theme::palette`. Delete
  `ink`, the `LIGHT` flag and the `DOWN`/`UP` copies.
- Every error → `danger` (removes egui's #FF0000 and `make.rs:139`).
- Both warnings → `warning`; busy states → `busy`.
- Selected rows: drop the per-dot override at `app.rs:582` so selected filters keep the
  state colour; the row text stays its normal colour.
- Progress fills use the role colour at full strength (no `gamma_multiply`).

### Phase 3 — typography and headings

Files: `app.rs`, `comfort.rs`, `app/settings.rs`, `app/limits.rs`, `network.rs`.

- Remove every `.size(n)`: progress text → `caption`; log → `mono`; details-panel name →
  `section`; Settings page title → `title` (20 → 18); `part()` → `theme::section`
  (14 → 15); nav groups and sidebar groups → `theme::group_label` (sentence case:
  "Status", "Categories", "Tags").
- Every weak-text heading from A2 becomes `theme::section`: Limits (3), "When downloads
  finish" (2), "Look", Statistics (2). Give "Remote control" sections
  ("Access", "Addresses").
- Notes: `settings::note` and the scattered `.small().weak()` labels → `theme::note`.

### Phase 4 — components

Files: mostly `app.rs`; `make.rs`, `add_dialog.rs`, `app/limits.rs`, `comfort.rs`.

- **Buttons:** every dialog's main action → `theme::primary_button`; "Remove and delete
  files" → `theme::danger_button`; button rows through `theme::button_row` (right
  aligned, primary last, extras at the left).
- **Progress:** one `theme::progress` for the list (12), Overview (16) and Files (12,
  no text), with the fill clipped to the track (no blob at 0 %).
- **Banners:** blocked, stalled and the update bar (`app.rs:502`) through
  `theme::banner`.
- **Files tab:** move to a `TableBuilder` with columns name, size, progress, priority,
  actions — name first, so it lines up and is the last thing cut.
- **Toolbar graph:** idle state draws only a weak baseline.
- **Limits dialog:** one label column of width `LABEL_W` across its three sections;
  speeds as `DragValue` with `" KiB/s"` suffix like the Speed page; "0 means no limit"
  as a note.
- **Empty states:** table, details panel, peers, trackers, feeds, categories through
  `theme::empty`.

### Phase 5 — windows

Files: `window.rs`, `app.rs`, `comfort.rs`, every `window::dialog` caller.

- `window::MARGIN` 8 → 16, so dialogs match Settings' page padding. Settings page frame
  uses `space::L` too (20 × 16 → 16 × 16).
- Dialog widths to the three classes: S 380 (remove, rename, name), M 480 (add link,
  limits), L 560 (add choices, create, feeds).
- "Quit RustTorrent?" → `window::dialog` (S). It is shown from the quit flow
  (`app.rs:1553`); keep its behaviour (Cancel, Quit, Esc) and the macOS menu path that
  sets `QUIT_ASKED`. Test: Cmd-Q while downloading, close button while downloading,
  both themes.
- "All downloads finished" error and countdown → `window::dialog` (S), still counting
  down once a second.
- Window titles carry the question; remove the repeated heading inside the body.

### Phase 6 — spacing and words

Files: all UI files; small diffs.

- Every `add_space(n)` → a `space::` token (3 → 4, 6 → 8, 10 → 12, 14 → 16, 20 → 24, 40 →
  24 for the start-failure screen).
- Grids: form grids `[12, 8]`, key/value grids `[24, 6]`.
- Ellipses per guideline 5.1 ("Show log…" in the stalled banner, sentence case).
- Check every label against section 6 of the guideline.

### Phase 7 — guardrails

- `scripts/check-design.sh`: fails if `Color32::from_rgb`, `Color32::from_gray`,
  `.size(`, `FontId::` or `egui::Window::new`/`egui::Modal::new` appear in
  `crates/app/src` outside `theme.rs` (with an allow-list comment marker for the rare
  justified case). Run it in CI next to clippy.
- `scripts/shots.sh`: the B.0 picture set, written to a folder given as its argument.
- Add the guideline to `CLAUDE.md` (done with this plan) so every later change reads it.

---

## Part C. How each phase is checked

1. `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
2. `scripts/shots.sh` (or the B.0 commands) in both themes; compare with the baseline,
   screen by screen. Look in particular at: text that no longer fits (status bar, piece
   legend, nav at the minimum window size 860 × 520), light-theme contrast, and that
   the selected row is still clearly selected.
3. Run the real app once (`./scripts/bundle-macos.sh`) for the things pictures don't
   show: native window placement and padding, Esc/close on each dialog, the quit flow,
   the menu-bar icon.
4. VoiceOver spot check on custom-painted widgets (graph, piece map) — names unchanged.

## Part D. Order and size

| Phase | Depends on | Touches | Size |
|-------|-----------|---------|------|
| 0 Baseline | — | nothing | small |
| 1 Tokens | — | new file, `comfort.rs` | medium |
| 2 Colour | 1 | many files, small edits | medium |
| 3 Type & headings | 1 | settings, limits, comfort, app | medium |
| 4 Components | 1 (best after 2) | app.rs mainly | large |
| 5 Windows | 1 | window.rs, app.rs, comfort.rs | medium |
| 6 Spacing & words | 1 | all, small | small |
| 7 Guardrails | 2–6 | scripts, CI | small |

Phases 2, 3 and 5 can run side by side; 4 and 6 touch `app.rs` heavily, so do them
one after the other.
