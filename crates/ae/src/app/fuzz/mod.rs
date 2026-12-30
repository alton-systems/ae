//! A fuzzer for the whole App, with no terminal and a clock of its own
//! (`docs/fuzzing.md`). A seed makes a run: a list of [`action::Action`]s,
//! with every invariant (`invariants.rs`) checked after each. A run that
//! breaks one is shrunk and written to `regressions/`, which
//! [`every_regression_stays_fixed`] runs again forever.
//!
//! The runs are in processes of their own, with their home in a
//! temporary folder: a run may open `~`, or move a file to the trash.

mod action;
mod desk;
mod generate;
mod invariants;
mod shrink;

use std::collections::BTreeMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use action::{Action, Case};
use desk::{Desk, Times};
use generate::Generator;
use invariants::{Broken, broken};

/// What a worker process has to do: an [`Order`], as JSON.
const ORDER: &str = "AE_FUZZ_ORDER";
/// Seeds the pass in `cargo test` runs, always the same.
const SHORT_RUNS: u64 = 96;
/// A step that takes this long never ends.
const HANG: Duration = Duration::from_secs(30);
/// How long to look for a smaller case.
const SHRINK_TIME: Duration = Duration::from_secs(20);
/// Runs that break the same thing are only counted after this one.
const CASES_OF_EACH: usize = 1;

/// The real time: here, how long ae takes, not what time it is there.
#[allow(clippy::disallowed_methods)]
fn real_now() -> Instant {
    Instant::now()
}

fn regressions() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/fuzz/regressions")
}

#[derive(Debug, Serialize, Deserialize)]
enum Order {
    /// Seeds from `first`, one in `step`, until `runs` of them or
    /// `seconds` have gone by.
    Seeds {
        first: u64,
        step: u64,
        runs: u64,
        seconds: u64,
        /// Each once more, [`Way::Reversed`].
        reversed: bool,
    },
    /// These cases, by name.
    Cases(Vec<(String, String)>),
}

/// What a worker found, or several of them.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Report {
    runs: u64,
    steps: u64,
    generate: Duration,
    first_pass: Times,
    /// The same steps again, the other ways, and comparing.
    other_passes: Duration,
    shrink: Duration,
    /// By what broke.
    found: BTreeMap<String, Found>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Found {
    times: u64,
    /// The seed or the name of the first case, the case, and how it broke.
    from: String,
    case: String,
    broken: Broken,
}

impl Report {
    fn add(&mut self, other: Report) {
        self.runs += other.runs;
        self.steps += other.steps;
        self.generate += other.generate;
        self.first_pass.act += other.first_pass.act;
        self.first_pass.draw += other.first_pass.draw;
        self.first_pass.check += other.first_pass.check;
        self.other_passes += other.other_passes;
        self.shrink += other.shrink;
        for (what, found) in other.found {
            match self.found.get_mut(&what) {
                Some(known) => {
                    known.times += found.times;
                    if found.case.len() < known.case.len() {
                        (known.from, known.case) = (found.from, found.case);
                        known.broken = found.broken;
                    }
                }
                None => {
                    self.found.insert(what, found);
                }
            }
        }
    }

    /// Writes each case found to `regressions/`.
    fn save(&self) {
        for (what, found) in &self.found {
            let path = regressions().join(file_name(what, &found.from));
            let how = found.broken.how.replace('\n', "\n#   ");
            let text = format!(
                "# {} (seed {})\n#   {how}\n{}",
                found.broken.invariant, found.from, found.case
            );
            fs::write(&path, text).unwrap();
            println!("written: {}", path.display());
        }
    }

    fn print(&self) {
        let seconds = |time: Duration| format!("{:8.2} s", time.as_secs_f64());
        println!(
            "{} runs, {} steps; time in all the workers:",
            self.runs, self.steps
        );
        println!("  making the steps    {}", seconds(self.generate));
        println!("  ae acting           {}", seconds(self.first_pass.act));
        println!("  ae drawing          {}", seconds(self.first_pass.draw));
        println!("  the invariants      {}", seconds(self.first_pass.check));
        println!("  the other passes    {}", seconds(self.other_passes));
        println!("  shrinking           {}", seconds(self.shrink));
        for (what, found) in &self.found {
            println!(
                "\n{what}: {} times, first from seed {}",
                found.times, found.from
            );
            println!("  {}\n{}", found.broken.how, found.case);
        }
    }
}

