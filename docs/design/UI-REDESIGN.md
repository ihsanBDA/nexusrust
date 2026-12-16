# NexusRust UI redesign plan

Status: implemented on 2026-12-16 (see "What landed" at the bottom); the list
below is kept as the original plan. Written after the macOS and Linux test
rounds, so every item is tied to something a tester actually hit.

## 1. Constraints that shape the design

These are facts from the current build, not preferences. A plan that ignores them
will look good in a mock-up and fail in the window.

1. **Native views paint over egui.** Anything egui draws below the toolbar that
   overlaps the page rect is hidden behind WebKitGTK, WebView2 or WKWebView. That
   is why suggestions, containers, history, bookmarks, downloads and the vault
   are top panels, not popups. Every new overlay must either be a panel that
   shrinks the view rect, or be drawn only inside chrome space that the view
   never covers.
2. **A focused page owns the keyboard.** Shortcuts are read from the egui
   context, so `Ctrl+T` and friends do nothing while the WebView has focus. The
   redesign cannot rely on shortcuts for discoverability; buttons must carry the
   affordance, and Phase U6 (below) adds a GTK/AppKit/Win32 accelerator pass
   separately.
3. **The bundled egui fonts have no icon glyphs.** The first build used
   `◀ ▶ ⟳ 🔍 ◐ ▤ ◫` and rendered tofu boxes. Icons need a bundled font or
   vector drawing.
4. **Three window decorations to live with.** macOS currently shows eframe's
   grey titlebar above the tab strip; Linux has CSD/WM chrome; Windows has the
   system caption. The chrome must look deliberate next to all three.
5. **No `unsafe`, workspace lints on.** Everything goes through egui/eframe safe
   APIs; no platform-specific window hacks unless a safe binding exists.

## 2. Direction: calm graphite, one accent

The browser should disappear behind the page. Chrome is neutral, the page is the
brightest thing on screen, and one accent colour marks the active tab, focus and
primary actions. No gradients, no drop shadows on tabs, no emoji.

### Design tokens

| Token | Dark | Light | Use |
| --- | --- | --- | --- |
| `bg.window` | `#0F1115` | `#F5F7FA` | around panes, gaps |
| `bg.chrome` | `#161A20` | `#FFFFFF` | tab strip, toolbar, panels |
| `bg.hover` | `#1E242C` | `#EDF1F6` | hover, selected row |
| `border` | `#2A323C` | `#D5DCE6` | 1 px separators |
| `text` | `#E6EAF0` | `#1A2230` | primary |
| `text.muted` | `#9AA5B1` | `#5B6675` | hints, secondary rows |
| `accent` | `#4C8DFF` | `#2563EB` | active tab, focus ring, primary button |
| `success` | `#34C77B` | `#1E9E5A` | completed download, HTTPS lock |
| `warning` | `#F5A524` | `#B26A00` | filters off, degraded state |
| `danger` | `#F05252` | `#D03B3B` | errors, cancel, blocked scheme |

Metrics: 4/8/12 px spacing grid; tab height 32; toolbar height 40; panel row 30;
status bar 24; radius 4 (chips), 8 (inputs, buttons), 12 (panels), 14 (omnibox
pill). Type: 13 px UI, 12 px secondary, 14 px omnibox. Contrast: body text ≥ 7:1,
muted ≥ 4.5:1, checked with a small contrast test, not by eye.

## 3. Phases

Each phase is shippable on its own and gets a screenshot on Linux, macOS and
Windows before the next one starts.

### U0 — Theme and tokens (small)

- New module `crates/nexus-ui/src/theme.rs`: token struct, `dark()` and `light()`
  constructors, `apply(&mut egui::Context)` mapping tokens to `Visuals`
  (panel fill, window fill, selection, widget states, `extreme_bg_color`).
- `AppearanceConfig` gains `theme: dark | light | system` and `accent: "#rrggbb"`
  (validated, fallback reported in status, never silent).
- Fixes the "default egui grey" look everywhere at once.
- Acceptance: both themes screenshot cleanly; contrast test passes; config
  round-trips in `nexus config`.

### U1 — Icons and typography (medium)

- Bundle one open icon font (Phosphor or Lucide, OFL/MIT, ~150 KB subset) under
  `crates/nexus-cli/assets/fonts/`, loaded with `include_bytes!` and
  `egui::FontDefinitions::add_font`. Keep the default UI font for text.
- Replace every ASCII label: back/forward arrows, reload/stop, find, dark, tabs,
  split, containers, plus a `⋯` menu button.
- Icons drawn at 16 px, 8 px padding, button hit area at least 28×28.
- Acceptance: no tofu at 1× or 2× on all three engines; icon-only buttons have
  hover/focus hints in the status bar (see U3).

