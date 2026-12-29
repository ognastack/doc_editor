//! The `group!` macro: a token group generic over its colour type.
//!
//! Every token group is written once, with colours as `C` (by default [`crate::Rgba`], as a
//! theme writes them). The UI layer maps a whole [`crate::Tokens`] to its own colour type in
//! one call (`Tokens::map_colors`), so views read ready colours without a second copy of
//! every struct.
//!
//! Each field is tagged with how it maps:
//! - `color name` — a colour (`C`);
//! - `colors name: [C; N]` — an array of colours;
//! - `opt_color name` — a colour a theme may leave unset (`Option<C>`);
//! - `group name: Type<C>` — a nested group, mapped in turn;
//! - `gradients name: Vec<Gradient<C>>` — gradient layers, each mapped in turn;
//! - `dim name: Type` — a spacing or a size ([`Dense`]): scaled by the theme's density;
//! - `value name: Type` — any other `Clone` value (a stroke, a radius, an amount), copied as
//!   is.
//!
//! Each group also gets a [`crate::Visit`] impl from the same list, so every field has a key in
//! a theme file (`row.radius`, `states.danger.bg`) without a second list to keep in step.

/// A spacing or a size, which [`crate::Density`] scales.
pub trait Dense: Sized {
    /// `self` at `k` times its size, to whole points (`k` of 1 returns it unchanged).
    fn dense(&self, k: f32) -> Self;
}

impl Dense for f32 {
    fn dense(&self, k: f32) -> f32 {
        if k == 1.0 { *self } else { (self * k).round() }
    }
}

impl<T: Dense, const N: usize> Dense for [T; N] {
    fn dense(&self, k: f32) -> Self {
        std::array::from_fn(|i| self[i].dense(k))
    }
}

/// Declares a token group; see the module docs.
#[macro_export]
macro_rules! group {
    (
        $(#[$meta:meta])*
        pub struct $name:ident { $($body:tt)* }
    ) => {
        $crate::group!(@munch [$(#[$meta])*] $name [] [] $($body)*);
    };

    // Each field adds its declaration (with a concrete type) and how it maps.
    (@munch $meta:tt $name:ident [$($fields:tt)*] [$($maps:tt)*]
        $(#[$fm:meta])* color $f:ident $(, $($rest:tt)*)?) => {
        $crate::group!(@munch $meta $name [$($fields)* $(#[$fm])* pub $f: C,] [$($maps)* (color $f [$($fm),*])] $($($rest)*)?);
    };
    (@munch $meta:tt $name:ident [$($fields:tt)*] [$($maps:tt)*]
        $(#[$fm:meta])* opt_color $f:ident $(, $($rest:tt)*)?) => {
        $crate::group!(@munch $meta $name [$($fields)* $(#[$fm])* pub $f: Option<C>,] [$($maps)* (opt_color $f [$($fm),*])] $($($rest)*)?);
    };
    (@munch $meta:tt $name:ident [$($fields:tt)*] [$($maps:tt)*]
        $(#[$fm:meta])* $kind:ident $f:ident : $ty:ty $(, $($rest:tt)*)?) => {
        $crate::group!(@munch $meta $name [$($fields)* $(#[$fm])* pub $f: $ty,] [$($maps)* ($kind $f [$($fm),*])] $($($rest)*)?);
    };
    (@munch [$($meta:tt)*] $name:ident [$($fields:tt)*] [$(($kind:ident $f:ident [$($fdoc:tt)*]))*]) => {
        $($meta)*
        #[derive(Clone, Debug, PartialEq, Default)]
        pub struct $name<C = $crate::Rgba> {
            $($fields)*
        }

        impl<C: Copy> $name<C> {
            /// The same group with its spacings and sizes at density `k`.
            pub fn densified(&self, k: f32) -> Self {
                let _ = k;
                $name {
                    $(
                        $f: $crate::group!(@dense $kind self.$f, k),
                    )*
                }
            }

            /// The same group with every colour passed through `f`.
            pub fn map_colors<D: Copy>(&self, f: &mut impl FnMut(C) -> D) -> $name<D> {
                $name {
                    $(
                        $f: $crate::group!(@map $kind self.$f, f),
                    )*
                }
            }
        }

        impl $crate::Visit for $name<$crate::Rgba> {
            fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, $crate::Slot<'_>)) {
                $(
                    $crate::visit::field(path, stringify!($f), &mut self.$f, f);
                )*
            }

            fn describe(&self, path: &mut String, f: &mut dyn FnMut(&str, &str)) {
                $crate::visit::describe_here(path, stringify!($($meta)*), f);
                $(
                    $crate::visit::describe_field(path, stringify!($f), stringify!($($fdoc)*), &self.$f, f);
                )*
            }
        }
    };

    (@map color $e:expr, $f:ident) => { $f($e) };
    (@map colors $e:expr, $f:ident) => { $e.map(|c| $f(c)) };
    (@map opt_color $e:expr, $f:ident) => { $e.map(|c| $f(c)) };
    (@map group $e:expr, $f:ident) => { $e.map_colors(&mut *$f) };
    (@map gradients $e:expr, $f:ident) => {
        $e.iter().map(|g| g.map_colors(&mut *$f)).collect()
    };
    (@map value $e:expr, $f:ident) => { $e.clone() };
    (@map dim $e:expr, $f:ident) => { $e.clone() };

    (@dense dim $e:expr, $k:ident) => { $crate::Dense::dense(&$e, $k) };
    (@dense group $e:expr, $k:ident) => { $e.densified($k) };
    (@dense $kind:ident $e:expr, $k:ident) => { $e.clone() };
}

/// Declares a token group with no colours (`value` and `dim` fields only): a plain struct,
/// whose `map_colors` is a copy, so it nests in colour groups like any other.
#[macro_export]
macro_rules! plain_group {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $(
                $(#[$fmeta:meta])*
                $kind:ident $field:ident : $ty:ty
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Default)]
        pub struct $name {
            $(
                $(#[$fmeta])*
                pub $field: $ty,
            )*
        }

        impl $name {
            /// The same group with its spacings and sizes at density `k`.
            pub fn densified(&self, k: f32) -> Self {
                let _ = k;
                $name {
                    $(
                        $field: $crate::group!(@dense $kind self.$field, k),
                    )*
                }
            }

            /// A copy: the group has no colours.
            pub fn map_colors<C, D>(&self, _f: &mut impl FnMut(C) -> D) -> $name {
                self.clone()
            }
        }

        impl $crate::Visit for $name {
            fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, $crate::Slot<'_>)) {
                $(
                    $crate::visit::field(path, stringify!($field), &mut self.$field, f);
                )*
            }

            fn describe(&self, path: &mut String, f: &mut dyn FnMut(&str, &str)) {
                $crate::visit::describe_here(path, stringify!($(#[$meta])*), f);
                $(
                    $crate::visit::describe_field(
                        path,
                        stringify!($field),
                        stringify!($(#[$fmeta])*),
                        &self.$field,
                        f,
                    );
                )*
            }
        }
    };
}