/// `what` starts with the invariant's name.
fn file_name(what: &str, from: &str) -> String {
    let name: String = what
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    format!("{name}-{from}.txt")
}

/// Failures with the same one are the same: the invariant, and for a
/// panic where it is.
fn signature(broken: &Broken) -> String {
    match broken.how.split_once(": ") {
        Some((place, _)) if broken.invariant == invariants::NO_PANIC => {
            format!("{} {place}", broken.invariant)
        }
        _ => broken.invariant.clone(),
    }
}

// ---- in a worker -------------------------------------------------------

/// The run going on, for the watchdog and for whoever finds the process
/// dead.
struct Watched {
    from: String,
    case: Case,
    step_since: Instant,
}

static WATCHED: Mutex<Option<Watched>> = Mutex::new(None);
static PANIC: Mutex<Option<String>> = Mutex::new(None);

fn watch(change: impl FnOnce(&mut Watched)) {
    if let Some(watched) = WATCHED.lock().unwrap().as_mut() {
        watched.step_since = real_now();
        change(watched);
    }
}

/// `act`, with a panic as the invariant it breaks.
fn no_panic<T>(act: impl FnOnce() -> Result<T, Broken>) -> Result<T, Broken> {
    catch_unwind(AssertUnwindSafe(act)).unwrap_or_else(|_| {
        let how = PANIC.lock().unwrap().take().unwrap_or_default();
        Err(broken(invariants::NO_PANIC, how))
    })
}

/// What the keys did after each step, while it can be told.
/// By name, what a step left.
type Told = Vec<(&'static str, String)>;

/// What each step left, to compare two passes of a case.
#[derive(Debug, PartialEq)]
struct Step {
    /// Everything a key can change ([`invariants::what_keys_did`]).
    keys: Told,
    /// What it looks like.
    screen: Told,
    /// `*messages*` is there: it lists the notifications, so a pass that
    /// hears none may differ from here on.
    lists_notifications: bool,
}

type Trace = Vec<Step>;

/// What is different about a pass of a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The only one that checks the invariants: the others are compared
    /// with it.
    First,
    /// The same.
    Again,
    /// Hears no notification.
    Muted,
    /// What ae puts in order comes to it the other way round
    /// ([`App::reversed`]).
    Reversed,
}

struct Pass {
    trace: Trace,
    times: Times,
    /// The step that broke something; one past the last for the end.
    result: Result<(), (usize, Broken)>,
}

/// Does `actions`, asking `next` for each.
fn pass(
    root: &Path,
    start: &action::Start,
    way: Way,
    mut next: impl FnMut(&Desk, usize) -> Option<Action>,
) -> Pass {
    let mut times = Times::default();
    let mut trace = Trace::new();
    let mut step = 0;
    let done = no_panic(|| {
        let mut desk = Desk::new(root, start, way);
        while let Some(action) = next(&desk, step) {
            watch(|_| {});
            let result = desk.step(&action);
            times = desk.times;
            result?;
            trace.push(Step {
                keys: invariants::what_keys_did(&desk),
                screen: desk.screen(),
                lists_notifications: invariants::lists_notifications(&desk),
            });
            step += 1;
        }
        desk.finish()
    });
    Pass {
        trace,
        times,
        result: done.map_err(|broken| (step, broken)),
    }
}

fn replay(root: &Path, case: &Case, way: Way) -> Pass {
    pass(root, &case.start, way, |_, step| {
        case.actions.get(step).cloned()
    })
}