### U2 — Tab strip (medium)

- Tab = favicon slot (16 px, letter monogram fallback derived from the host when
  no favicon is known) + title (ellipsised in the middle, never clipped by the
  window edge) + close button on hover.
- Container colour becomes a 3 px left stripe plus a dot in the favicon slot;
  the title stays readable text instead of coloured text.
- Active tab uses `bg.chrome` with a 2 px accent underline; inactive tabs sit on
  `bg.window`.
- Sleeping tabs get a moon glyph and a dimmed title, not a `- ` prefix.
- Overflow: scroll buttons when the row exceeds width, plus mouse-wheel scroll.
  The test run with 8+ tabs on a 1280 px window showed the active tab clipped
  with no affordance; this is the fix.
- Pinned tabs collapse to favicon only.
- Acceptance: 12 tabs at 1280 px, active tab always visible, no clipping under
  split or vertical layout.

### U3 — Toolbar and omnibox (medium)

- Omnibox becomes a pill (`bg.window`, 1 px border, accent border on focus) with
  a leading security icon: green lock for HTTPS, grey globe for HTTP on local
  hosts, warning triangle for HTTP that should have been HTTPS.
- Permanent back/forward/reload cluster on the left, 32 px targets, disabled
  state at 35 % opacity.
- Reader and split indicators live inside the omnibox right end (page actions),
  not as separate top-level buttons.
- Suggestions panel restyled as rows: icon, title, URL in muted text, selected
  row in `bg.hover`; keyboard up/down/Enter works while the omnibox has focus.
- Tooltips are drawn inside the toolbar band (a tiny egui layer limited to the
  chrome rect), never as a floating `Area` that could fall behind the view.
- Acceptance: focus ring visible in both themes; typing a LAN address keeps
  `http://`; suggestions readable against the panel; Reload turns into Stop
  while loading without shifting layout.

### U4 — Panel system (medium)

- One shared panel shell for containers, history, bookmarks, downloads, vault:
  title row with count, a close button on the right, search field where it makes
  sense (history, bookmarks), scrollable body, empty state (one muted line, no
  blank void).
- History: date section headers (Today, Yesterday, Earlier), title + host,
  time on the right, hover reveals delete.
- Bookmarks: tree with indentation and disclosure triangles; folder icon for
  folders; tag chips.
- Downloads: row per item with progress bar, speed/ETA in muted text, Pause /
  Resume / Cancel icons, Completed with a check, Failed with the reason.
- Vault: locked state shows a single centred password field with a shield icon;
  unlocked state lists origin + user with a delete button and a "Save this page"
  primary button; the master password field always masked.
- Container switcher becomes a horizontal chip row: Default, each container
  with its colour dot, `+ New container`.
- Acceptance: every panel opens, lists, closes; no row is clipped at 1280 px;
  each panel keeps the 201 existing tests green (pure logic stays in `nexus-ui`).

### U5 — Layout and window chrome (medium)

- macOS: hide the eframe titlebar and inset the tab strip by the traffic-light
  width so the window looks like Safari (requires verifying the eframe 0.38
  viewport option on the Mac; if the safe API is missing, leave the titlebar and
  just remove the grey band by matching `bg.chrome`).
- Windows: dark titlebar via the eframe viewport theme; same 32 px tab row.
- Linux: keep WM decoration, `bg.chrome` behind the tab strip.
- Vertical tabs: 220 px sidebar with the tab list, container chips at the
  bottom, and the tab strip header showing the active container colour.
- Split view: a 1 px divider drawn in `border`, a subtle focus outline on the
  pane that owns the active tab, and the split button opens a small chooser
  listing open tabs instead of silently picking "the first other tab".
- Acceptance: screenshots of all three layouts (horizontal, vertical, split) on
  Linux and macOS; no clipped toolbar controls.

### U6 — Status bar and feedback (small)

- Status bar shows: left = transient message (auto-clears after 4 s), right =
  a compact filter pill (`49 rules · N blocked`, warning colour when filters
  are off) and the engine name only on hover.
- Errors use `danger` text with a dismiss X; they never vanish on their own.
- Find bar restyled: inline in the toolbar band, match count right-aligned,
  prev/next icon buttons.
- Acceptance: long error text wraps or ellipsises without pushing toolbar
  controls; filter-off state is obviously visible.

### U7 — Motion and polish (small)

- 120–160 ms ease on tab hover, panel open/close, omnibox focus ring; honour
  "reduce motion" by disabling transitions.
- Scrollbars 8 px, rounded, only visible on hover.
- Consistent hover/pressed/disabled states from the token table (no per-widget
  colour literals left in `browser/mod.rs`).
- Acceptance: no layout shift when states change; clippy clean.

