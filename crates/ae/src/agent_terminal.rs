//! Goes to the terminal an agent runs in: the one place ae runs `tmux`,
//! `kitty` and `i3-msg` (docs/observacao.md, "Going to an agent's
//! terminal"). They run on a thread, each for [`TIMEOUT`] at most, and get
//! only what the agent's hook kept ([`AgentTerminal`]), never through a
//! shell.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use ae_history::{AgentTerminal, clock};

/// How long one of the programs may take.
const TIMEOUT: Duration = Duration::from_millis(500);
/// Between two looks at whether it ended.
const LOOK_EVERY: Duration = Duration::from_millis(5);

/// What runs the programs. The tests and the fuzzer have others, and never
/// this one's.
pub trait Programs: Send + Sync {
    /// Whether `program` ran and said that it did what was asked.
    fn run(&self, program: &str, args: &[&str]) -> bool;
    /// ae's own `TMUX`.
    fn own_tmux(&self) -> Option<String>;
}

// The tests never have it.
#[cfg_attr(test, allow(dead_code))]
pub struct Installed;

impl Programs for Installed {
    fn run(&self, program: &str, args: &[&str]) -> bool {
        run_for(program, args, TIMEOUT)
    }

    fn own_tmux(&self) -> Option<String> {
        std::env::var("TMUX").ok()
    }
}