/// The first step after which two passes of the same case differ, in what
/// `of` takes of each.
fn difference<'a>(
    one: impl Iterator<Item = &'a Step>,
    other: impl Iterator<Item = &'a Step>,
    of: impl Fn(&'a Step) -> Vec<&'a Told>,
) -> Option<(usize, String)> {
    one.zip(other).enumerate().find_map(|(step, (one, other))| {
        let both = of(one)
            .into_iter()
            .flatten()
            .zip(of(other).into_iter().flatten());
        let ((what, one), (_, other)) = both.into_iter().find(|(a, b)| a != b)?;
        // Only around where they part.
        let same = one
            .chars()
            .zip(other.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let around = |text: &str| -> String {
            text.chars()
                .skip(same.saturating_sub(40))
                .take(160)
                .collect()
        };
        Some((
            step,
            format!("{what}: …{}… and …{}…", around(one), around(other)),
        ))
    })
}

/// The case once more, `way`, which has to look the same at every step as
/// it did in its `first` pass. In the same process, every `HashMap` still
/// has another order: each gets keys of its own from the standard library.
fn check_repeats(root: &Path, case: &Case, first: &Trace, way: Way) -> Result<(), (usize, Broken)> {
    let again = replay(root, case, way);
    let how = match way {
        Way::Reversed => "with the lists put in order from the other end, ",
        _ => "",
    };
    let differs = difference(first.iter(), again.trace.iter(), |step| {
        vec![&step.screen, &step.keys]
    });
    if let Some((step, differs)) = differs {
        let how = format!("{how}{differs}");
        return Err((step, broken(invariants::SAME_RUN_TWICE, how)));
    }
    // A panic, or what a step itself looks at.
    again.result.map_err(|(step, broke)| {
        let how = format!("{how}only one broke {}: {}", broke.invariant, broke.how);
        (step, broken(invariants::SAME_RUN_TWICE, how))
    })
}

/// The case without the notifications, which has to do the same.
fn check_notifications(root: &Path, case: &Case, first: &Trace) -> Result<(), (usize, Broken)> {
    let muted = replay(root, case, Way::Muted);
    let heard = first.iter().take_while(|step| !step.lists_notifications);
    let muted = muted
        .trace
        .iter()
        .take_while(|step| !step.lists_notifications);
    let Some((step, how)) = difference(heard, muted, |step| vec![&step.keys]) else {
        return Ok(());
    };
    // Or no two runs are the same, whatever they hear.
    check_repeats(root, case, first, Way::Again)?;
    let how = format!("with and without, {how}");
    Err((step, broken(invariants::NOTIFICATIONS_CHANGE_NOTHING, how)))
}

/// Every other pass of a case whose `first` broke nothing.
fn check_passes(
    root: &Path,
    case: &Case,
    first: &Trace,
    reversed: bool,
) -> Result<(), (usize, Broken)> {
    check_repeats(root, case, first, Way::Again)?;
    if reversed {
        check_repeats(root, case, first, Way::Reversed)?;
    }
    check_notifications(root, case, first)
}

/// Every invariant over a whole case.
fn run_case(root: &Path, case: &Case) -> Result<(), (usize, Broken)> {
    let first = replay(root, case, Way::First);
    first.result?;
    check_passes(root, case, &first.trace, true)
}

fn run_seed(root: &Path, seed: u64, reversed: bool, report: &mut Report) {
    let mut generator = Generator::new(seed);
    let start = generator.start();
    let length = generator.length();
    let mut case = Case {
        start: start.clone(),
        actions: Vec::new(),
    };
    *WATCHED.lock().unwrap() = Some(Watched {
        from: seed.to_string(),
        case: case.clone(),
        step_since: real_now(),
    });

    let first = pass(root, &start, Way::First, |desk, step| {
        if step == length {
            return None;
        }
        let started = real_now();
        let action = generator.next(desk);
        case.actions.push(action.clone());
        watch(|watched| watched.case.actions.push(action.clone()));
        report.generate += real_now() - started;
        Some(action)
    });
    report.runs += 1;
    report.steps += case.actions.len() as u64;
    report.first_pass.act += first.times.act;
    report.first_pass.draw += first.times.draw;
    report.first_pass.check += first.times.check;

    let mut result = first.result;
    if result.is_ok() {
        let started = real_now();
        result = check_passes(root, &case, &first.trace, reversed);
        report.other_passes += real_now() - started;
    }
    let Err((step, broken)) = result else {
        return;
    };

    let what = signature(&broken);
    if let Some(found) = report.found.get_mut(&what) {
        found.times += 1;
        if found.times as usize > CASES_OF_EACH {
            return;
        }
    }
    case.actions.truncate(step + 1);
    let started = real_now();
    let mut last = broken;
    let small = shrink::shrink(case, |case| {
        if real_now() - started > SHRINK_TIME {
            return false;
        }
        watch(|watched| watched.case = case.clone());
        match run_case(root, case) {
            Err((_, broken)) if signature(&broken) == what => {
                last = broken;
                true
            }
            _ => false,
        }
    });
    report.shrink += real_now() - started;
    let found = Found {
        times: 1,
        from: seed.to_string(),
        case: small.to_lines(),
        broken: last,
    };
    report.found.insert(what, found);
    write_report(root, report);
}

/// Ends the process when a step never does, leaving the run as it was:
/// nothing can stop a thread to go on and shrink it.
fn watchdog(root: PathBuf) {
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let watched = WATCHED.lock().unwrap();
        if let Some(watched) = watched.as_ref()
            && real_now() - watched.step_since > HANG
        {
            leave(
                &root,
                watched,
                broken(invariants::NO_HANG, "a step didn't end"),
            );
            std::process::exit(1);
        }
    }
}

