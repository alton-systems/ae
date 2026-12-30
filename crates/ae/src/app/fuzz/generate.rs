//! Makes the actions of a run from its seed.

use std::collections::{BTreeMap, VecDeque};

use ae_keys::ModalState;

use super::action::{Action, AgentStep, Page, Start};
use super::desk::Desk;
use crate::app::PromptKind;

/// SplitMix64: small, and the same on every machine.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Random(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From 0 up to `end`, without it.
    pub fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    fn between(&mut self, first: usize, last: usize) -> usize {
        first + self.below(last - first + 1)
    }

    fn percent(&mut self, chance: usize) -> bool {
        self.below(100) < chance
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.below(from.len())]
    }

    /// One of `from`, each as likely as its weight.
    fn weighted<'a, T>(&mut self, from: &'a [(usize, T)]) -> &'a T {
        let total = from.iter().map(|(weight, _)| weight).sum();
        let mut at = self.below(total);
        for (weight, value) in from {
            if at < *weight {
                return value;
            }
            at -= weight;
        }
        unreachable!("at is below the total")
    }
}

/// The project's files: the first is the one ae opens with.
pub const FILES: [&str; 4] = ["a.txt", "b.md", "c.rs", "sub/d.txt"];
/// A file in a folder that isn't there, which only you open.
pub const IN_NO_FOLDER: &str = "gone/e.txt";
pub const SESSIONS: [&str; 2] = ["one", "two"];

const CONFIGS: [&str; 6] = [
    "",
    r#"
notification_seconds = 1
modeline_arrow = "on"
[[window_rule]]
buffer = "*help*"
open = "right"
size = 30
[[window_rule]]
kind = "output"
open = "side"
edge = "left"
columns = 30
[[window_rule]]
buffer = "*review*"
open = "below"
"#,
    r#"
scratchpad_width = 100
scratchpad_height = 100
[[window_rule]]
kind = "page"
open = "float"
width = 20
height = 20
[[window_rule]]
buffer = "*review*"
open = "float"
"#,
    r#"
start_screen = false
wrap = "on"
[[window_rule]]
kind = "page"
open = "here"
[[window_rule]]
kind = "output"
open = "here"
[[window_rule]]
kind = "review"
open = "here"
[[window_rule]]
kind = "scratch"
open = "here"
"#,
    r#"
line_numbers = false
spinner = false
theme = "fossa-matrix"
[[window_rule]]
buffer = "*help*"
open = "side"
edge = "right"
columns = 60
focus = false
[[window_rule]]
buffer = "*sponsor*"
open = "side"
edge = "left"
columns = 25
[[window_rule]]
kind = "output"
open = "scratchpad"
"#,
    r#"
scratch_at_start = true
[[window_rule]]
kind = "page"
open = "above"
size = 10
share = "pages"
focus = false
[[window_rule]]
kind = "scratch"
open = "left"
share = "pages"
"#,
];

/// What something else leaves in your `config.toml`, besides
/// [`CONFIGS`]: some have an error.
const YOURS: [&str; 6] = [
    "tab_width = 99\n",
    "line_numbers = false\ntab_width =\n",
    "line_numbers = false # mine\r\n\r\nnotification_seconds = 9 # s\r\n",
    "notification_allow = [\n  \"biji\", # calls\n]\n\"wrap\" = 'on'\n",
    "keyboard_layout = \"qwerty-abnt\"\nlanguage = \"pt-BR\"",
    "# nothing yet\n",
];
const PROJECTS: [&str; 5] = [
    "",
    "tab_width = 2\n",
    "# ours\nindent_with_spaces = true\ntab_width = 8\n",
    "tab_width = 99\n",
    "spinner = false\nx =\n",
];

/// Texts that are easy to get wrong.
const TEXTS: [&str; 19] = [
    "foo",
    "foo bar foo",
    "a",
    "\n",
    "\n\n\n",
    "\r\n",
    "a\rb",
    "\u{2028}",
    "one\ntwo\nthree\n",
    "\t",
    "é",
    "e\u{301}",
    "漢字",
    "👩\u{200d}👩\u{200d}👧",
    "\u{200b}",
    "(+ 1 2)",
    "(",
    "ﬁn İ ß",
    // The keys ABNT2 has in another place.
    "ç;:/?Ç~^",
];

