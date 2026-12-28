//! Fonts that come with the app, under the SIL Open Font License (their licences are beside
//! them in `assets/fonts/`, and go into every package):
//!
//! - **Inter** 4.1, the UI's sans: its Regular, Medium and SemiBold come with the UI toolkit
//!   (byte for byte the files of the Inter 4.1 release), so none is added here. A Bold isn't
//!   added either: bold text would change in every theme, Classic included.
//! - **JetBrains Mono** 2.304, Regular and Bold: the Modern theme's code and terminal face.
//!
//! They are registered with the toolkit once, at start-up, so a theme (or the user) can name
//! them whether or not the system has them installed.

use std::sync::OnceLock;

/// Each bundled face: its family, and the file.
const FACES: &[(&str, &[u8])] = &[
    (
        "JetBrains Mono",
        include_bytes!("../assets/fonts/jetbrains-mono/JetBrainsMono-Regular.ttf"),
    ),
    (
        "JetBrains Mono",
        include_bytes!("../assets/fonts/jetbrains-mono/JetBrainsMono-Bold.ttf"),
    ),
];

/// The families the bundled faces registered as.
static REGISTERED: OnceLock<Vec<String>> = OnceLock::new();

/// Registers the bundled faces with the toolkit (once; later calls do nothing), and returns the
/// families they belong to.
pub fn register_bundled() -> &'static [String] {
    REGISTERED.get_or_init(|| {
        let mut names: Vec<String> = Vec::new();
        for (family, bytes) in FACES {
            let mut got = rune::text::full_faces::add_static_font(bytes);
            if got.is_empty() {
                // The toolkit isn't up yet (a unit test): the family is still the app's.
                got.push((*family).to_owned());
            }
            for name in got {
                if !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                    names.push(name);
                }
            }
        }
        names
    })
}

/// Whether `name` is one of the app's own families, bundled here or by the toolkit (Inter),
/// case aside.
pub fn is_bundled(name: &str) -> bool {
    name.eq_ignore_ascii_case("Inter") || FACES.iter().any(|(f, _)| f.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_faces_are_fonts_of_their_family() {
        for (family, bytes) in FACES {
            // TrueType outlines.
            assert_eq!(&bytes[..4], &[0, 1, 0, 0], "{family}");
            assert!(bytes.len() > 100_000, "{family}");
        }
        assert!(is_bundled("jetbrains mono"));
        assert!(is_bundled("Inter"));
        assert!(!is_bundled("Comic Sans"));
    }

    #[test]
    fn the_licences_come_with_the_fonts() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts");
        for sub in ["inter", "jetbrains-mono"] {
            let text = std::fs::read_to_string(dir.join(sub).join("OFL.txt")).unwrap();
            assert!(text.contains("SIL Open Font License, Version 1.1"), "{sub}");
        }
    }
}
