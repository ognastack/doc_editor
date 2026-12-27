//! Property tables, outline and tags, and charts from data.

use super::*;

/// A research board: a property table over competitor notes (indexed only, never written).
pub fn scene_property_table(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = false;
    s.layout.backlinks_open = false;
    for (name, body) in [
        (
            "Acme",
            "website: acme.example\nsegment: Enterprise\npricing: 49\nstatus: open",
        ),
        (
            "Globex",
            "website: globex.example\nsegment: Mid-market\npricing: 120\nstatus: closed",
        ),
        (
            "Initech",
            "website: initech.example\nsegment: SMB\npricing: 9\nstatus: open",
        ),
        (
            "Umbrella",
            "website: umbrella.example\nsegment: Enterprise\npricing: 75\nstatus: open",
        ),
        ("Hooli", "segment: Enterprise\nstatus: watching"),
    ] {
        s.kernel.index.upsert_note(
            format!("Competitors/{name}.md").into(),
            &format!("---\n{body}\ntags: [competitor]\n---\n# {name}\n"),
        );
    }
    s.open_note(Path::new("Welcome.md"), None);
    let board = "\
# Competitor Board

Open competitors with a known price, most expensive first.

```table
from: #competitor
columns: name, segment, pricing, website
where: status = open and pricing exists
sort: pricing desc
```

Everything in the folder, with every property:

```table
from: Competitors
```
";
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(board);
    }
    s.on_active_buffer_changed();
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
}

/// The Tags panel in the sidebar, one tag open, and the inspector's Outline of a long note.
pub fn scene_outline_tags(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Editor;
    for (path, text) in [
        (
            "Competitors/Acme.md",
            "---\ntags: [competitor, pricing]\n---\n",
        ),
        (
            "Competitors/Globex.md",
            "---\ntags: [competitor]\n---\n#competitor/enterprise",
        ),
        (
            "Competitors/Initech.md",
            "---\ntags: [competitor/smb]\n---\n",
        ),
        (
            "Interviews/Dana.md",
            "#interview #customer/churned #pricing",
        ),
        ("Interviews/Lee.md", "#interview #customer/active"),
        ("Interviews/Sam.md", "#interview #customer/active #idea"),
        ("Ideas/Usage pricing.md", "#idea #pricing"),
        ("Meetings/2026-12-18 Pricing review.md", "#meeting #pricing"),
    ] {
        s.kernel.index.upsert_note(path.into(), text);
    }
    s.open_note(Path::new("Welcome.md"), None);
    let note = "\
# Market Research

Where the team plan stands against the competition, and what to change.

## Questions
What do teams pay for today, and what makes them switch?

## Competitors
### Acme
Raised the team plan 20% in December.
### Globex
Enterprise only; no self-serve plan.
### Initech
Cheapest, and small teams love it.

## Interviews
### What churned customers said
### What active customers said

## Pricing options
### Per seat
### Usage based

## Next steps
- [ ] Share with the team #pricing
";
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(note);
        let at = note.find("### Globex").unwrap_or(0) + 4;
        edit.anchor = at;
        edit.focus = at;
    }
    s.on_active_buffer_changed();
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Tags;
    s.refresh_tags_panel();
    s.tags_panel.open.insert("customer".into());
    s.layout.backlinks_open = true;
    s.layout.inspector_tab = InspectorTab::Outline;
}

/// Charts from notes' properties and from a CSV file in the vault, in Split view.
pub fn scene_data_charts(s: &mut AppState) {
    scene_property_table(s);
    let board = "\
# Market Charts

```chart
type: bar
title: Price by competitor
from: #competitor
where: pricing exists
x: name
y: pricing
sort: pricing desc
```

```chart
type: pie
title: Competitors by segment
from: Competitors
x: segment
```

```chart
type: line
title: Signups and churn
data: Research/signups.csv
x: month
```
";
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(board);
    }
    s.on_active_buffer_changed();
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
}

pub(super) const SCENES: &[Scene] = &[
    ("property-table", scene_property_table),
    ("outline-tags", scene_outline_tags),
    ("data-charts", scene_data_charts),
];