fn leave(root: &Path, watched: &Watched, broken: Broken) {
    // With what this worker found before.
    let before = fs::read_to_string(root.join("report.json")).unwrap_or_default();
    let mut report: Report = serde_json::from_str(&before).unwrap_or_default();
    let found = Found {
        times: 1,
        from: watched.from.clone(),
        case: watched.case.to_lines(),
        broken,
    };
    report.found.insert(signature(&found.broken), found);
    write_report(root, &report);
}

fn write_report(root: &Path, report: &Report) {
    fs::write(
        root.join("report.json"),
        serde_json::to_string(report).unwrap(),
    )
    .unwrap();
}

/// Where a panic is: in a library, the line of ae that called it.
fn place_of(info: &std::panic::PanicHookInfo) -> String {
    let ours = |file: &str| {
        let (_, file) = file.rsplit_once("crates/")?;
        (!file.contains("fuzz/") && !file.contains(".cargo")).then(|| file.to_string())
    };
    let at = info.location().expect("a panic has one");
    if let Some(file) = ours(at.file()).filter(|_| !at.file().contains("/registry/")) {
        return format!("{file} {}", at.line());
    }
    let trace = std::backtrace::Backtrace::force_capture().to_string();
    // "at ./crates/ae/src/app.rs:120:9"
    let mut lines = trace
        .lines()
        .filter_map(|line| line.trim().strip_prefix("at "));
    let caller = lines.find_map(|line| {
        let mut parts = line.splitn(2, ".rs:");
        let file = ours(&format!("{}.rs", parts.next()?))?;
        Some(format!("{file} {}", parts.next()?.split(':').next()?))
    });
    caller.unwrap_or_else(|| at.file().rsplit('/').next().unwrap().to_string())
}

/// Not a test: what [`run`] starts, each in its own process.
#[test]
#[ignore = "the fuzzer's own processes run it"]
fn worker() {
    let Ok(order) = std::env::var(ORDER) else {
        return;
    };
    let order: Order = serde_json::from_str(&order).unwrap();
    let root = std::env::current_dir().unwrap();
    // ae starts in the project: a path typed is read from there, and what
    // is saved there goes with the run.
    fs::create_dir(root.join("project")).unwrap();
    std::env::set_current_dir(root.join("project")).unwrap();
    let watched_root = root.clone();
    std::thread::spawn(move || watchdog(watched_root));
    std::panic::set_hook(Box::new(|info| {
        let place = place_of(info);
        let payload = info.payload();
        let says = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("");
        *PANIC.lock().unwrap() = Some(format!("{place}: {says}"));
    }));

    if std::env::var_os("RUST_BACKTRACE").is_some() && matches!(order, Order::Cases(_)) {
        // To see where a case that is being fixed panics.
        let _ = std::panic::take_hook();
    }

    let mut report = Report::default();
    match order {
        Order::Seeds {
            first,
            step,
            runs,
            seconds,
            reversed,
        } => {
            let started = real_now();
            for run in 0..runs {
                if real_now() - started > Duration::from_secs(seconds) {
                    break;
                }
                run_seed(&root, first + run * step, reversed, &mut report);
            }
        }
        Order::Cases(cases) => {
            for (name, text) in cases {
                let case = Case::from_lines(&text).unwrap();
                *WATCHED.lock().unwrap() = Some(Watched {
                    from: name.clone(),
                    case: case.clone(),
                    step_since: real_now(),
                });
                report.runs += 1;
                report.steps += case.actions.len() as u64;
                if let Err((_, broken)) = run_case(&root, &case) {
                    let found = Found {
                        times: 1,
                        from: name.clone(),
                        case: text,
                        broken,
                    };
                    report.found.insert(name, found);
                }
            }
        }
    }
    write_report(&root, &report);
}

