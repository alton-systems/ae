# English catalog — the reference catalog (docs/decisions/0016-i18n.md).
# A key missing here is a hard error (checked by nas-i18n's own tests);
# a key present here but missing from another catalog falls back to
# this file at runtime, and is reported as a warning by
# `cargo run -p nas-i18n --bin check-catalogs`.

window-split-review-refused = Can't split the review window.
window-close-only-window = Only one window — nothing to close.
