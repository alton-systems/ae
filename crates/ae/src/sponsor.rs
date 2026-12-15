//! The `sponsor` command's page: a read-only buffer, "How to support
//! nas", that the start screen points to (docs/keys.md, "Start
//! screen").

use ae_translations::tr;

/// The repository: where to star, report problems and contribute.
pub const REPOSITORY_URL: &str = "https://github.com/alton-systems/nas";

/// Where sponsorship points. The repository for now; the one place to
/// change when GitHub Sponsors opens.
pub const SUPPORT_URL: &str = REPOSITORY_URL;

/// The page's text, from the catalog.
pub fn page_text(catalog: &ae_translations::Catalog) -> String {
    let title = tr!(catalog, "sponsor-title");
    let items = [
        tr!(catalog, "sponsor-star", "url" => REPOSITORY_URL),
        tr!(catalog, "sponsor-issues", "url" => REPOSITORY_URL),
        tr!(catalog, "sponsor-contribute"),
        tr!(catalog, "sponsor-coming-soon", "url" => SUPPORT_URL),
    ];
    let mut text = format!("{title}\n\n{}\n\n", tr!(catalog, "sponsor-intro"));
    for item in items {
        text.push_str("- ");
        text.push_str(&item);
        text.push('\n');
    }
    text
}
