//! The search: run every given sequence, repeat failures without `plug`, and shrink one failure of each kind.
//! "The sweep", "Shrinking", "Limits and cleanup" and "Commands" of `docs/HANDOFF.md` say how it must behave.

use std::cell::Cell;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::ser::SerializeSeq;

use crate::cluster::Cluster;
use crate::judge::{Finding, Kind, signature};
use crate::ops::{Op, shorter};
use crate::shrink::{Confirmed, Count, confirm, shrink};
use crate::trial::{Outcome, Trial, trial};

/// Why the search stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ended {
    /// Every sequence was run, or the time of a seed is over.
    Done,
    /// The time of a sweep ran out first.
    Time,
    /// The source machine could not be made three times in a row.
    Errors,
    /// Three machines could not be removed.
    Leftovers,
    /// `write capture` no longer passes.
    Sick,
}

/// One kind of failure, with every sequence in which it was seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Group {
    pub kind: Kind,
    pub reason: String,
    pub needs_capture: bool,
    #[serde(serialize_with = "serialize_sequences")]
    pub sequences: Vec<Vec<Op>>,
    pub confirmed: Option<Confirmed>,
}

/// Five more runs of one failure without `plug`, by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Repeat {
    pub count: Count,
    pub kind: Kind,
    pub reason: String,
}

/// Whether the list of sequences is a sweep or a seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Sweep,
    Seed,
}

/// What the run was. `planned` is 0 for a seed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct About {
    pub mode: Mode,
    pub virtax: String,
    pub run: String,
    pub planned: usize,
}

/// Everything the search found, saved after every trial.
#[derive(Debug, Serialize)]
pub struct Report {
    pub about: About,
    pub ended: Ended,
    pub results: Vec<Trial>,
    pub repeats: Vec<Repeat>,
    pub groups: Vec<Group>,
}

/// How long the search and the shrinking may take. Shrinking starts when the search time is over, so its deadline is
/// `search + shrink` from the start of the hunt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub search: Duration,
    pub shrink: Duration,
}

/// What one trial gave, without keeping the whole `Trial` when the trial is not in `results`.
#[derive(Debug, Clone)]
struct Ran {
    outcome: Outcome,
    findings: Vec<(Kind, usize, String)>,
}

