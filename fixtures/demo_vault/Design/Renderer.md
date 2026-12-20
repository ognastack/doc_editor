# Renderer Notes

Linked from [[Welcome]] and [[Architecture]].

## Rune GPU Pipeline

`rune_kit::Markdown` renders CommonMark and GFM directly to Metal via `wgpu`:

- Subtree-cached block layout for fast typing and live resizing
- Built-in syntax highlighting via `rune-highlights`
- Native Mermaid diagrams via `rune-mermaid`
- Local image caching via `ImageCache`

![Sample Diagram Asset](./badge.svg)

```toml
[dependencies]
rune = { git = "https://github.com/anomalyco/rune", rev = "a2c59a478a24bd14e40f8fa09a563a23b5135cd9" }
```