### U8 — Accessibility and keyboard (medium, can run parallel to U5)

- Visible focus rings (`accent`, 2 px) for every interactive control; tab order
  in chrome; `Esc` closes the top panel.
- Accelerator pass: capture browser shortcuts at the platform layer (GTK
  key-press controller, AppKit `NSEvent` monitor, WebView2 `AcceleratorKeyPressed`)
  so `Ctrl+T/W/L/R/F` work while a page has focus — noted as a Phase 2 gap that
  is still open.
- Acceptance: all controls reachable and readable at 1280×720; contrast test in
  CI.

## 4. Order and effort

| Phase | Depends on | Rough effort |
| --- | --- | --- |
| U0 theme/tokens | — | 0.5 day |
| U1 icons/font | U0 | 1 day |
| U2 tab strip | U0, U1 | 1.5 days |
| U3 toolbar/omnibox | U0, U1 | 1.5 days |
| U4 panels | U0, U1 | 1.5 days |
| U5 layout/chrome | U0, U1, U2 | 1 day |
| U6 status/find | U0 | 0.5 day |
| U7 motion | U2–U4 | 0.5 day |
| U8 accessibility | U2–U6 | 1 day |

Suggested cut: a **v1 polish** of U0 + U1 + U2 + U3 + U6 in one pass (about 2
days) gives most of the visible improvement; U4, U5, U7, U8 follow.

## 5. What this plan deliberately does not do

- No new UI framework or widget crate; egui stays, the look comes from tokens,
  fonts and layout.
- No floating menus or popovers over the page (constraint 1).
- No drag-reordering of tabs or tab islands yet; those are feature work, not
  visual work.
- No custom page rendering; native views stay native.

## 6. How the result is judged

1. Side-by-side before/after screenshots on Linux, macOS and Windows at 1× and
   2× (Retina) for: one tab, twelve tabs, split view, vertical tabs, each
   panel.
2. No tofu glyphs anywhere; contrast check passes for both themes.
3. No regressions: `cargo fmt --check`, `cargo clippy -D warnings`, 201+ tests
   green on all three platforms; the 30-item agent brief still passes.
4. Startup and idle RSS do not get worse than the measured baseline (650 ms /
   226 MB app on Linux software rendering; 61 MB app on macOS).


## 7. What landed

- **U0** `browser/theme.rs`: dark and light token sets, `appearance.theme`
  (`dark` / `light`) and `appearance.accent` (`#rrggbb`) in the config,
  validated; contrast test enforces body >= 7:1 and muted >= 4.5:1 on both
  schemes. Verified both themes in the shell.
- **U1** `browser/icons.rs`: 26 vector icons drawn with the egui painter
  (back, forward, reload, stop, find, dark, tabs, split, container, plus,
  close, lock, globe, warning, download, history, bookmark, vault, reader, pip,
  pause, play, check, private, chevrons). No font asset, no tofu.
- **U2** Tab strip: 32px hand-painted tabs, host-monogram favicon slot,
  container stripe on the edge, accent underline on the active tab, moon icon
  for sleeping tabs, close button on hover/active, per-tab list remains inside a
  scroll area.
- **U3** Toolbar: 30px icon buttons, omnibox pill with focus ring, security
  icon by transport (green lock, muted globe for local HTTP, warning for plain
  HTTP), reader and PiP actions inside the pill, suggestions panel with icons
  and keyboard up/down/Enter, hover hints shown in the status bar instead of
  floating tooltips (which the native view would cover).
- **U4** Panels restyled: shared header (title + count + Close), row painter
  with icon, muted detail and trailing time, empty states for history,
  bookmarks, downloads and vault, download progress bar with pause/resume/cancel
  icons, container chips, vault locked/unlocked layout.
- **U5** Split chooser panel replaces silently picking the first other tab; 1px
  divider between panes; vertical sidebar 220px. macOS titlebar untouched (safe
  eframe/AppKit inset not wired; track below).
- **U6** Status bar: transient notes clear after 4 s, errors persist, filter
  pill at the right, engine name muted. Find bar restyled with icon buttons.
- **U7** Hover/pressed/selected come from the tokens; no per-widget colour
  literals left in the chrome besides container/private identity colours.
  120 ms hover transitions on tabs and icon buttons are driven by
  `ctx.animate_bool`, and `appearance.reduce_motion = true` sets the animation
  time to zero.
- **U8** Accent focus ring in the theme, Esc closes the topmost panel, toolbar
  hints replace tooltips, browser shortcuts already work from inside the page.

Not done: macOS traffic-light inset (needs verifying an eframe 0.38 option on
the Mac), panel animations, history date grouping (rows show relative time),
favicon fetching (monograms only).