/// Runs one trial after another: `refused` and `unclear` at most three times, failures without `plug` five more times,
/// then shrinks one failure of each group while time is left. Calls `save` after every trial.
pub async fn hunt(
    cluster: &impl Cluster,
    about: About,
    sequences: impl Iterator<Item = Vec<Op>>,
    limits: Limits,
    save: impl FnMut(&Report) -> anyhow::Result<()>,
) -> anyhow::Result<Report> {
    let began = Instant::now();
    let search_end = began + limits.search;
    let shrink_end = began + limits.search + limits.shrink;
    let mut runner = Runner {
        cluster,
        report: Report {
            about,
            ended: Ended::Done,
            results: Vec::new(),
            repeats: Vec::new(),
            groups: Vec::new(),
        },
        save,
        errors: 0,
        checked_leftover: 0,
    };

    'sweep: for sequence in sequences {
        if Instant::now() >= search_end {
            runner.report.ended = if runner.report.about.mode == Mode::Seed {
                Ended::Done
            } else {
                Ended::Time
            };
            break 'sweep;
        }
        for attempt in 0..3 {
            let (ran, stop) = runner
                .run(&sequence, true, |report, ran| {
                    add_groups(report, &sequence, &ran.findings)
                })
                .await?;
            if let Some(ended) = stop {
                runner.report.ended = ended;
                (runner.save)(&runner.report)?;
                return Ok(runner.report);
            }
            // Only the last result of `refused` and `unclear` counts.
            if attempt < 2 && matches!(ran.outcome, Outcome::Refused | Outcome::Unclear) {
                runner.report.results.pop();
            } else {
                break;
            }
        }
    }
    (runner.save)(&runner.report)?;

    // Every failure without `plug` is repeated by itself, before shrinking starts.
    let no_plug: Vec<(Vec<Op>, Kind, String)> = runner
        .report
        .results
        .iter()
        .filter(|result| !result.sequence.contains(&Op::Plug) && result.outcome == Outcome::Failed)
        .filter_map(|result| {
            result.findings.first().map(|finding| {
                (
                    result.sequence.clone(),
                    finding.kind,
                    finding.reason.clone(),
                )
            })
        })
        .collect();
    for (sequence, kind, reason) in no_plug {
        if Instant::now() >= shrink_end {
            (runner.save)(&runner.report)?;
            return Ok(runner.report);
        }
        let want = signature_of(kind, &reason);
        let mut repeat = Repeat {
            count: Count {
                sequence: sequence.clone(),
                failed: 0,
                of: 0,
            },
            kind,
            reason,
        };
        for _ in 0..5 {
            if Instant::now() >= shrink_end {
                (runner.save)(&runner.report)?;
                return Ok(runner.report);
            }
            let (_, stop) = runner
                .run(&sequence, false, |report, ran| {
                    let same = ran
                        .findings
                        .iter()
                        .any(|(kind, _, reason)| signature_of(*kind, reason) == want);
                    if ran.outcome == Outcome::Failed && same {
                        repeat.count.failed += 1;
                        repeat.count.of += 1;
                        upsert_repeat(report, repeat.clone());
                    } else if ran.outcome == Outcome::Passed {
                        repeat.count.of += 1;
                        upsert_repeat(report, repeat.clone());
                    }
                    // A finding with another signature is unclear, not failed, and is not counted in `of`.
                })
                .await?;
            if let Some(ended) = stop {
                runner.report.ended = ended;
                (runner.save)(&runner.report)?;
                return Ok(runner.report);
            }
        }
        upsert_repeat(&mut runner.report, repeat);
        (runner.save)(&runner.report)?;
    }

    // Groups share the time that is left; a group without enough time is reported without shrinking.
    let total = runner.report.groups.len();
    for index in 0..total {
        let now = Instant::now();
        if now >= shrink_end {
            (runner.save)(&runner.report)?;
            return Ok(runner.report);
        }
        let share = (shrink_end - now) / (total - index) as u32;
        let deadline = now + share;
        let Some(shortest) = runner.report.groups[index]
            .sequences
            .iter()
            .min_by_key(|sequence| sequence.len())
            .cloned()
        else {
            continue;
        };
        let needs_capture = runner.report.groups[index].needs_capture;
        let per_trial = average_seconds(&runner.report.results);
        let needed = 5 * (1 + shorter(&shortest).len());
        if share < Duration::from_secs_f64(per_trial * needed as f64) {
            continue;
        }
        let want = signature_of(
            runner.report.groups[index].kind,
            &runner.report.groups[index].reason,
        );
        let stopped = Cell::new(None);
        let expired = || {
            stopped.get().is_some() || Instant::now() >= deadline || Instant::now() >= shrink_end
        };
        let confirmed = {
            let mut attempt = async |sequence: &[Op]| -> anyhow::Result<Outcome> {
                let mut last = Outcome::Unclear;
                for try_no in 0..3 {
                    let (ran, stop) = runner.run(sequence, false, |_, _| {}).await?;
                    if let Some(ended) = stop {
                        stopped.set(Some(ended));
                        return Ok(last);
                    }
                    last = if ran
                        .findings
                        .iter()
                        .any(|(kind, _, reason)| signature_of(*kind, reason) == want)
                    {
                        Outcome::Failed
                    } else if ran.outcome == Outcome::Failed {
                        Outcome::Unclear
                    } else {
                        ran.outcome
                    };
                    if !matches!(last, Outcome::Refused | Outcome::Unclear) || try_no == 2 {
                        break;
                    }
                }
                Ok(last)
            };
            let accepted = shrink(&shortest, &mut attempt, needs_capture, &expired).await?;
            confirm(&accepted, &mut attempt, needs_capture, &expired).await?
        };
        runner.report.groups[index].confirmed = Some(confirmed);
        (runner.save)(&runner.report)?;
        if let Some(ended) = stopped.get() {
            runner.report.ended = ended;
            (runner.save)(&runner.report)?;
            return Ok(runner.report);
        }
    }
    (runner.save)(&runner.report)?;
    Ok(runner.report)
}

/// Runs trials, saves after every one, watches for the three stop conditions and runs the health check when needed.
struct Runner<'a, C: Cluster, F: FnMut(&Report) -> anyhow::Result<()>> {
    cluster: &'a C,
    report: Report,
    save: F,
    /// Consecutive trials in which the source machine could not be made.
    errors: usize,
    /// Count of unremoved machines already health-checked; goes back to 0 once they are gone.
    checked_leftover: usize,
}

