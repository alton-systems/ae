# English catalog — the reference catalog (docs/decisions/0016-i18n.md).
# A key used anywhere in the workspace but missing here is a hard
# failure, checked by nas-i18n's own test suite (tests/
# catalog_keys_used.rs scans every `tr!(...)` call site); a key
# present here but missing from another catalog falls back to this
# file at runtime (`Catalog::get`).

window-split-review-refused = Can't split the review window.
window-close-only-window = Only one window — nothing to close.
