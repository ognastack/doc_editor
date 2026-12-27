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
//! - `value name: Type` — any other `Clone` value, copied as is.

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
        $crate::group!(@munch $meta $name [$($fields)* $(#[$fm])* pub $f: C,] [$($maps)* (color $f)] $($($rest)*)?);
    };
    (@munch $meta:tt $name:ident [$($fields:tt)*] [$($maps:tt)*]
        $(#[$fm:meta])* opt_color $f:ident $(, $($rest:tt)*)?) => {
        $crate::group!(@munch $meta $name [$($fields)* $(#[$fm])* pub $f: Option<C>,] [$($maps)* (opt_color $f)] $($($rest)*)?);
    };
    (@munch $meta:tt $name:ident [$($fields:tt)*] [$($maps:tt)*]
        $(#[$fm:meta])* $kind:ident $f:ident : $ty:ty $(, $($rest:tt)*)?) => {
        $crate::group!(@munch $meta $name [$($fields)* $(#[$fm])* pub $f: $ty,] [$($maps)* ($kind $f)] $($($rest)*)?);
    };
    (@munch [$($meta:tt)*] $name:ident [$($fields:tt)*] [$(($kind:ident $f:ident))*]) => {
        $($meta)*
        #[derive(Clone, Debug, PartialEq)]
        pub struct $name<C = $crate::Rgba> {
            $($fields)*
        }

        impl<C: Copy> $name<C> {
            /// The same group with every colour passed through `f`.
            pub fn map_colors<D: Copy>(&self, f: &mut impl FnMut(C) -> D) -> $name<D> {
                $name {
                    $(
                        $f: $crate::group!(@map $kind self.$f, f),
                    )*
                }
            }
        }
    };

    (@map color $e:expr, $f:ident) => { $f($e) };
    (@map colors $e:expr, $f:ident) => { $e.map(|c| $f(c)) };
    (@map opt_color $e:expr, $f:ident) => { $e.map(|c| $f(c)) };
    (@map group $e:expr, $f:ident) => { $e.map_colors(&mut *$f) };
    (@map value $e:expr, $f:ident) => { $e.clone() };
}

/// Declares a token group with no colours (`value` fields only): a plain struct, whose
/// `map_colors` is a copy, so it nests in colour groups like any other.
#[macro_export]
macro_rules! plain_group {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $(
                $(#[$fmeta:meta])*
                value $field:ident : $ty:ty
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq)]
        pub struct $name {
            $(
                $(#[$fmeta])*
                pub $field: $ty,
            )*
        }

        impl $name {
            /// A copy: the group has no colours.
            pub fn map_colors<C, D>(&self, _f: &mut impl FnMut(C) -> D) -> $name {
                self.clone()
            }
        }
    };
}