/// What the keymap holds, by table: each key, and the table that reads
/// the key after it.
struct Keymap {
    tables: BTreeMap<String, Vec<(String, Option<String>)>>,
}

impl Keymap {
    fn zigen() -> Self {
        let source: toml::Table = zigen::KEYMAP.parse().expect("the keymap is TOML");
        let mut tables = BTreeMap::new();
        for (name, value) in &source {
            let Some(table) = value.as_table() else {
                continue;
            };
            match name.as_str() {
                "prefixes" | "objects" => {
                    for (inner, value) in table {
                        let keys = read_keys(value.as_table().expect("a table of keys"));
                        tables.insert(format!("{name}.{inner}"), keys);
                    }
                }
                "aliases" | "former-names" => {}
                _ => {
                    tables.insert(name.clone(), read_keys(table));
                }
            }
        }
        // After a verb: a movement, the verb again, or any object's key.
        let mut verb: Vec<_> = ["j", "k", "l", ";", "J", ":", "K", "L", "d", "c", "x"]
            .map(|key| (key.to_string(), None))
            .to_vec();
        for unit in ["word", "paragraph"] {
            let key = if unit == "word" { "w" } else { "W" };
            verb.push((key.to_string(), Some(format!("objects.{unit}"))));
        }
        for object in ["whole", "line"] {
            verb.extend(tables[&format!("objects.{object}")].iter().cloned());
        }
        tables.insert("verb".to_string(), verb);
        Keymap { tables }
    }

    fn keys(&self, table: &str) -> &[(String, Option<String>)] {
        &self.tables[table]
    }
}

fn read_keys(table: &toml::Table) -> Vec<(String, Option<String>)> {
    table
        .iter()
        .map(|(key, value)| {
            let field = |name: &str| value.get(name).and_then(toml::Value::as_str);
            let after = field("prefix")
                .map(|prefix| format!("prefixes.{prefix}"))
                .or_else(|| field("unit").map(|unit| format!("objects.{unit}")))
                .or_else(|| field("verb").map(|_| "verb".to_string()));
            (key.clone(), after)
        })
        .collect()
}

pub struct Generator {
    random: Random,
    keymap: Keymap,
    /// Keys already decided on: a whole command typed.
    planned: VecDeque<Action>,
    /// The table that reads the next key, after a prefix.
    after: Option<String>,
    /// Numbers the lines written from outside ae, so each is its own.
    lines: usize,
}

impl Generator {
    pub fn new(seed: u64) -> Self {
        Generator {
            random: Random::new(seed),
            keymap: Keymap::zigen(),
            planned: VecDeque::new(),
            after: None,
            lines: 0,
        }
    }

    pub fn start(&mut self) -> Start {
        let random = &mut self.random;
        let (width, height) =
            *random.weighted(&[(6, (100, 30)), (2, (200, 60)), (2, (60, 15)), (1, (50, 12))]);
        Start {
            width,
            height,
            file: random.percent(70),
            abnt: random.percent(15),
            stop_hook: random.percent(70),
            config: random.pick(&CONFIGS).trim_start().to_string(),
        }
    }

    /// How many actions the run has.
    pub fn length(&mut self) -> usize {
        self.random.between(20, 300)
    }

    pub fn next(&mut self, desk: &Desk) -> Action {
        if let Some(action) = self.planned.pop_front() {
            return action;
        }
        // Between the keys of a sequence other things happen less.
        let keys = if self.after.is_some() { 400 } else { 60 };
        let kind = *self.random.weighted(&[
            (keys, "key"),
            (4, "paste"),
            (2, "resize"),
            (2, "focus"),
            (4, "save"),
            (9, "clock"),
            (10, "agent"),
            (4, "disk"),
            (2, "config"),
            (2, "commit"),
            (3, "notify"),
            (3, "open and close"),
        ]);
        match kind {
            "key" => self.key(desk),
            "paste" => Action::Paste(self.text()),
            "resize" => self.resize(),
            "focus" => Action::Focus(self.random.percent(50)),
            "save" => key("C-s"),
            "clock" => self.clock(),
            "agent" => self.agent(desk),
            "disk" => self.disk(desk),
            "config" => self.config(),
            "commit" => Action::Commit,
            "notify" => Action::Notify {
                alarm: self.random.percent(50),
                error: self.random.percent(50),
                ai: self.random.percent(30),
                text: self.text(),
                action: self.random.percent(30).then(|| {
                    self.random
                        .pick(&["review-open", "reload-buffer"])
                        .to_string()
                }),
            },
            _ => Action::OpenAndClose(*self.random.pick(&[
                Page::Help,
                Page::Sponsor,
                Page::Messages,
                Page::Scratch,
                Page::Review,
                Page::Config,
            ])),
        }
    }