// ---- the tests ---------------------------------------------------------

/// Does the orders, each in a process with its home in a temporary
/// folder, and adds up what they found.
fn run(orders: Vec<Order>) -> Report {
    let started: Vec<(tempfile::TempDir, Child)> = orders
        .iter()
        .map(|order| {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().join("home");
            fs::create_dir(&home).unwrap();
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--ignored", "--nocapture", "app::fuzz::worker"])
                .current_dir(root.path())
                .env(ORDER, serde_json::to_string(order).unwrap())
                .env("HOME", &home)
                .env_remove("CLAUDE_CONFIG_DIR")
                .env("XDG_CONFIG_HOME", home.join("config"))
                .env("XDG_DATA_HOME", home.join("data"))
                .env("XDG_STATE_HOME", home.join("state"))
                .stdout(Stdio::null())
                .stderr(if std::env::var_os("RUST_BACKTRACE").is_some() {
                    Stdio::inherit()
                } else {
                    Stdio::piped()
                })
                .spawn()
                .unwrap();
            (root, child)
        })
        .collect();
    let mut report = Report::default();
    for (root, child) in started {
        let output = child.wait_with_output().unwrap();
        let written = fs::read_to_string(root.path().join("report.json"));
        let written = written.unwrap_or_else(|_| {
            let said = String::from_utf8_lossy(&output.stderr);
            panic!("a worker died, {}: {said}", output.status)
        });
        report.add(serde_json::from_str(&written).unwrap());
    }
    report
}

fn number(name: &str) -> Option<u64> {
    let value = std::env::var(name).ok()?;
    Some(
        value
            .parse()
            .unwrap_or_else(|_| panic!("{name} is a number")),
    )
}

fn seeds(first: u64, runs: u64, seconds: u64, reversed: bool) -> Vec<Order> {
    let workers = std::thread::available_parallelism().map_or(2, usize::from) as u64;
    let workers = workers.min(8).min(runs);
    (0..workers)
        .map(|worker| Order::Seeds {
            first: first + worker,
            step: workers,
            runs: (runs - worker).div_ceil(workers),
            seconds,
            reversed,
        })
        .collect()
}

/// The short pass: the same seeds every time.
#[test]
fn a_short_run_breaks_nothing() {
    let report = run(seeds(0, SHORT_RUNS, u64::MAX, false));
    report.print();
    assert_eq!(report.runs, SHORT_RUNS);
    assert!(
        report.found.is_empty(),
        "see above; fuzz_long saves the cases"
    );
}

/// By hand (`docs/fuzzing.md`): `AE_FUZZ_SECONDS` of new seeds, from
/// `AE_FUZZ_SEED` on; with the seed alone, that one run.
#[test]
#[ignore = "takes as long as it is told to"]
fn fuzz_long() {
    let seed = number("AE_FUZZ_SEED");
    let seconds = number("AE_FUZZ_SECONDS");
    let orders = match (seed, seconds) {
        (Some(seed), None) => seeds(seed, 1, u64::MAX, true),
        (seed, seconds) => {
            let first = seed.unwrap_or_else(|| ae_history::now_unix() * 1_000);
            seeds(first, u64::MAX / 2, seconds.unwrap_or(60), true)
        }
    };
    let report = run(orders);
    report.print();
    report.save();
    assert!(report.found.is_empty(), "see above");
}

#[test]
fn every_regression_stays_fixed() {
    let mut cases = Vec::new();
    for entry in fs::read_dir(regressions()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "txt") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            cases.push((name, fs::read_to_string(path).unwrap()));
        }
    }
    let report = run(vec![Order::Cases(cases)]);
    report.print();
    assert!(report.found.is_empty(), "see above");
}

#[test]
fn a_case_reads_back_as_it_was_written() {
    let mut generator = Generator::new(1);
    let case = Case {
        start: generator.start(),
        actions: vec![
            Action::Key("C-s".into()),
            Action::Paste("a\n\"漢".into()),
            Action::NextSecond,
            Action::Disk {
                file: "a.txt".into(),
                text: None,
            },
        ],
    };
    assert_eq!(Case::from_lines(&case.to_lines()), Ok(case));
}

