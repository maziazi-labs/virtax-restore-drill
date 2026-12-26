//! Shrinks a failure and confirms it with counts.
//! "Shrinking" of `docs/HANDOFF.md` says how it must behave.

use serde::Serialize;
use serde::ser::SerializeSeq;

use crate::ops::{Op, shorter, valid};
use crate::trial::Outcome;

fn serialize_ops<S: serde::Serializer>(sequence: &[Op], serializer: S) -> Result<S::Ok, S::Error> {
    let mut seq = serializer.serialize_seq(Some(sequence.len()))?;
    for op in sequence {
        seq.serialize_element(op.as_str())?;
    }
    seq.end()
}

/// How much of the failure is left in the shortest sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Minimal {
    Yes,
    No,
    Unknown,
}

/// How often a sequence failed. Only `failed` and `passed` count in `of`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Count {
    #[serde(serialize_with = "serialize_ops")]
    pub sequence: Vec<Op>,
    pub failed: usize,
    pub of: usize,
}

/// What the five runs of a sequence and its shorter versions showed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Confirmed {
    pub main: Count,
    pub minimal: Minimal,
    pub shorter: Vec<Count>,
    pub longer: Option<Count>,
}

/// How many tries a candidate gets to show the same failure again.
const TRIES: usize = 2;
/// How many times a sequence is run in `confirm`.
const RUNS: usize = 5;

/// Shrinks a failing sequence while the same failure comes back at least once in two tries.
/// Answers every accepted sequence, the original first and the shortest last.
pub async fn shrink(
    sequence: &[Op],
    mut attempt: impl AsyncFnMut(&[Op]) -> anyhow::Result<Outcome>,
    needs_capture: bool,
    expired: impl Fn() -> bool,
) -> anyhow::Result<Vec<Vec<Op>>> {
    let mut accepted = vec![sequence.to_vec()];
    let mut best = sequence.to_vec();
    let mut size = (best.len() / 2).max(1);
    while size > 0 {
        let mut smaller = None;
        if size <= best.len() {
            for at in 0..=best.len() - size {
                if expired() {
                    return Ok(accepted);
                }
                let candidate: Vec<Op> = best
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index < at || *index >= at + size)
                    .map(|(_, &op)| op)
                    .collect();
                if !valid(&candidate) || (needs_capture && !candidate.contains(&Op::Capture)) {
                    continue;
                }
                if fails(&candidate, &mut attempt).await? {
                    smaller = Some(candidate);
                    break;
                }
            }
        }
        match smaller {
            Some(candidate) => {
                accepted.push(candidate.clone());
                best = candidate;
            }
            None if size == 1 => break,
            None => size /= 2,
        }
    }
    Ok(accepted)
}

async fn fails(
    candidate: &[Op],
    attempt: &mut impl AsyncFnMut(&[Op]) -> anyhow::Result<Outcome>,
) -> anyhow::Result<bool> {
    for _ in 0..TRIES {
        if attempt(candidate).await? == Outcome::Failed {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Runs the shortest accepted sequence five times, and the one before it when the shortest seldom fails.
/// Also runs every shorter version five times. Time can stop it early; then `minimal` is `unknown`.
pub async fn confirm(
    accepted: &[Vec<Op>],
    mut attempt: impl AsyncFnMut(&[Op]) -> anyhow::Result<Outcome>,
    needs_capture: bool,
    expired: impl Fn() -> bool,
) -> anyhow::Result<Confirmed> {
    let Some((main_sequence, before)) = accepted.split_last() else {
        anyhow::bail!("confirm needs an accepted sequence");
    };
    let mut ran_out = false;
    let main = run_five(main_sequence, &mut attempt, &expired, &mut ran_out).await?;
    let mut longer = None;
    if let Some(previous) = before.last()
        && !ran_out
        && main.failed < 3
    {
        if expired() {
            ran_out = true;
        } else {
            longer = Some(run_five(previous, &mut attempt, &expired, &mut ran_out).await?);
        }
    }
    let mut shorter_counts = Vec::new();
    if !ran_out {
        for candidate in shorter(main_sequence) {
            if needs_capture && !candidate.contains(&Op::Capture) {
                continue;
            }
            if expired() {
                ran_out = true;
                break;
            }
            let count = run_five(&candidate, &mut attempt, &expired, &mut ran_out).await?;
            shorter_counts.push(count);
            if ran_out {
                break;
            }
        }
    }
    let minimal = if ran_out {
        Minimal::Unknown
    } else if shorter_counts.iter().any(|count| count.failed > 0) {
        Minimal::No
    } else if main.failed >= 3 && !shorter_counts.is_empty() {
        Minimal::Yes
    } else {
        Minimal::Unknown
    };
    Ok(Confirmed {
        main,
        minimal,
        shorter: shorter_counts,
        longer,
    })
}

async fn run_five(
    sequence: &[Op],
    attempt: &mut impl AsyncFnMut(&[Op]) -> anyhow::Result<Outcome>,
    expired: &impl Fn() -> bool,
    ran_out: &mut bool,
) -> anyhow::Result<Count> {
    let mut count = Count {
        sequence: sequence.to_vec(),
        failed: 0,
        of: 0,
    };
    for _ in 0..RUNS {
        if expired() {
            *ran_out = true;
            break;
        }
        match attempt(sequence).await? {
            Outcome::Failed => {
                count.failed += 1;
                count.of += 1;
            }
            Outcome::Passed => count.of += 1,
            Outcome::Refused | Outcome::Unclear => {}
        }
    }
    Ok(count)
}
