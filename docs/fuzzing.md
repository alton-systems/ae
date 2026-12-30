# Fuzzing ae

The fuzzer (`crates/ae/src/app/fuzz/`) runs the whole App with no
terminal, does things to it at random, and after each checks what must
always be true. It is part of ae's tests, on stable Rust, with no
dependency of its own.

A **seed** makes a **run**: how ae starts (screen, layout, a
`config.toml`) and up to 300 **actions**, one per turn of the event
loop. An action is a key, a paste, a resize, focus in or out, the clock
moving, a Claude Code hook, a file changing on disk, the config files too, a commit, a notification, or a
page opened and closed. Keys come from `zigen`'s keymap, mostly behind a
prefix. The clock is `ae_history::clock::SetClock`, so the same seed
makes the same run on any machine.
A `>(` line has its fuel and memory, and not its second of real time,
which a busy machine could end in one pass and not in another.

Each worker is a process of its own, with its home, project and history
in a temporary folder. A path typed by chance that leaves that folder is
dropped before `Enter`.

## The invariants

| Name | What must be true |
|---|---|
| `no-panic` | nothing panics |
| `no-hang` | no step takes 30 seconds |
| `cursor-inside-text` | every cursor and selection, those a window will give back included, is inside its text |
| `window-tree-valid` | every window exists, in one place, on an open buffer; one scratchpad window for each buffer, one on screen |
| `active-window-shown` | the active window is on screen, and not behind a zoomed one |
| `floating-inside-screen` | every floating window has room and is inside the windows' area |
| `closing-restores-layout` | opening a page and closing its window leaves the layout, what the scratchpad shows, the focus, the buffers and the cursors as they were |
| `notifications-change-nothing` | the same run without notifications does the same |
| `journal-authors-known` | every edit is by you, an extension, the agent's session that wrote it, or nobody ae knows if something else did, or if the agent's hook took more than 10 seconds |
| `hook-wait-ends` | ae never waits for an agent's hook longer than that, plus the 3 seconds between two checks of the disk |
| `margin-matches-text` | every mark of the margin is on a line of the text, and there is a change exactly when the text isn't the last commit's |
| `review-selection-shown` | with hunks to decide on, one is selected, and the review's cursor is on it |
| `modeline-fits` | at any width, no window's modeline is drawn past it, and from 30 columns on the position and the count to review are there |
| `spinner-stands-still` | the spinner moves only with the terminal's focus and `spinner` on, and ae wakes up for it only while an agent works |
| `agent-state-true` | an agent asks exactly while a session's last event is that it waits for you, and is at work from the prompt on |
| `waiting-notice-true` | a notification that an agent waits is there only while that is the last its session said, and counts from then; a tool it names is the last one the session asked for |
| `goes-to-who-waits` | `@ a` asks only for the terminal of a session that waits for you, or that `*messages*` tells of; no real program runs |
| `requests-kept` | an agent's edit says which call made it, its request is one its own session got, and pruning takes none that an edit still answers |
| `message-kind-true` | only what was done offers `u`, and a message fits in its line |
| `notice-said-once` | the echo line says nothing that a notification on the screen does: that the same agent waits, or the key to the review |
| `count-is-fresh` | what ae remembers of each open file's hunks to review is what counting them again gives |
| `list-keeps-its-box` | typing in a list, or moving in it, never moves or resizes its box |
| `folder-only-if-asked` | a folder for your file is created only by a yes to the question, which names it |
| `config-screen-true` | `*config*` says what is in use, and that is what the files say since they were read; a number is typed only there, and nothing is chosen while they have an error |
| `theme-is-chosen` | the colours in use are, whole, those of the theme that `theme` names |
| `typed-as-sent` | a character typed in Insert or in any line of text goes in as the terminal sent it, on ABNT2 too |
| `history-readable` | every file of the history reads whole, and every text it points to is there |
| `same-run-twice` | the same run, done again, looks the same after every step: text, colours, cursor, and what is in the windows and lists behind |

## The passes

A run that breaks nothing is done again, in the same process, and compared
with the first after every step. Only the first pass checks the other
invariants:

1. **The same way**, for `same-run-twice`. What ae shows must come from
   what was done, never from the order a `HashMap` happens to have. Each
   `HashMap` of the standard library gets keys of its own, so every pass
   goes through all of them in another order, with nothing to turn on.
2. **Reversed**, for the same invariant: `App::reversed`, which only tests
   have, gives the buffer list its buffers from the other end before they
   are put in order. If two were equal for that order, they would change
   places. A list that puts things in order can do the same there. Only
   `fuzz_long` and the regressions have this pass.
3. **Without the notifications**, for `notifications-change-nothing`, and
   only until `*messages*`, which lists them, is open.

A `HashMap` with two things in it has the same order twice half of the
time, so a difference may not show in every run of its case. A case that
`fuzz_long` writes for `same-run-twice` may then pass now and then with the
bug still there: a fix needs a test of its own beside it.

## Running it

`cargo test` runs the same 96 seeds every time
(`a_short_run_breaks_nothing`), here and in CI. For longer, with new
seeds:

```sh
AE_FUZZ_SECONDS=600 cargo test --profile fuzz -p ae --bin ae fuzz_long -- --ignored --nocapture
```

The `fuzz` profile is a release build with overflow checks and debug
assertions. `AE_FUZZ_SEED=123` alone does that one run; with
`AE_FUZZ_SECONDS`, it is the first seed.

At the end it prints how long each part took and what broke, by
invariant (a panic also by where it is). The first run of each failure is
shrunk for up to 20 seconds and written to
`crates/ae/src/app/fuzz/regressions/`, one JSON action to a line.
A step that never ends is written whole: nothing can stop it to try
again.

## Every night

`.github/workflows/fuzz.yml` runs it for 30 minutes with new seeds, on
`main`. For each thing that breaks it opens an issue with the invariant,
the seed, the commit and the shrunk sequence, or comments on the open
issue with the same title (`.github/scripts/report-fuzz.py`; `--dry-run`
prints what it would open for the new files here). If the build or the
fuzzer itself fails there is no case, only the red run.

A seed makes the same run only on the same commit; the sequence replays
on any.

## When it finds something

`cargo test` replays every file in `regressions/`
(`every_regression_stays_fixed`) and fails until the bug is fixed. Fix
it, and commit the file with the fix. With `RUST_BACKTRACE=1` and
`-- --nocapture` that test prints where each panic comes from.

If the invariant is what is wrong, change it in `invariants.rs`, and say
there why; `every_invariant_can_break` keeps each one able to fail.
