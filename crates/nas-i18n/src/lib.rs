//! Interface message catalogs (Project Fluent) —
//! `docs/decisions/0016-i18n.md`. English is the reference catalog;
//! pt-BR ships alongside. Command names, keys and keyboard layout
//! names are never translated — only text a person reads.

mod catalog;
mod locale;

pub use catalog::{Catalog, CatalogWarning, supported_languages};
pub use fluent_bundle::FluentArgs;
pub use locale::{env_language, resolve_language};

/// Looks a key up in a [`Catalog`], optionally with Fluent
/// placeables:
///
/// ```ignore
/// tr!(catalog, "window-close-only-window")
/// tr!(catalog, "checkpoint-restored", "name" => checkpoint_name)
/// ```
#[macro_export]
macro_rules! tr {
    ($catalog:expr, $key:expr) => {
        $catalog.get($key)
    };
    ($catalog:expr, $key:expr, $($name:expr => $value:expr),+ $(,)?) => {{
        let mut args = $crate::FluentArgs::new();
        $(args.set($name, $value);)+
        $catalog.get_args($key, Some(&args))
    }};
}
