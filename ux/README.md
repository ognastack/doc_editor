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
- Narrow-window layouts: test agent review, approval cards, activity log, and main workspace panels at narrow widths to guarantee no clipping or overlapping controls.
- Never use the words "Liquid Glass".

## Review Area Rotation
1. Themes and visual design
2. Writing and editing
3. Navigation and finding
4. Agents
5. Windows and layout
6. First run, empty states, messages and settings
7. Accessibility and keyboard

**Last reviewed:** None yet (start with area 1: Themes and visual design)

## Review Log (keep last 12)
- *(No reviews recorded yet on `cycle-state`.)*