    fn config(&mut self) -> Action {
        let random = &mut self.random;
        let project = random.percent(40);
        let text = match (project, random.percent(50)) {
            (true, _) => random.pick(&PROJECTS),
            (_, true) => random.pick(&YOURS),
            _ => random.pick(&CONFIGS),
        };
        let text = (!random.percent(10)).then(|| text.to_string());
        Action::Config { project, text }
    }

    fn resize(&mut self) -> Action {
        let random = &mut self.random;
        let (width, height) = *random.weighted(&[
            (4, (100, 30)),
            (2, (59, 14)),
            (2, (60, 15)),
            (1, (1, 1)),
            (3, (0, 0)),
        ]);
        if width > 0 {
            return Action::Resize(width, height);
        }
        Action::Resize(random.between(1, 220) as u16, random.between(1, 70) as u16)
    }

    fn clock(&mut self) -> Action {
        let random = &mut self.random;
        match random.below(10) {
            0..4 => Action::Wait(random.between(1, 900) as u64),
            4..6 => Action::Wait(random.between(1_000, 40_000) as u64),
            6 => Action::Wait(random.between(1, 48) as u64 * 60 * 60 * 1_000),
            _ => Action::NextSecond,
        }
    }

    fn text(&mut self) -> String {
        let random = &mut self.random;
        match random.below(20) {
            0 => String::new(),
            1 => "long ".repeat(random.between(10, 120)),
            2 => "line\n".repeat(random.between(10, 90)),
            _ => {
                let pieces = random.between(1, 4);
                (0..pieces).map(|_| *random.pick(&TEXTS)).collect()
            }
        }
    }

    fn key(&mut self, desk: &Desk) -> Action {
        let table = self.after.take();
        if desk.list_open() {
            let keys = [
                (4, "<down>"),
                (2, "<up>"),
                (4, "RET"),
                (3, "ESC"),
                (2, "a"),
                (1, "ç"),
                (1, ":"),
                (1, "k"),
                (1, "DEL"),
                (1, "<delete>"),
                (1, "TAB"),
                (1, "M-y"),
                (2, "SPC"),
            ];
            return key(self.random.weighted(&keys));
        }
        if desk.app.is_typing_a_number() {
            let keys = [
                "1", "3", "9", "0", "a", "DEL", "RET", "RET", "ESC", "<left>",
            ];
            return key(self.random.pick(&keys));
        }
        if desk.line_open() {
            return self.key_in_a_line(desk);
        }
        if let Some(table) = table
            && self.random.percent(90)
        {
            return self.key_from(&table);
        }
        if self.random.percent(3) {
            return self.key_from("system");
        }
        if desk.app.shows_config(desk.app.active_window) && self.random.percent(50) {
            let keys = [
                (5, "RET"),
                (4, "k"),
                (2, "l"),
                (3, "<down>"),
                (2, "<up>"),
                (2, "u"),
                (1, "K"),
                (1, "J"),
                (1, "o"),
            ];
            return key(self.random.weighted(&keys));
        }
        match desk.app.modal.state() {
            ModalState::Insert => match self.random.below(10) {
                0..5 => {
                    let text = self.text();
                    let typed = text.chars().take(8).map(char_key);
                    self.planned.extend(typed);
                    self.planned.pop_front().unwrap_or_else(|| key("M-SPC"))
                }
                5 => key("M-SPC"),
                6..8 => {
                    let keys = ["RET", "DEL", "<delete>", "TAB", "<left>", "<up>", "<down>"];
                    key(self.random.pick(&keys))
                }
                _ => self.key_from("universal"),
            },
            ModalState::Sequential => key(self.random.pick(&["j", "k", "ESC", "SPC", "g"])),
            ModalState::Review if self.random.percent(40) => self.key_from("review"),
            _ => self.key_in_visual(desk),
        }
    }

