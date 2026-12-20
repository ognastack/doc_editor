# Welcome to Doc Editor

A native, GPU-rendered Obsidian-style Markdown workspace powered by **Rune**.

> Plain `.md` files on disk. Live side-by-side preview. Zero webview overhead.

## Quick Links

- Explore the [[Architecture]] overview
- Track milestones in the [[Tasks|Project Checklist]]
- Deep dive into [[Design/Renderer]]
- Try clicking an unresolved note like [[Future Ideas]] to create it on demand

## Core Features

| Feature | Shortcut | Status |
| :--- | :--- | :--- |
| Quick Switcher | `Cmd+O` | Planned |
| Command Palette | `Cmd+P` | Planned |
| Full-Text Search | `Cmd+Shift+F` | Planned |
| Find & Replace | `Cmd+F` / `Cmd+H` | Planned |
| Toggle Backlinks | `Cmd+Shift+B` | Planned |

## Interactive Checklist

- [x] Plain `.md` vault storage
- [x] Native GPU preview with `rune_kit::Markdown`
- [ ] Click this checkbox in the preview pane to toggle source
- [ ] Explore `[[wikilinks]]` and backlinks

## Code Highlighting

```rust
pub fn resolve_wikilink(vault: &[&str], target: &str) -> Option<String> {
    vault
        .iter()
        .find(|path| path.eq_ignore_ascii_case(target))
        .map(|s| s.to_string())
}
```

## Math Rendering

Inline energy relation: $E = mc^2$, and Gaussian integral:

$$
\int_{-\infty}^{\infty} e^{-x^2}\,dx = \sqrt{\pi}
$$

## Mermaid Diagram

```mermaid
flowchart LR
    Disk["Vault .md Files"] --> Core["doc_core Engine"]
    Core --> Editor["Source Editor"]
    Core --> Preview["Rune GPU Preview"]
    Editor --> Core
```