fn run_for(program: &str, args: &[&str], timeout: Duration) -> bool {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Not in the terminal's foreground: none can read ae's keys.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let started = clock::now();
    while clock::now().saturating_duration_since(started) < timeout {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(LOOK_EVERY),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// Brings `terminal` to the front, from the inside out: the pane, the
/// window in Kitty, the window on the screen. Whether you see it now.
pub fn focus(terminal: &AgentTerminal, programs: &dyn Programs) -> bool {
    if let (Some(tmux), Some(pane)) = (&terminal.tmux, &terminal.tmux_pane) {
        let socket = |tmux: &str| tmux.split(',').next().unwrap_or_default().to_string();
        let server = socket(tmux);
        let select = ["select-window", "-t", pane, ";", "select-pane", "-t", pane];
        let selected = programs.run("tmux", &[&["-S", &server], &select[..]].concat());
        // Where ae is in that tmux too, its own terminal shows the pane.
        // Elsewhere the pane is ready, and its window still to be found.
        if selected
            && programs
                .own_tmux()
                .is_some_and(|own| socket(&own) == server)
            && programs.run("tmux", &["-S", &server, "switch-client", "-t", pane])
        {
            return true;
        }
    }
    // Only by its socket: without one `kitty @` talks through the terminal
    // it is in, which is ae's.
    let in_kitty = match (&terminal.kitty_listen_on, terminal.kitty_window_id) {
        (Some(socket), Some(id)) => {
            let id = format!("id:{id}");
            let focus = ["@", "--to", socket, "focus-window", "--match", &id];
            programs.run("kitty", &focus)
        }
        _ => false,
    };
    // Even if Kitty did it: i3 lets a window on another workspace only ask
    // for the focus, and this goes there.
    let on_screen = terminal.window_id.is_some_and(|id| {
        let focus = format!("[id=\"{id}\"] focus");
        programs.run("i3-msg", &[&focus])
    });
    in_kitty || on_screen
}

/// On its way to an agent's terminal.
pub struct Going {
    /// The key of the agent's notifications.
    pub about: String,
    arrived: Receiver<bool>,
}

impl Going {
    pub fn to(about: String, terminal: AgentTerminal, programs: Arc<dyn Programs>) -> Self {
        let (tell, arrived) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tell.send(focus(&terminal, &*programs));
        });
        Going { about, arrived }
    }

    /// Whether it got there; `None` while it isn't known.
    pub fn arrived(&self) -> Option<bool> {
        match self.arrived.try_recv() {
            Ok(arrived) => Some(arrived),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(false),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Runs nothing: writes down what was asked, and says that the
    /// programs in `work` did it.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub work: Vec<&'static str>,
        pub tmux: Option<String>,
        pub ran: Mutex<Vec<String>>,
    }

    impl Fake {
        pub(crate) fn where_work(work: &[&'static str]) -> Self {
            Fake {
                work: work.to_vec(),
                ..Fake::default()
            }
        }

        pub(crate) fn ran(&self) -> Vec<String> {
            std::mem::take(&mut self.ran.lock().unwrap())
        }
    }

    impl Programs for Fake {
        fn run(&self, program: &str, args: &[&str]) -> bool {
            let ran = format!("{program} {}", args.join(" "));
            self.ran.lock().unwrap().push(ran);
            self.work.contains(&program)
        }

        fn own_tmux(&self) -> Option<String> {
            self.tmux.clone()
        }
    }

    const TMUX: &str = "tmux -S /tmp/t select-window -t %3 ; select-pane -t %3";
    const SWITCH: &str = "tmux -S /tmp/t switch-client -t %3";
    const KITTY: &str = "kitty @ --to unix:/tmp/k focus-window --match id:7";
    const I3: &str = "i3-msg [id=\"41\"] focus";

    fn everywhere() -> AgentTerminal {
        AgentTerminal {
            tmux: Some("/tmp/t,42,0".into()),
            tmux_pane: Some("%3".into()),
            kitty_listen_on: Some("unix:/tmp/k".into()),
            kitty_window_id: Some(7),
            window_id: Some(41),
        }
    }

    #[test]
    fn from_the_inside_out_and_each_only_where_it_applies() {
        let no_tmux = AgentTerminal {
            tmux: None,
            tmux_pane: None,
            ..everywhere()
        };
        let no_socket = AgentTerminal {
            kitty_listen_on: None,
            ..no_tmux.clone()
        };
        let same = Some("/tmp/t,42,5");
        let other = Some("/tmp/u,42,0");
        for (terminal, own, work, ran, arrives) in [
            // ae in the same tmux: its terminal shows the pane.
            (everywhere(), same, vec!["tmux"], vec![TMUX, SWITCH], true),
            // In another, or in none, the window is still to be found.
            (
                everywhere(),
                other,
                vec!["tmux", "i3-msg"],
                vec![TMUX, KITTY, I3],
                true,
            ),
            (
                everywhere(),
                None,
                vec!["tmux", "kitty"],
                vec![TMUX, KITTY, I3],
                true,
            ),
            (
                everywhere(),
                None,
                vec!["tmux"],
                vec![TMUX, KITTY, I3],
                false,
            ),
            // The tmux is gone.
            (
                everywhere(),
                same,
                vec!["i3-msg"],
                vec![TMUX, KITTY, I3],
                true,
            ),
            // Kitty focuses it, and i3 goes to its workspace.
            (
                no_tmux.clone(),
                None,
                vec!["kitty", "i3-msg"],
                vec![KITTY, I3],
                true,
            ),
            (no_tmux.clone(), None, vec!["kitty"], vec![KITTY, I3], true),
            (no_tmux, None, vec![], vec![KITTY, I3], false),
            // Never through ae's own terminal.
            (no_socket, None, vec!["kitty", "i3-msg"], vec![I3], true),
            (AgentTerminal::default(), same, vec!["tmux"], vec![], false),
        ] {
            let mut programs = Fake::where_work(&work);
            programs.tmux = own.map(str::to_string);
            let arrived = focus(&terminal, &programs);
            assert_eq!(programs.ran(), ran, "{terminal:?}, ae in {own:?}");
            assert_eq!(arrived, arrives, "{terminal:?}, ae in {own:?}");
        }
    }

    /// With programs every machine has, none of the three.
    #[test]
    fn a_program_is_never_waited_for_longer_than_it_may_take() {
        let started = clock::now();
        assert!(!run_for("sleep", &["30"], Duration::from_millis(50)));
        assert!(clock::now() - started < Duration::from_secs(10));
        assert!(!run_for("ae-has-no-such-program", &[], TIMEOUT));
        assert!(!run_for("false", &[], Duration::from_secs(10)));
        assert!(run_for("true", &[], Duration::from_secs(10)));
    }
}
