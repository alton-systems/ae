//! What a run is made of: how ae starts, then one action at a time. A
//! case is written one JSON value to a line, so it reads as a list of
//! steps and a person can cut it by hand.

use serde::{Deserialize, Serialize};

/// How ae starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    pub width: u16,
    pub height: u16,
    /// With `a.txt` on the command line, or with no file.
    pub file: bool,
    pub abnt: bool,
    /// Whether the project has the `Stop` hook installed.
    pub stop_hook: bool,
    /// `config.toml`.
    pub config: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// A key, as the keymap writes it, with `C-` for Ctrl.
    Key(String),
    Paste(String),
    Resize(u16, u16),
    Focus(bool),
    /// Nothing for this many milliseconds.
    Wait(u64),
    /// The clock goes to the very start of the next second.
    NextSecond,
    Agent {
        session: String,
        does: AgentStep,
    },
    /// Something that is no agent and not ae leaves this text in the
    /// file; `None` deletes it.
    Disk {
        file: String,
        text: Option<String>,
    },
    /// It leaves a file that isn't text.
    DiskBinary(String),
    /// Something that isn't ae leaves this text in the run's own
    /// `config.toml`, or in the project's; `None` deletes it.
    Config {
        project: bool,
        text: Option<String>,
    },
    /// A commit of every file as it is on disk, for the margin.
    Commit,
    /// ae says something on its own.
    Notify {
        alarm: bool,
        /// An alarm because something went wrong.
        #[serde(default)]
        error: bool,
        /// From an agent.
        #[serde(default)]
        ai: bool,
        text: String,
        action: Option<String>,
    },
    /// Opens a page as its command does, then closes its window.
    OpenAndClose(Page),
}

/// The pages a window rule places.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Page {
    Help,
    Sponsor,
    Messages,
    Scratch,
    Review,
    Config,
}

/// What an agent's session does, through the hooks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentStep {
    SessionStart,
    /// You ask it something: a turn starts, or goes on if it is in one.
    Prompt,
    /// It starts a turn by itself: something it left running ended.
    PromptByItself,
    /// A tool that edits nothing ran, or failed: a command you allowed.
    Tool {
        failed: bool,
    },
    /// A whole edit: the hook before, the write, the hook after.
    Edit {
        file: String,
        text: String,
    },
    /// The hook before and the write; ae goes on before the hook after.
    BeginEdit {
        file: String,
        text: String,
    },
    /// The hook after the oldest edit begun.
    EndEdit,
    /// The hook before, and nothing more: you refused the edit.
    RefusedEdit(String),
    Stop,
    StopFailure,
    /// It asks you to allow something.
    Notification,
    /// It asks to run a tool, which its next `Notification` is about.
    PermissionRequest(String),
    /// A `Notification` that itself says for which tool.
    AsksToRun(String),
    /// It finished a while ago and waits for you.
    Idle,
    /// Made by `user`, `session` or `system`.
    Interrupt(String),
    SessionEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    pub start: Start,
    pub actions: Vec<Action>,
}

impl Case {
    pub fn to_lines(&self) -> String {
        let mut text = serde_json::to_string(&self.start).unwrap();
        for action in &self.actions {
            text.push('\n');
            text.push_str(&serde_json::to_string(action).unwrap());
        }
        text.push('\n');
        text
    }

    /// Reads [`Self::to_lines`] back; lines that start with `#` are
    /// comments.
    pub fn from_lines(text: &str) -> Result<Self, String> {
        let mut lines = text
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'));
        let broken = |line: &str| format!("not a step: {line}");
        let start = lines.next().ok_or("an empty case")?;
        Ok(Case {
            start: serde_json::from_str(start).map_err(|_| broken(start))?,
            actions: lines
                .map(|line| serde_json::from_str(line).map_err(|_| broken(line)))
                .collect::<Result<_, _>>()?,
        })
    }
}
