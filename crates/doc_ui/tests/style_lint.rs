//! Views take their look from the theme's design values, never from literals: no literal
//! radius, colour or alpha tint in `src/views` and `src/plugin_ui.rs`, and the number of
//! literal spacings may only go down.
//!
//! Border widths and clipping radii are checked too.
//!
//! A line that has to keep a literal says why with a `// style-ok: <reason>` comment (a
//! colour the user picked, a fixed standard palette). Tests, after `#[cfg(test)]`, are not
//! checked.

use std::path::{Path, PathBuf};

/// How many literal spacings (`gap`, `padding`, `px`, `py`, `pt`, `pb`, `pl`, `pr`, `mx`,
/// `my` with a number) the views still have. Lower it when you remove some; it may never
/// rise.
const MAX_SPACING_LITERALS: usize = 0;

const BANNED: &[(&str, &str)] = &[
    (".radius(", "a literal radius"),
    ("Color::srgb", "a literal colour"),
    ("oklch(", "a literal colour"),
    (".alpha(", "a literal alpha tint"),
    (".border(", "a literal border width"),
    (
        ".border_sides([",
        "literal border widths (use `.rule(edges::…, width, colour)`)",
    ),
    (".clip_rounded(", "a literal radius"),
];

const SPACING: &[&str] = &[
    ".gap(",
    ".padding(",
    ".px(",
    ".py(",
    ".pt(",
    ".pb(",
    ".pl(",
    ".pr(",
    ".mx(",
    ".my(",
];

fn sources() -> Vec<PathBuf> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.join("plugin_ui.rs")];
    let mut dirs = vec![src.join("views")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// The code lines of `text` that are checked: up to its tests, without comment lines.
fn checked_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .take_while(|(_, l)| l.trim() != "#[cfg(test)]")
        .filter(|(_, l)| !l.trim_start().starts_with("//"))
        .filter(|(_, l)| !l.contains("// style-ok:"))
        .map(|(i, l)| (i + 1, l))
}

/// Whether `line` has `pattern` followed by a number (for patterns like `.radius(`, a method
/// call taking the value), or at all (for the others, such as colour constructors).
fn literal_after(line: &str, pattern: &str) -> bool {
    let needs_digit = pattern.ends_with('(') && pattern.starts_with('.');
    line.match_indices(pattern).any(|(i, _)| {
        if !needs_digit {
            return true;
        }
        let rest = line[i + pattern.len()..].trim_start();
        rest.starts_with(|c: char| c.is_ascii_digit())
    })
}

#[test]
fn views_use_design_values_not_literals() {
    let mut found = Vec::new();
    for file in sources() {
        let text = std::fs::read_to_string(&file).unwrap();
        for (n, line) in checked_lines(&text) {
            for (pattern, what) in BANNED {
                if literal_after(line, pattern) {
                    found.push(format!("{}:{n}: {what}: {}", file.display(), line.trim()));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "use a design value from the theme (or say why not with `// style-ok: <reason>`):\n{}",
        found.join("\n")
    );
}

#[test]
fn literal_spacing_only_goes_down() {
    let mut count = 0;
    let mut per_file = Vec::new();
    for file in sources() {
        let text = std::fs::read_to_string(&file).unwrap();
        let n: usize = checked_lines(&text)
            .map(|(_, line)| {
                SPACING
                    .iter()
                    .map(|p| {
                        line.match_indices(p)
                            .filter(|(i, _)| {
                                line[i + p.len()..]
                                    .trim_start()
                                    .starts_with(|c: char| c.is_ascii_digit())
                            })
                            .count()
                    })
                    .sum::<usize>()
            })
            .sum();
        if n > 0 {
            per_file.push(format!("{n:4} {}", file.display()));
        }
        count += n;
    }
    assert!(
        count <= MAX_SPACING_LITERALS,
        "{count} literal spacings, more than the {MAX_SPACING_LITERALS} allowed: use the \
         theme's spacing (`theme.sp(Space::…)` or a part's own value):\n{}",
        per_file.join("\n")
    );
    assert!(
        count == MAX_SPACING_LITERALS,
        "{count} literal spacings left: lower MAX_SPACING_LITERALS to {count}:\n{}",
        per_file.join("\n")
    );
}

#[test]
fn the_checks_find_literals() {
    assert!(literal_after("x.radius(7.0)", ".radius("));
    assert!(!literal_after("x.radius(t.row.radius)", ".radius("));
    assert!(literal_after("Color::srgb_u8(1, 2, 3)", "Color::srgb"));
    assert!(literal_after("a.alpha( 0.5)", ".alpha("));
    assert!(!literal_after("a.alpha(a.a * f)", ".alpha("));
    let text = "a.radius(3.0) // style-ok: why\nb\n#[cfg(test)]\nc.radius(4.0)\n";
    assert_eq!(checked_lines(text).count(), 1);
}