impl<C: Cluster, F: FnMut(&Report) -> anyhow::Result<()>> Runner<'_, C, F> {
    /// Runs one trial, puts it in `results` when `keep`, calls `before_save`, and saves.
    async fn run(
        &mut self,
        sequence: &[Op],
        keep: bool,
        before_save: impl FnOnce(&mut Report, &Ran),
    ) -> anyhow::Result<(Ran, Option<Ended>)> {
        let done = trial(self.cluster, sequence).await?;
        let sick = done
            .findings
            .iter()
            .any(|finding| matches!(finding.kind, Kind::Stuck | Kind::SourceLost));
        let new_leftover = done.leftover > self.checked_leftover;
        self.checked_leftover = done.leftover;
        let mut stop = if done.leftover >= 3 {
            Some(Ended::Leftovers)
        } else if done.started {
            self.errors = 0;
            None
        } else {
            self.errors += 1;
            (self.errors >= 3).then_some(Ended::Errors)
        };
        let ran = Ran {
            outcome: done.outcome,
            findings: done
                .findings
                .iter()
                .map(|finding| (finding.kind, finding.step, finding.reason.clone()))
                .collect(),
        };
        if keep {
            self.report.results.push(done);
        }
        before_save(&mut self.report, &ran);
        (self.save)(&self.report)?;
        if stop.is_none() && (sick || new_leftover) {
            stop = self.health().await?;
        }
        Ok((ran, stop))
    }

    /// Health check: `write capture` must pass. Another check for a machine already counted is not needed.
    async fn health(&mut self) -> anyhow::Result<Option<Ended>> {
        let check = trial(self.cluster, &[Op::Write, Op::Capture]).await?;
        self.checked_leftover = check.leftover;
        (self.save)(&self.report)?;
        if check.leftover >= 3 {
            Ok(Some(Ended::Leftovers))
        } else if check.outcome == Outcome::Passed {
            Ok(None)
        } else {
            Ok(Some(Ended::Sick))
        }
    }
}

/// Adds every finding to its group of kind and reason, without IDs and numbers.
fn add_groups(report: &mut Report, sequence: &[Op], findings: &[(Kind, usize, String)]) {
    for (kind, step, reason) in findings {
        let want = signature_of(*kind, reason);
        let at = match report
            .groups
            .iter()
            .position(|group| group_signature(group) == want)
        {
            Some(at) => at,
            None => {
                report.groups.push(Group {
                    kind: *kind,
                    reason: reason.clone(),
                    needs_capture: needs_capture(*kind, *step, sequence),
                    sequences: Vec::new(),
                    confirmed: None,
                });
                report.groups.len() - 1
            }
        };
        let group = &mut report.groups[at];
        if !group.sequences.contains(&sequence.to_vec()) {
            group.sequences.push(sequence.to_vec());
        }
    }
}

fn signature_of(kind: Kind, reason: &str) -> String {
    signature(&Finding {
        kind,
        step: 0,
        reason: reason.to_owned(),
    })
}

fn group_signature(group: &Group) -> String {
    signature_of(group.kind, &group.reason)
}

/// `needs_capture` is false for `source-lost`, and for `stuck` on an operation or on the last witness of the source.
fn needs_capture(kind: Kind, step: usize, sequence: &[Op]) -> bool {
    if kind == Kind::SourceLost {
        return false;
    }
    if kind == Kind::Stuck {
        return sequence.get(step) == Some(&Op::Capture);
    }
    true
}

fn upsert_repeat(report: &mut Report, repeat: Repeat) {
    if let Some(at) = report.repeats.iter().position(|other| {
        other.count.sequence == repeat.count.sequence
            && other.kind == repeat.kind
            && other.reason == repeat.reason
    }) {
        report.repeats[at] = repeat;
    } else {
        report.repeats.push(repeat);
    }
}

fn average_seconds(results: &[Trial]) -> f64 {
    if results.is_empty() {
        return 0.0;
    }
    results.iter().map(|result| result.seconds).sum::<f64>() / results.len() as f64
}

struct Ops<'a>(&'a [Op]);

impl Serialize for Ops<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for op in self.0 {
            seq.serialize_element(op.as_str())?;
        }
        seq.end()
    }
}

fn serialize_sequences<S: serde::Serializer>(
    sequences: &[Vec<Op>],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut seq = serializer.serialize_seq(Some(sequences.len()))?;
    for sequence in sequences {
        seq.serialize_element(&Ops(sequence))?;
    }
    seq.end()
}
