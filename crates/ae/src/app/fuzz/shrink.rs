//! Makes a case that breaks an invariant as small as it gets.

use super::action::{Action, AgentStep, Case};

/// The smallest case found that `still_breaks`, starting from one that
/// does. `still_breaks` answers `false` to everything when there is no
/// time left, which ends it.
pub fn shrink(mut case: Case, mut still_breaks: impl FnMut(&Case) -> bool) -> Case {
    loop {
        let before = case.clone();
        drop_actions(&mut case, &mut still_breaks);
        simplify_start(&mut case, &mut still_breaks);
        simplify_actions(&mut case, &mut still_breaks);
        if case == before {
            return case;
        }
    }
}

/// Takes `change` when the case still breaks with it.
fn attempt(
    case: &mut Case,
    still_breaks: &mut impl FnMut(&Case) -> bool,
    change: impl FnOnce(&mut Case),
) -> bool {
    let mut smaller = case.clone();
    change(&mut smaller);
    let better = smaller != *case && still_breaks(&smaller);
    if better {
        *case = smaller;
    }
    better
}

/// Half of the actions at a time, then a quarter, down to one by one;
/// from the end, where fewer of the others depend on them.
fn drop_actions(case: &mut Case, still_breaks: &mut impl FnMut(&Case) -> bool) {
    let mut chunk = case.actions.len().div_ceil(2);
    while chunk > 0 {
        let mut end = case.actions.len();
        while end > 0 {
            let first = end.saturating_sub(chunk);
            attempt(case, still_breaks, |case| {
                case.actions.drain(first..end);
            });
            end = first;
        }
        chunk /= 2;
    }
}

fn simplify_start(case: &mut Case, still_breaks: &mut impl FnMut(&Case) -> bool) {
    attempt(case, still_breaks, |case| case.start.config.clear());
    attempt(case, still_breaks, |case| case.start.abnt = false);
    attempt(case, still_breaks, |case| case.start.file = true);
    attempt(case, still_breaks, |case| case.start.stop_hook = true);
    attempt(case, still_breaks, |case| {
        (case.start.width, case.start.height) = (100, 30);
    });
}

fn simplify_actions(case: &mut Case, still_breaks: &mut impl FnMut(&Case) -> bool) {
    for at in 0..case.actions.len() {
        if let Action::Wait(_) = case.actions[at] {
            attempt(case, still_breaks, |case| {
                case.actions[at] = Action::Wait(1_000)
            });
        }
        shorten_text(case, at, still_breaks);
    }
}

/// The text an action carries, half less at a time.
fn shorten_text(case: &mut Case, at: usize, still_breaks: &mut impl FnMut(&Case) -> bool) {
    let Some(len) = text_of(&mut case.actions[at]).map(|text| text.chars().count()) else {
        return;
    };
    let mut chunk = len.div_ceil(2);
    while chunk > 0 {
        let mut end = len;
        while end > 0 {
            let first = end.saturating_sub(chunk);
            attempt(case, still_breaks, |case| {
                let text = text_of(&mut case.actions[at]).expect("it had one");
                let kept = text.chars().enumerate();
                let kept = kept.filter(|(i, _)| !(first..end).contains(i));
                *text = kept.map(|(_, c)| c).collect();
            });
            end = first;
        }
        chunk /= 2;
    }
}

fn text_of(action: &mut Action) -> Option<&mut String> {
    match action {
        Action::Paste(text) | Action::Notify { text, .. } => Some(text),
        Action::Disk { text, .. } => text.as_mut(),
        Action::Agent {
            does: AgentStep::Edit { text, .. } | AgentStep::BeginEdit { text, .. },
            ..
        } => Some(text),
        _ => None,
    }
}
