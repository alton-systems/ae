//! Where a buffer that a command opens goes
//! (docs/decisions/0026-placement-notifications-scratchpad.md §2): the
//! rules, and the built-in ones. `ae` asks them for a place and makes
//! the window; nothing here knows about windows.

/// What a special buffer is, for a rule's `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferKind {
    /// `*review*`.
    Review,
    /// What ae says that needs more than the echo area: `*messages*`,
    /// `*ashilla*`, `*answer*`.
    Output,
    /// A page ae writes: `*intro*`, `*help*`, `*sponsor*`.
    Page,
    /// `*scratch*`.
    Scratch,
    /// A buffer a package opened.
    Package,
}

/// The buffers ae itself opens, by their names as shown.
const AE_BUFFERS: &[(&str, BufferKind)] = &[
    ("*review*", BufferKind::Review),
    ("*messages*", BufferKind::Output),
    ("*ashilla*", BufferKind::Output),
    ("*answer*", BufferKind::Output),
    ("*intro*", BufferKind::Page),
    ("*help*", BufferKind::Page),
    ("*sponsor*", BufferKind::Page),
    ("*scratch*", BufferKind::Scratch),
];

impl BufferKind {
    /// The kind of the special buffer shown as `name`: any that isn't
    /// one of ae's own is a package's.
    pub fn of(name: &str) -> BufferKind {
        AE_BUFFERS
            .iter()
            .find(|(known, _)| *known == name)
            .map_or(BufferKind::Package, |(_, kind)| *kind)
    }
}

/// Which buffers a rule is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleTarget {
    /// One buffer, by its name as shown: `*review*`.
    Buffer(String),
    /// Every buffer of a kind.
    Kind(BufferKind),
}

/// The side of the window it splits that a new window goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitSide {
    Right,
    Left,
    Below,
    Above,
}

/// Where a rule opens a buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulePlace {
    /// In the active window.
    Here,
    /// In a split of the active window.
    Split {
        side: SplitSide,
        /// The new window's share of the one it splits, in percent.
        size: u8,
        /// Rules with the same name use the same window.
        share: Option<String>,
    },
}

/// One rule: these buffers open there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowRule {
    pub target: RuleTarget,
    pub place: RulePlace,
    /// Whether opening the buffer goes to its window.
    pub focus: bool,
}

impl WindowRule {
    /// Whether this rule is about the buffer shown as `name`, of `kind`.
    pub fn matches(&self, name: &str, kind: BufferKind) -> bool {
        match &self.target {
            RuleTarget::Buffer(buffer) => buffer == name,
            RuleTarget::Kind(wanted) => *wanted == kind,
        }
    }
}

/// The rules ae comes with.
pub fn builtin_window_rules() -> Vec<WindowRule> {
    vec![WindowRule {
        target: RuleTarget::Buffer("*review*".to_string()),
        place: RulePlace::Split {
            side: SplitSide::Right,
            size: 50,
            share: None,
        },
        focus: true,
    }]
}
