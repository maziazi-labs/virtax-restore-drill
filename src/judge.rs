//! The rules for a finding: what a fork of a point proves.
//! "Rules for a finding" of `docs/HANDOFF.md` says how they must behave.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::cluster::{Look, Witness};

/// What a broken rule means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// R1: the point is `ready`, but no machine starts from it.
    DeadPoint,
    /// R2: the data in the fork is not the data that was written.
    WrongData,
    /// R3: there is no answer.
    Stuck,
    /// R4: the source machine does not survive. Decided by the trial, not here.
    SourceLost,
    /// R5: the memory of the fork says m, and one of the numbers 1 to m is not on its disk.
    LostWrite,
}

impl Kind {
    /// The name of the kind on the command line and in JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DeadPoint => "dead-point",
            Self::WrongData => "wrong-data",
            Self::Stuck => "stuck",
            Self::SourceLost => "source-lost",
            Self::LostWrite => "lost-write",
        }
    }
}

/// One broken rule, at one step of a sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub kind: Kind,
    /// The index of the operation, from 0. For a point it is the index of its `capture`.
    pub step: usize,
    /// Why the rule broke. For `wrong-data` it names no numbers.
    pub reason: String,
}

/// Why the witness breaks a condition for the data, or `None` when it breaks none.
///
/// `completed` are the numbers whose write was done, before the point was asked for; `asked` are all numbers whose
/// write was tried. A number whose write failed may be there or not. The reason names no numbers, so one kind of
/// damage does not become several groups.
pub fn wrong_with(seen: &Witness, completed: &[u64], asked: &[u64]) -> Option<String> {
    let memory = seen.memory.iter().copied().collect::<BTreeSet<_>>();
    let disk = seen.disk.iter().copied().collect::<BTreeSet<_>>();
    let asked = asked.iter().copied().collect::<BTreeSet<_>>();
    if completed.iter().any(|number| !memory.contains(number)) {
        return Some("a completed number is not in memory".into());
    }
    if completed.iter().any(|number| !disk.contains(number)) {
        return Some("a completed number is not on disk".into());
    }
    if memory.iter().any(|number| !disk.contains(number)) {
        return Some("a number in memory is not on disk".into());
    }
    if memory
        .iter()
        .chain(&disk)
        .any(|number| !asked.contains(number))
    {
        return Some("there is a number that was never asked for".into());
    }
    None
}

/// R5: the memory of the fork says m, and one of the numbers 1 to m is not on its disk.
///
/// `memory` and `blocks` are what a fault-mode fork read: the numbers the writer noted and the numbers found
/// in `/blocks`. An empty memory says nothing, and a number may appear twice.
pub fn lost_write(seen: &Witness) -> Option<String> {
    let m = seen.memory.iter().copied().max()?;
    let blocks = seen.blocks.iter().copied().collect::<BTreeSet<_>>();
    (1..=m)
        .any(|number| !blocks.contains(&number))
        .then(|| "a number in memory is not on disk".to_owned())
}

/// The finding that a look at a point proves in fault mode: R5 for a fork that runs, and R1 or R3 otherwise.
pub fn judge_fault(look: &Look, step: usize) -> Option<Finding> {
    if let Look::Runs(seen) = look {
        let reason = lost_write(seen)?;
        return Some(Finding {
            kind: Kind::LostWrite,
            step,
            reason,
        });
    }
    judge(look, &[], &[], step)
}

/// The finding that a look at a point proves, or `None` when it proves nothing.
///
/// A `Look` of `Failed` or `Unclear` is not a finding. R4 (`source-lost`) belongs to the trial.
pub fn judge(look: &Look, completed: &[u64], asked: &[u64], step: usize) -> Option<Finding> {
    let (kind, reason) = match look {
        Look::Runs(seen) => (Kind::WrongData, wrong_with(seen, completed, asked)?),
        Look::Dead(reason) => (Kind::DeadPoint, reason.clone()),
        Look::Stuck(reason) => (Kind::Stuck, reason.clone()),
        Look::Failed(_) | Look::Unclear(_) => return None,
    };
    Some(Finding { kind, step, reason })
}

/// The identity of a finding: its kind and reason, without IDs and numbers, so that two failures that differ only in
/// those compare equal.
pub fn signature(finding: &Finding) -> String {
    let reason = replace_numbers(&replace_ids(&finding.reason));
    format!("{}: {reason}", finding.kind.as_str())
}

/// The byte after an ID that starts at `at`, if one does: `[a-z]{3}_[0-9A-Za-z]+` between word boundaries.
fn id_at(bytes: &[u8], at: usize) -> Option<usize> {
    if at > 0 && is_word(bytes[at - 1]) {
        return None;
    }
    let prefix = bytes.get(at..at + 3)?;
    if !prefix.iter().all(u8::is_ascii_lowercase) || bytes.get(at + 3) != Some(&b'_') {
        return None;
    }
    let mut end = at + 4;
    while bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
        end += 1;
    }
    if end == at + 4 || bytes.get(end).is_some_and(|byte| is_word(*byte)) {
        return None;
    }
    Some(end)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Replaces each ID with `ID`, as `/\b[a-z]{3}_[0-9A-Za-z]+\b/g` does.
fn replace_ids(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut replaced_until = 0;
    for (at, ch) in text.char_indices() {
        if at < replaced_until {
            continue;
        }
        match id_at(bytes, at) {
            Some(end) => {
                out.push_str("ID");
                replaced_until = end;
            }
            None => out.push(ch),
        }
    }
    out
}

/// Replaces each run of digits with `N`, as `/\d+/g` does.
fn replace_numbers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_number = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            if !in_number {
                out.push('N');
                in_number = true;
            }
        } else {
            in_number = false;
            out.push(ch);
        }
    }
    out
}
