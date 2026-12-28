//! The app's look, built once and shared by every window until the theme changes.

use std::cell::RefCell;
use std::rc::Rc;

use doc_storage::config::ThemeMode;

use super::AppState;
use crate::theme::EditorTheme;

/// What a built theme depends on: the mode, and how many times the theme itself was
/// changed (a new theme picked, a theme file edited). Anything drawn from the theme and kept
/// between frames (a memoised preview, the terminal's rows) keeps this key with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeKey {
    pub mode: ThemeMode,
    pub generation: u64,
}

/// The theme built for the current [`ThemeKey`].
#[derive(Default)]
pub struct LookState {
    /// Bumped by [`AppState::theme_changed`].
    pub generation: u64,
    built: RefCell<Option<(ThemeKey, Rc<EditorTheme>)>>,
}

impl AppState {
    /// What the current theme depends on.
    pub fn theme_key(&self) -> ThemeKey {
        ThemeKey {
            mode: self.theme_mode(),
            generation: self.look.generation,
        }
    }

    /// The current theme: built the first time it's asked for after its key changes, and
    /// shared after that.
    pub fn theme(&self) -> Rc<EditorTheme> {
        let key = self.theme_key();
        let mut built = self.look.built.borrow_mut();
        match &*built {
            Some((k, theme)) if *k == key => theme.clone(),
            _ => {
                let theme = Rc::new(EditorTheme::build(key.mode));
                *built = Some((key, theme.clone()));
                theme
            }
        }
    }

    /// The theme itself changed (not only the mode): the next frame builds it again, and
    /// everything kept from the old one is drawn again.
    pub fn theme_changed(&mut self) {
        self.look.generation += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        )
    }

    #[test]
    fn the_theme_is_built_once_per_key() {
        let mut s = state();
        let a = s.theme();
        assert!(Rc::ptr_eq(&a, &s.theme()), "shared while nothing changes");

        s.kernel.config.theme = s.kernel.config.theme.toggle();
        let b = s.theme();
        assert!(!Rc::ptr_eq(&a, &b), "a new mode builds a new theme");
        assert_eq!(b.kit.dark, s.theme_mode().is_dark());

        let key = s.theme_key();
        s.theme_changed();
        assert_ne!(s.theme_key(), key);
        assert!(
            !Rc::ptr_eq(&b, &s.theme()),
            "a changed theme is built again"
        );
    }
}