#[test]
fn shrinking_keeps_only_what_breaks() {
    let mut generator = Generator::new(1);
    let mut actions = vec![Action::NextSecond; 40];
    actions[7] = Action::Key("a".into());
    actions[30] = Action::Paste("some 漢 text".into());
    let case = Case {
        start: generator.start(),
        actions,
    };
    let small = shrink::shrink(case, |case| {
        let key = case
            .actions
            .iter()
            .position(|a| *a == Action::Key("a".into()));
        let paste = case
            .actions
            .iter()
            .position(|a| matches!(a, Action::Paste(text) if text.contains('漢')));
        key.is_some() && key < paste
    });
    let kept = [Action::Key("a".into()), Action::Paste("漢".into())];
    assert_eq!(small.actions, kept);
}

fn a_start() -> action::Start {
    action::Start {
        width: 100,
        height: 30,
        file: true,
        abnt: false,
        stop_hook: true,
        config: String::new(),
    }
}

/// An invariant that can't break checks nothing. Not here:
/// `floating-inside-screen`, which only the arithmetic of a box can
/// break, and did (`regressions/`).
#[test]
fn every_invariant_can_break() {
    use crate::notices::Notice;
    use invariants::*;

    let root = tempfile::tempdir().unwrap();
    let keys = |desk: &mut Desk, keys: &str| {
        for key in keys.split(' ') {
            desk.step(&Action::Key(key.into())).unwrap();
        }
    };
    let append = |path: PathBuf, text: &str| {
        let before = fs::read_to_string(&path).unwrap_or_default();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, before + text).unwrap();
    };
    let by = |session: &str| format!("{}\n", serde_json::to_string(&an_edit_by(session)).unwrap());
    let works = |desk: &mut Desk| {
        for does in [
            action::AgentStep::SessionStart,
            action::AgentStep::Edit {
                file: "a.txt".into(),
                text: "the agent's\n".into(),
            },
        ] {
            let session = "one".into();
            desk.step(&Action::Agent { session, does }).unwrap();
        }
        // Until the open buffer has it too.
        desk.step(&Action::Wait(4_000)).unwrap();
    };
    type Break<'a> = (&'a str, Box<dyn Fn(&mut Desk) + 'a>);
    let breaks: Vec<Break> = vec![
        (
            CURSOR_INSIDE_TEXT,
            Box::new(|desk| {
                let past = ae_text::Cursor {
                    position: 9_999,
                    ..ae_text::Cursor::at_start()
                };
                let window = desk.app.active_window;
                let window = desk.app.windows.get_mut(window).unwrap();
                window.cursors.set_single(past);
            }),
        ),
        (
            WINDOW_TREE_VALID,
            Box::new(|desk| {
                let lost = crate::window::Window::new(0);
                desk.app.windows.insert(lost);
            }),
        ),
        (
            ACTIVE_WINDOW_SHOWN,
            Box::new(|desk| {
                keys(desk, "> s c r a t c h RET");
                let active = desk.app.active_window;
                desk.app.arrangement.hide(active);
            }),
        ),
        (
            FOLDER_ONLY_IF_ASKED,
            Box::new(|desk| fs::create_dir(desk.no_folder()).unwrap()),
        ),
        (
            HOOK_WAIT_ENDS,
            Box::new(|desk| {
                desk.app.buffers[0].hook_wait = Some(crate::app::HookWait {
                    since: ae_history::clock::now() - Duration::from_secs(60),
                    last_save: None,
                });
            }),
        ),
        (
            MARGIN_MATCHES_TEXT,
            Box::new(|desk| {
                desk.step(&Action::Commit).unwrap();
                // Typed, and not drawn since.
                desk.app.press_keys("M-SPC a");
            }),
        ),
        (
            REVIEW_SELECTION_SHOWN,
            Box::new(|desk| {
                works(desk);
                keys(desk, "@ h");
                let review = desk.app.review.as_mut().expect("a review");
                review.hunks[0].before.clear();
                review.hunks[0].after.clear();
                // On its first line, no more there.
                desk.app.press_keys("k");
            }),
        ),
        (
            THEME_IS_CHOSEN,
            Box::new(|desk| {
                desk.app.config.theme = ae_config::ThemeName::FossaMatrix;
            }),
        ),
        (
            SPINNER_STANDS_STILL,
            Box::new(|desk| {
                works(desk);
                desk.app.handle_focus_lost();
            }),
        ),
        (
            AGENT_STATE_TRUE,
            Box::new(|desk| {
                let session = "one".into();
                let does = action::AgentStep::Notification;
                desk.step(&Action::Agent { session, does }).unwrap();
                desk.step(&Action::Wait(4_000)).unwrap();
                desk.app.forget_agent_states();
            }),
        ),
        (
            WAITING_NOTICE_TRUE,
            Box::new(|desk| {
                let session = "one".into();
                let does = action::AgentStep::Stop;
                desk.step(&Action::Agent { session, does }).unwrap();
                desk.step(&Action::Wait(4_000)).unwrap();
                let notice = Notice {
                    waits_since: Some(1),
                    ..Notice::alarm("claude-code", "asks")
                };
                desk.app.notify(notice.about("agent claude-code one"));
            }),
        ),
        (
            GOES_TO_WHO_WAITS,
            Box::new(|desk| {
                use crate::agent_terminal::Programs as _;
                // Nobody waits.
                desk.programs.run("i3-msg", &["[id=\"102\"] focus"]);
            }),
        ),
        (
            REQUESTS_KEPT,
            Box::new(|desk| {
                let session = "one".into();
                let does = action::AgentStep::Prompt;
                desk.step(&Action::Agent { session, does }).unwrap();
                works(desk);
                // Another prompt where the first was.
                let path = ae_history::prompts_path(&desk.history_dir());
                let kept = fs::read_to_string(&path).unwrap();
                fs::write(path, kept.replace("asked", "never asked")).unwrap();
            }),
        ),
        (
            MESSAGE_KIND_TRUE,
            Box::new(|desk| {
                desk.app.say(crate::app::Said::Done, "Done.");
                desk.app.offer_undo();
                let said = desk.app.status_message.as_mut().unwrap();
                said.kind = crate::app::Said::Error;
            }),
        ),
        (
            COUNT_IS_FRESH,
            Box::new(|desk| {
                works(desk);
                // The agent's edit undone, and not counted since.
                desk.app.press_keys("u");
            }),
        ),
        (
            LIST_KEEPS_ITS_BOX,
            Box::new(|desk| {
                keys(desk, "* *");
                desk.list_before = desk.app.list_room.opened();
                desk.app.press_keys("~");
                desk.app.list_room.squeeze();
                desk.draw();
            }),
        ),
        (
            CONFIG_SCREEN_TRUE,
            Box::new(|desk| {
                keys(desk, "> c o n f i g RET");
                // Not what the screen said.
                desk.app.config_options.swap(0, 1);
            }),
        ),
        (
            HISTORY_READABLE,
            Box::new(|desk| {
                append(ae_history::journal_path(&desk.history_dir()), "{\"ts\n");
            }),
        ),
        (
            JOURNAL_AUTHORS_KNOWN,
            Box::new(|desk| {
                let line = by("nobody");
                append(ae_history::journal_path(&desk.history_dir()), &line);
            }),
        ),
        (
            JOURNAL_AUTHORS_KNOWN,
            Box::new(|desk| {
                let path = desk.project().join("a.txt");
                desk.writers
                    .wrote(&path, Some("agent two wrote <1>"), Some("two"));
                let line = by("one");
                append(ae_history::journal_path(&desk.history_dir()), &line);
            }),
        ),
    ];
    for (name, break_it) in breaks {
        let mut desk = Desk::new(root.path(), &a_start(), Way::First);
        assert_eq!(check(&mut desk), Ok(()), "{name}");
        break_it(&mut desk);
        let broken = check(&mut desk).expect_err(name);
        assert_eq!(broken.invariant, name, "{}", broken.how);
    }

    let mut desk = Desk::new(root.path(), &a_start(), Way::First);
    let before = Layout::of(&desk.app);
    keys(&mut desk, "/ ;");
    let broken = before.is_back(&desk.app).unwrap_err();
    assert_eq!(broken.invariant, CLOSING_RESTORES_LAYOUT);

    let wrong = |line: &str| crate::modeline::wrong_in(line, 36, "1:1", 2);
    let line = " VISUAL  a.txt           ● 2  1:1    ";
    assert_eq!(wrong(&format!("{line}!!!!")), None);
    assert!(wrong(&format!("{line} !!!")).is_some());
    assert!(wrong(&format!("{}!!!!", line.replace('2', "3"))).is_some());

    let twice = |rows: [&str; 5]| {
        let waits = [("ai", "ai waits".to_string())];
        said_twice(
            &rows.map(String::from),
            &waits,
            "@ a",
            ("@ h", "@ h review"),
        )
    };
    let asks = [
        "┌─ ◆ ai ─ @ a ─┐",
        "│ asks         │",
        "│    2 min ago │",
        "└──────────────┘",
    ];
    let [top, text, detail, bottom] = asks;
    let with = |line: &'static str| twice([top, text, detail, bottom, line]);
    assert_eq!(with("  ai waits · there").as_deref(), Some("ai waits"));
    assert_eq!(with(" @ h review"), None);
    let other = "┌─ ◆ other ─ @ a ─┐";
    assert_eq!(twice([other, text, detail, bottom, "ai waits"]), None);
    let hunks = [
        "┌─ ◆ ai ─ @ h ─┐",
        "│ finished     │",
        "└──────────────┘",
        "",
    ];
    let [top, text, bottom, none] = hunks;
    let with = |line: &'static str| twice([top, text, bottom, none, line]);
    assert_eq!(with(" @ h review").as_deref(), Some("@ h review"));
    assert_eq!(with("ai waits · there"), None);

    // Told apart by the character, not by who typed it.
    let mut desk = Desk::new(root.path(), &a_start(), Way::First);
    for open in ["RET", "M-SPC > a"] {
        desk.app.press_keys(open);
        let sent = ratatui::crossterm::event::KeyCode::Char(':').into();
        let typing = Typing::of(&desk.app, sent).expect("text goes there");
        desk.app.press_keys("?");
        let broken = typing.check(&desk.app).unwrap_err();
        assert_eq!(broken.invariant, TYPED_AS_SENT);
    }

    // One step, whose screen isn't always the same.
    let step = |screen: &str| Step {
        keys: vec![("the mode", "Visual".to_string())],
        screen: vec![("the screen", screen.to_string())],
        lists_notifications: false,
    };
    let (one, other) = ([step("a b")], [step("b a")]);
    let differs = |of: fn(&Step) -> Vec<&Told>| difference(one.iter(), other.iter(), of);
    let (at, how) = differs(|step| vec![&step.keys, &step.screen]).unwrap();
    assert_eq!((at, how.starts_with("the screen")), (0, true));
    assert_eq!(differs(|step| vec![&step.keys]), None);
}

