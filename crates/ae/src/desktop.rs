//! Notifications on the desktop, through the terminal: Kitty's OSC 99
//! (docs/decisions/0026-placement-notifications-scratchpad.md §3, "The
//! desktop"). `crate::notices` decides what goes; `main` writes it.

use std::time::Duration;

use ae_config::AutoSwitch;
use base64::Engine as _;

/// What the desktop should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Desktop {
    /// Shows a notification, or updates the one with the same `id`.
    Show {
        id: u64,
        title: String,
        body: String,
        alarm: bool,
        /// `None`: it stays until closed.
        leaves_after: Option<Duration>,
    },
    /// It was seen in ae, or is over.
    Close { id: u64 },
}

/// The most a payload may have before base64.
const PAYLOAD_LIMIT: usize = 2048;

/// Whether to send at all.
pub fn is_on(option: AutoSwitch) -> bool {
    match option {
        AutoSwitch::Auto => std::env::var_os("KITTY_WINDOW_ID").is_some(),
        AutoSwitch::On => true,
        AutoSwitch::Off => false,
    }
}

pub fn is_in_tmux() -> bool {
    std::env::var_os("TMUX").is_some()
}

/// The bytes for the terminal. `process` keeps apart two ae in the same
/// one.
pub fn sequence(change: &Desktop, process: u32, in_tmux: bool) -> String {
    let osc = |metadata: String, payload: &str| {
        let osc = format!("\x1b]99;{metadata};{payload}\x1b\\");
        if in_tmux {
            format!("\x1bPtmux;{}\x1b\\", osc.replace('\x1b', "\x1b\x1b"))
        } else {
            osc
        }
    };
    match change {
        Desktop::Show {
            id,
            title,
            body,
            alarm,
            leaves_after,
        } => {
            let id = format!("i=ae-{process}-{id}");
            let app = base64("ae");
            let urgency = if *alarm { 2 } else { 1 };
            // In milliseconds, and 0 is never.
            let leaves = leaves_after.map_or(0, |time| time.as_millis());
            let title = osc(
                format!("{id}:d=0:e=1:f={app}:u={urgency}:w={leaves}"),
                &base64(title),
            );
            let body = osc(format!("{id}:p=body:e=1"), &base64(body));
            title + body.as_str()
        }
        Desktop::Close { id } => osc(format!("i=ae-{process}-{id}:p=close"), ""),
    }
}

fn base64(text: &str) -> String {
    let end = text.floor_char_boundary(PAYLOAD_LIMIT);
    base64::engine::general_purpose::STANDARD.encode(&text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(body: &str, alarm: bool) -> Desktop {
        Desktop::Show {
            id: 7,
            title: "disk".to_string(),
            body: body.to_string(),
            alarm,
            leaves_after: (!alarm).then_some(Duration::from_secs(5)),
        }
    }

    #[test]
    fn the_bytes_outside_tmux() {
        assert_eq!(
            sequence(&show("hi", false), 42, false),
            "\x1b]99;i=ae-42-7:d=0:e=1:f=YWU=:u=1:w=5000;ZGlzaw==\x1b\\\
             \x1b]99;i=ae-42-7:p=body:e=1;aGk=\x1b\\"
        );
        assert!(sequence(&show("hi", true), 42, false).contains(":u=2:w=0;"));
        assert_eq!(
            sequence(&Desktop::Close { id: 7 }, 42, false),
            "\x1b]99;i=ae-42-7:p=close;\x1b\\"
        );
    }

    #[test]
    fn the_bytes_inside_tmux_have_every_escape_doubled() {
        assert_eq!(
            sequence(&show("hi", false), 42, true),
            "\x1bPtmux;\x1b\x1b]99;i=ae-42-7:d=0:e=1:f=YWU=:u=1:w=5000;ZGlzaw==\x1b\x1b\\\x1b\\\
             \x1bPtmux;\x1b\x1b]99;i=ae-42-7:p=body:e=1;aGk=\x1b\x1b\\\x1b\\"
        );
        assert_eq!(
            sequence(&Desktop::Close { id: 7 }, 42, true),
            "\x1bPtmux;\x1b\x1b]99;i=ae-42-7:p=close;\x1b\x1b\\\x1b\\"
        );
    }

    #[test]
    fn a_long_text_is_cut_between_characters_and_cant_escape() {
        let long = format!("a{}", "é".repeat(PAYLOAD_LIMIT));
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(base64(&long))
            .unwrap();
        assert_eq!(decoded.len(), PAYLOAD_LIMIT - 1);
        assert!(String::from_utf8(decoded).is_ok());
        let sneaky = sequence(&show("\x1b\\\x1b]52;c;eA==\x07", false), 1, false);
        assert_eq!(sneaky.matches('\x1b').count(), 4, "only its own");
    }

    #[test]
    fn on_and_off_settle_it() {
        assert!(is_on(AutoSwitch::On));
        assert!(!is_on(AutoSwitch::Off));
    }
}
