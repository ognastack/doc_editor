# doc_editor UX Design Guide

Living guide owned by the UI/UX Designer stage (`stages/ux.md`). Update principles conservatively, keep the design system aligned with the built-in themes (`crates/doc_theme/builtin/{classic,modern,prism}.toml`), and keep the last 12 review entries.

## Principles
1. **Local-first clarity:** the editor feels calm, immediate, and focused on reading, writing, and research notes.
2. **Human-in-the-loop agent safety:** agent activity, permissions, web-source provenance, and pending edits are immediately visible; nothing the user must approve or review may be truncated or hidden at narrow widths.
3. **Low friction for daily work:** common research, capture, search, navigation, and review tasks take minimal steps and have predictable keyboard shortcuts.
4. **Legible in every theme:** all text meets WCAG AA contrast (>= 4.5:1 for normal text, >= 3:1 for large text and UI controls) across both light and dark modes of `classic`, `modern`, and `prism`.
5. **Clear feedback and reversible actions:** destructive or high-impact actions confirm cleanly; reversible edits offer obvious undo/revert paths.

## Design System Notes
- Built-in themes: `classic.toml`, `modern.toml`, `prism.toml` (light and dark variants; theme tokens defined in `crates/doc_theme`).
- Headless scene rendering: `doc-editor <vault> --snap OUT.png --scene NAME [--window win-1] --size 1280x800 --scale 1` (see `README.md` for full scene inventory).
- Narrow-window layouts: test agent review, approval cards, activity log, main workspace panels, Appearance (`560x800`), and Customize (`760x800`) at narrow widths to guarantee no clipping or overlapping controls.
- Accent-tinted chips and badges (`plugin_ui.badge_accent_fill`, `chip.accent_fill`, `pill.accent_fill`, `statusbar.agent_fill`) and transparent status bars over gradients must be checked for `>= 4.5:1` rendered contrast in light modes, not only against `surface.preview`.
- Segmented control tracks in light modes must use a dark translucent tint (`control_track` / `separator`), never `card_border` (which is a white glass rim in Prism light).
- Never use the words "Liquid Glass".

## Review Area Rotation
1. Themes and visual design
2. Writing and editing
3. Navigation and finding
4. Agents
5. Windows and layout
6. First run, empty states, messages and settings
7. Accessibility and keyboard

**Last reviewed:** 1. Themes and visual design (2027-01-01, `v0.10.0-nightly.20270101`; next: 2. Writing and editing)

## Review Log (keep last 12)
- **2027-01-01 — Area 1: Themes and visual design (`v0.10.0-nightly.20270101`, `d01061e`):** Reviewed Classic, Modern, and Prism (dark/light, dashboard, palette, reduced transparency, Appearance, Customize, vault/plugin themes, `560x800`/`760x800` narrow widths). Built `doc_app` at tag because the release binary could not load Vulkan under `xvfb-run`. Filed #124 (light-mode `~2 min read` badges 3.86–4.25:1, Prism light transparent status bar 3.83–3.96:1, Prism dark **Allow once** top edge 3.91–4.48:1), #125 (Prism light Appearance/Customize segmented track 1.02:1 vs active), #126 (Appearance clips `Dark`/`Comfortable`/`Round`/`Cards` below 670 px; Customize clips `xl`/`xxl`/`full`/`This file`/`Reset` at 760 px). Commented on #108 with Modern/Prism light pixel measurements (`[[Future Ideas]]` 2.59–2.63:1 light, 3.41–3.59:1 dark; `text.faint` 3.49–4.35:1). Confirmed #109 still open in `modern-agent`/`prism-agent`. Parked Area 5 note: at `760x800`, sidebar tabs truncate to `Se...`/`Ta...` and the Welcome table clips `Status`.