fn an_edit_by(session: &str) -> ae_history::JournalEntry {
    ae_history::JournalEntry {
        ts_start: 1,
        ts_end: 1,
        author: ae_history::Author::Ai {
            agent: "claude-code".into(),
            session: session.into(),
        },
        command: "edit".into(),
        file: "a.txt".into(),
        from: 0,
        to: 0,
        removed: String::new(),
        inserted: "agent two wrote <1>".into(),
        evidence: ae_history::Evidence::Confirmed,
        group: None,
        tool_use: None,
    }
}

/// The largest value a run builds is refused for its memory, as in every
/// other pass: on a busy machine, a line's second could end in one of them
/// and not in another.
#[test]
fn a_line_ends_the_same_on_a_busy_machine() {
    let root = tempfile::tempdir().unwrap();
    let mut desk = Desk::new(root.path(), &a_start(), Way::First);
    desk.app.press_keys(">");
    desk.app.handle_paste(crate::ashilla_host::shared(30));
    desk.app.press_keys("RET");
    assert_eq!(desk.app.status_message(), Some("Ashilla: out of memory"));
}

/// Without this no seed could be run again.
#[test]
fn a_seed_makes_the_same_run_twice() {
    let root = tempfile::tempdir().unwrap();
    let run = || {
        let mut generator = Generator::new(7);
        let start = generator.start();
        let mut actions = Vec::new();
        let pass = pass(root.path(), &start, Way::First, |desk, step| {
            let action = (step < 120).then(|| generator.next(desk));
            actions.extend(action.clone());
            action
        });
        (actions, pass.trace)
    };
    let (actions, trace) = run();
    assert_eq!((actions.len(), run()), (120, (actions, trace)));
}
