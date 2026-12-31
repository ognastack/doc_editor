# UX guide (kept by the UI/UX task)

The UI/UX stage designs the editor's user experience. This file is its memory: the principles it designs by, the design system as it stands, and what each review found. Issues hold the proposals; this file holds the picture.

## Principles
1. **Readable first.** Every piece of text a user needs passes WCAG AA (4.5:1, or 3:1 for large text and controls) in every built-in theme and mode. Meaning is carried by style or shape, never by fading.
2. **The agent's state is obvious.** Whether an agent is running, waiting for you, or done, and what it changed, can be seen at a glance from the panel header and the status bar.
3. **You approve what you can see.** Nothing you're asked to approve is cut off, hidden or ambiguous (see #101).
4. **One way to look, one way to say it.** A control looks, is named and behaves the same everywhere: the same verbs, the same states, the same place.
5. **The right action is the obvious one.** The main action is the only filled button. Disabled actions look unavailable, and actions you can't take now are hidden rather than shown disabled.
6. **Keyboard and palette for everything.** Every action has a command palette entry, and the frequent ones have shortcuts.
7. **Calm surfaces.** Themes decorate the chrome, not the text. Over Prism's gradient, text sits on solid cards.

## Design system
- **Themes:** Classic (the base: every theme extends it, `crates/doc_theme/builtin/classic.toml`), Modern (card panes, dashboard welcome) and Prism (gradient chrome with solid cards), each in light and dark. Users can pick an accent and change density, corners and panes in Appearance, and edit tokens in Customize. Tokens: `surface.*`, `text.{base,muted,faint,inverse,accent}`, `icon.*`, `border.*`, `accent.*`, `interaction.*`, `wikilinks.*`.
  - Known gaps: `wikilinks.missing` is drawn at 60% opacity and `text.faint` is `text_secondary` at 80%; both fall below AA in light (#108). The AA tests skip both (#76, #108).
- **Components:**
  - Buttons: one filled primary per area; quiet text buttons for the rest; red text for destructive actions (Stop, Revert, Reject). There's no disabled style yet: a disabled primary keeps a dimmed fill (#109).
  - Segmented controls (Editor / Split / Preview, the Appearance options) are consistent.
  - The toolbar is icons only; the side panel has an icon row plus labelled tabs.
- **Wording:** sentence case for labels ("Find a note...", "Open graph", "Review all"), plain verbs. Shortcut chips render the note's own text (`CMD`), even on Linux.
- **Keyboard:** not reviewed yet (area 7).

## Area rotation
Areas: 1 themes and visual design · 2 writing and editing · 3 navigation and finding · 4 agents (panel, approval cards, review, activity) · 5 windows, panels and layout · 6 first run, empty states, messages and settings · 7 accessibility and keyboard.

Last reviewed: 1 (themes and visual design), 2026-12-31

## Reviews
### 2026-12-31: area 1, themes and visual design (first run, started by hand)
- **Scenes:** split-dark, split-light, appearance-light (teal accent), modern-note, modern-dashboard, prism-note, modern-agent, prism-agent, and the Appearance window (`appearance --window win-1`).
- **Filed:**
  - #108: missing-note links measure 2.6:1 in light (3.5:1 dark, 3.6:1 Prism), and faint text 3.5:1 in light;
  - #109: a disabled Start in the Agent panel header looks like the main action.

  Commented on #76 to add both tokens to the shared AA check.
- **Smaller notes:**
  - The Agent panel shows two Stop buttons (header and composer); keep both but style them the same (in #109).
  - The empty-day bars in the Modern dashboard's Activity chart are nearly invisible; that's acceptable for a decorative chart.
  - The toolbar is icons only: check its tooltips and palette entries in area 7.
  - The Appearance window is clear and well grouped, and each theme card is drawn in its own theme, which works well.
- **Tooling:** the release binary's `--snap` mode hangs under Xvfb (3 minutes, no output, "native menu not updated: NotRunning"). Scenes were rendered with the local debug build of the same commit (73c31f8).