    fn key_in_visual(&mut self, desk: &Desk) -> Action {
        match self.random.below(100) {
            0..45 => {
                let prefixes = [
                    (8, "#"),
                    (5, "*"),
                    (4, "!"),
                    (5, "@"),
                    (3, "/"),
                    (4, "|"),
                    (2, "SPC"),
                    (2, "?"),
                    (2, "-"),
                    (1, ","),
                    (1, "p"),
                    (1, "g"),
                    (3, "d"),
                    (1, "x"),
                    (1, "c"),
                ];
                let prefix = *self.random.weighted(&prefixes);
                self.after = self.table_after("visual", prefix);
                key(prefix)
            }
            45..60 => {
                self.type_a_command(desk);
                key(">")
            }
            60..72 => self.key_from("universal"),
            72..75 => {
                let in_no_folder = self.random.percent(20);
                let file = match in_no_folder {
                    true => IN_NO_FOLDER,
                    false => self.random.pick(&FILES),
                };
                self.planned.extend(file.chars().map(char_key));
                self.planned.push_back(key("RET"));
                if in_no_folder && self.random.percent(50) {
                    self.planned.push_back(key("C-s"));
                }
                key("C-o")
            }
            75..80 => key("RET"),
            _ => self.key_from("visual"),
        }
    }

    /// A key of `table`, remembering what reads the next one.
    fn key_from(&mut self, table: &str) -> Action {
        let keys = self.keymap.keys(table);
        let (name, after) = &keys[self.random.below(keys.len())];
        self.after = after.clone();
        match table {
            "system" => key(&format!("C-{name}")),
            _ => key(name),
        }
    }

    fn table_after(&self, table: &str, pressed: &str) -> Option<String> {
        let keys = self.keymap.keys(table);
        let (_, after) = keys.iter().find(|(name, _)| name == pressed)?;
        after.clone()
    }

    /// The command line, a search, the replace prompt: text, mostly, and
    /// what ends it.
    fn key_in_a_line(&mut self, desk: &Desk) -> Action {
        if desk.app.replace_stepping() && self.random.percent(85) {
            return self.key_from("replace_step");
        }
        if desk.app.replace_prompt.is_some() && self.random.percent(40) {
            // What asks about each match, more than the options.
            if self.random.percent(40) {
                return key("M-RET");
            }
            return self.key_from("replace");
        }
        let prompt = desk.app.prompt.as_ref();
        if prompt.is_some_and(|prompt| prompt.kind == PromptKind::CreateFolder)
            && self.random.percent(40)
        {
            self.planned.push_back(key("RET"));
            return key(self.random.pick(&["y", "n"]));
        }
        match self.random.below(12) {
            0..4 => {
                let typed = *self
                    .random
                    .pick(&["foo", "o", "1", "5", "delete", "line", "漢", ".", "ç;:?"]);
                self.planned.extend(typed.chars().map(char_key));
                key("RET")
            }
            4..7 => key("RET"),
            7..9 => key("ESC"),
            9 => key("TAB"),
            _ => key(self.random.pick(&["DEL", "<up>", "<down>", "M-y", "C-s"])),
        }
    }

    fn type_a_command(&mut self, desk: &Desk) {
        let catalog = desk.app.modal.command_catalog(&desk.app.catalog);
        let typed = match self.random.below(10) {
            0..6 => catalog[self.random.below(catalog.len())].name.clone(),
            _ => self
                .random
                .pick(&[
                    "goto-line 7",
                    "goto-line 0",
                    "search foo",
                    "replace /foo/漢/",
                    "replace /o//",
                    "replace /line/a\\nb/r",
                    "checkpoint-new here",
                    "checkpoint-restore here",
                    "checkpoint-restore one",
                    "close-buffer",
                    "review-open",
                    "config",
                    "config",
                    "config",
                    "dnd",
                    "dnd 1m",
                    "scratch",
                    "help",
                    "(+ 1 2)",
                    "(/ 1 3)",
                    "(let loop ((i 0) (v 1)) (if (= i 30) v (loop (+ i 1) (list v v))))",
                    "(buffer-insert \"漢\")",
                    "(list 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50)",
                ])
                .to_string(),
        };
        self.planned.extend(typed.chars().map(char_key));
        if typed.starts_with("replace /") && self.random.percent(50) {
            self.planned.push_back(key("M-RET"));
            return;
        }
        self.planned.push_back(key("RET"));
        // What asks before it goes on.
        if self.random.percent(25) {
            self.planned.push_back(key(">"));
            self.planned.extend(typed.chars().map(char_key));
            self.planned.push_back(key("RET"));
        }
    }

    fn agent(&mut self, desk: &Desk) -> Action {
        let session = self.random.pick(&SESSIONS).to_string();
        let does = match self.random.below(30) {
            0..3 => AgentStep::SessionStart,
            3..10 => {
                let (file, text) = self.write(desk, &format!("agent {session}"));
                AgentStep::Edit { file, text }
            }
            10 | 20 | 21 => {
                let (file, text) = self.write(desk, &format!("agent {session}"));
                for _ in 0..self.random.below(4) {
                    let meanwhile = match self.random.below(6) {
                        0 => key("k"),
                        1 => key("C-s"),
                        2 => key("M-b"),
                        3 => Action::Focus(true),
                        4 => Action::Wait(3_000),
                        _ => Action::Wait(self.random.between(6_000, 12_000) as u64),
                    };
                    self.planned.push_back(meanwhile);
                }
                self.planned.push_back(Action::Agent {
                    session: session.clone(),
                    does: AgentStep::EndEdit,
                });
                AgentStep::BeginEdit { file, text }
            }
            11..15 => AgentStep::Stop,
            15 => AgentStep::StopFailure,
            16 => match self.random.below(10) {
                0 => AgentStep::Notification,
                1 => AgentStep::AsksToRun("Bash".to_string()),
                2..6 => {
                    // ae hears of it, and you go there, or it went on
                    // before you did.
                    self.planned.push_back(Action::Wait(4_000));
                    if self.random.percent(50) {
                        let does = AgentStep::Tool { failed: false };
                        let session = session.clone();
                        self.planned.push_back(Action::Agent { session, does });
                        self.planned.push_back(Action::Wait(4_000));
                    }
                    // From wherever you were typing.
                    self.planned
                        .extend([key("ESC"), key("ESC"), key("@"), key("a")]);
                    AgentStep::Notification
                }
                _ => {
                    // You may answer, or it asks for another, before the
                    // notification comes.
                    if self.random.percent(70) {
                        self.planned.push_back(Action::Agent {
                            session: session.clone(),
                            does: AgentStep::Notification,
                        });
                    }
                    let tool = self.random.pick(&["Bash", "WebFetch"]);
                    AgentStep::PermissionRequest(tool.to_string())
                }
            },
            17 => AgentStep::Idle,
            18 => {
                AgentStep::Interrupt(self.random.pick(&["user", "session", "system"]).to_string())
            }
            23..26 => AgentStep::Prompt,
            26 => AgentStep::PromptByItself,
            27..30 => AgentStep::Tool {
                failed: self.random.percent(30),
            },
            22 => AgentStep::RefusedEdit(self.random.pick(&FILES).to_string()),
            _ => AgentStep::SessionEnd,
        };
        Action::Agent { session, does }
    }

    fn disk(&mut self, desk: &Desk) -> Action {
        if self.random.percent(5) {
            return Action::DiskBinary(self.random.pick(&FILES).to_string());
        }
        let (file, text) = self.write(desk, "outside");
        let text = (!self.random.percent(10)).then_some(text);
        Action::Disk { file, text }
    }

    /// A file, and what `who` leaves in it: what is there now with a line
    /// or two more, fewer or changed.
    fn write(&mut self, desk: &Desk, who: &str) -> (String, String) {
        let random = &mut self.random;
        let file = *random.weighted(&[(5, FILES[0]), (2, FILES[1]), (2, FILES[2]), (1, FILES[3])]);
        let now = std::fs::read_to_string(desk.project().join(file)).unwrap_or_default();
        let mut lines: Vec<String> = now.split('\n').map(str::to_string).collect();
        for _ in 0..random.between(1, 3) {
            self.lines += 1;
            let line = format!("{who} wrote <{}>", self.lines);
            let at = random.below(lines.len());
            match random.below(4) {
                0 if lines.len() > 1 => {
                    lines.remove(at);
                }
                1 => lines[at] = line,
                _ => lines.insert(at, line),
            }
        }
        (file.to_string(), lines.join("\n"))
    }
}

fn key(name: &str) -> Action {
    Action::Key(name.to_string())
}

fn char_key(c: char) -> Action {
    match c {
        ' ' => key("SPC"),
        '\n' | '\r' => key("RET"),
        '\t' => key("TAB"),
        c => Action::Key(c.to_string()),
    }
}
