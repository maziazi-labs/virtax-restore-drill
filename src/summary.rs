//! Adds up the ten reports of a sweep and judges K1 and the sweep half of K2.
//! "Gates" and "Commands" of `docs/HANDOFF.md` say how it must behave.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::Context;
use serde::Deserialize;

use crate::ops::{Op, all};
use crate::shrink::Count;
use crate::trial::Outcome;

/// A sweep has ten shards, each run with up to four operations.
pub const SHARDS: usize = 10;
pub const OPERATIONS: usize = 4;
/// How many times a failure without `plug` is repeated for K2.
pub const REPEATS: usize = 5;
/// How often #2058 must be seen out of five for K1.
pub const AT_LEAST: usize = 3;

/// One report, with only the parts that the summary uses.
#[derive(Debug, Deserialize)]
struct Report {
    #[serde(default)]
    results: Vec<TrialRecord>,
    #[serde(default)]
    repeats: Vec<RepeatRecord>,
    #[serde(default)]
    groups: Vec<GroupRecord>,
}

#[derive(Debug, Deserialize)]
struct TrialRecord {
    #[serde(deserialize_with = "deserialize_ops")]
    sequence: Vec<Op>,
    outcome: OutcomeRecord,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum OutcomeRecord {
    Failed,
    Passed,
    Refused,
    Unclear,
}

impl From<OutcomeRecord> for Outcome {
    fn from(outcome: OutcomeRecord) -> Self {
        match outcome {
            OutcomeRecord::Failed => Self::Failed,
            OutcomeRecord::Passed => Self::Passed,
            OutcomeRecord::Refused => Self::Refused,
            OutcomeRecord::Unclear => Self::Unclear,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RepeatRecord {
    count: CountRecord,
}

#[derive(Debug, Deserialize)]
struct CountRecord {
    #[serde(deserialize_with = "deserialize_ops")]
    sequence: Vec<Op>,
    failed: usize,
    of: usize,
}

#[derive(Debug, Deserialize)]
struct GroupRecord {
    kind: String,
    #[serde(default)]
    confirmed: Option<ConfirmedRecord>,
}

#[derive(Debug, Deserialize)]
struct ConfirmedRecord {
    main: CountRecord,
    #[serde(default)]
    shorter: Vec<CountRecord>,
    #[serde(default)]
    longer: Option<CountRecord>,
}

/// Whether a gate is met, and the reasons it is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gate {
    pub met: bool,
    pub reasons: Vec<String>,
}

/// What the ten reports of a sweep add up to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// Always `all(4).len()`, never the number of results in the reports.
    pub total: usize,
    pub failed: usize,
    pub passed: usize,
    pub refused: usize,
    pub unclear: usize,
    /// Sequences of `all(4)` that no report has a result for.
    pub never_run: Vec<Vec<Op>>,
    /// Sequences whose result was `failed`, in the order of `all(4)`.
    pub failed_sequences: Vec<Vec<Op>>,
    /// Shards whose report file is missing, from 1 to 10.
    pub missing_shards: Vec<usize>,
    /// The count that shows #2058, when one does.
    pub found_2058: Option<Count>,
    pub k1: Gate,
    /// The sweep half of K2: failures without `plug` do not repeat and were judged five times.
    pub k2: Gate,
}

impl Summary {
    /// True only when no shard is missing and K1 and the sweep half of K2 are met.
    pub fn met(&self) -> bool {
        self.missing_shards.is_empty() && self.k1.met && self.k2.met
    }
}

/// Reads `sweep-1.json` to `sweep-10.json` from `directory` and judges them.
pub fn summarize(directory: &Path) -> anyhow::Result<Summary> {
    let (reports, missing_shards) = load(directory)?;
    let sequences = all(OPERATIONS);
    let total = sequences.len();

    let mut outcomes = HashMap::new();
    for report in &reports {
        for trial in &report.results {
            outcomes.insert(trial.sequence.clone(), Outcome::from(trial.outcome));
        }
    }

    let mut failed = 0;
    let mut passed = 0;
    let mut refused = 0;
    let mut unclear = 0;
    let mut failed_sequences = Vec::new();
    let mut never_run = Vec::new();
    for sequence in &sequences {
        match outcomes.get(sequence).copied() {
            Some(Outcome::Failed) => {
                failed += 1;
                failed_sequences.push(sequence.clone());
            }
            Some(Outcome::Passed) => passed += 1,
            Some(Outcome::Refused) => refused += 1,
            Some(Outcome::Unclear) => unclear += 1,
            None => never_run.push(sequence.clone()),
        }
    }

    let found_2058 = accepted_2058(&reports);
    let mut k1_reasons = Vec::new();
    if !never_run.is_empty() {
        k1_reasons.push(format!(
            "{} {} in no report",
            never_run.len(),
            if never_run.len() == 1 {
                "sequence is"
            } else {
                "sequences are"
            },
        ));
    }
    let needed = total * 9 / 10;
    if passed + failed < needed {
        k1_reasons.push(format!(
            "{} of {} sequences ended in passed or failed, fewer than {needed}",
            passed + failed,
            total,
        ));
    }
    if found_2058.is_none() {
        k1_reasons.push(format!(
            "#2058 was not reported as dead-point, at least {AT_LEAST} of {REPEATS}, for capture capture plug or capture plug"
        ));
    }
    let k1 = Gate {
        met: k1_reasons.is_empty(),
        reasons: k1_reasons,
    };

    let no_plug_repeats: Vec<&CountRecord> = reports
        .iter()
        .flat_map(|report| &report.repeats)
        .map(|repeat| &repeat.count)
        .filter(|count| !count.sequence.contains(&Op::Plug))
        .collect();
    let mut k2_reasons = Vec::new();
    for count in &no_plug_repeats {
        if count.failed > 0 {
            k2_reasons.push(format!(
                "{} failed again in its repeats: {} of {}",
                names(&count.sequence),
                count.failed,
                count.of,
            ));
        }
        if count.of < REPEATS {
            k2_reasons.push(format!(
                "{} was judged {} of {REPEATS} repeats",
                names(&count.sequence),
                count.of,
            ));
        }
    }
    for sequence in &failed_sequences {
        if sequence.contains(&Op::Plug) {
            continue;
        }
        let judged = no_plug_repeats
            .iter()
            .any(|count| &count.sequence == sequence);
        if !judged {
            k2_reasons.push(format!(
                "{} was judged 0 of {REPEATS} repeats",
                names(sequence)
            ));
        }
    }
    let k2 = Gate {
        met: k2_reasons.is_empty(),
        reasons: k2_reasons,
    };

    Ok(Summary {
        total,
        failed,
        passed,
        refused,
        unclear,
        never_run,
        failed_sequences,
        missing_shards,
        found_2058,
        k1,
        k2,
    })
}

fn load(directory: &Path) -> anyhow::Result<(Vec<Report>, Vec<usize>)> {
    let mut reports = Vec::new();
    let mut missing = Vec::new();
    for shard in 1..=SHARDS {
        let path = directory.join(format!("sweep-{shard}.json"));
        match fs::read_to_string(&path) {
            Ok(text) => {
                let report: Report = serde_json::from_str(&text)
                    .with_context(|| format!("reading {}", path.display()))?;
                reports.push(report);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => missing.push(shard),
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", path.display()));
            }
        }
    }
    Ok((reports, missing))
}

/// The count that shows #2058, taken from the main result of a group, from `longer`, or from `shorter`.
/// The group must be `dead-point` and the count must be `capture capture plug` or `capture plug`, 3 of 5.
fn accepted_2058(reports: &[Report]) -> Option<Count> {
    for report in reports {
        for group in &report.groups {
            if group.kind != "dead-point" {
                continue;
            }
            let Some(confirmed) = &group.confirmed else {
                continue;
            };
            for count in std::iter::once(&confirmed.main)
                .chain(confirmed.longer.iter())
                .chain(&confirmed.shorter)
            {
                if is_2058(count) {
                    return Some(Count {
                        sequence: count.sequence.clone(),
                        failed: count.failed,
                        of: count.of,
                    });
                }
            }
        }
    }
    None
}

fn is_2058(count: &CountRecord) -> bool {
    let sequence = count.sequence.as_slice();
    let named =
        sequence == [Op::Capture, Op::Capture, Op::Plug] || sequence == [Op::Capture, Op::Plug];
    named && count.failed >= AT_LEAST && count.of == REPEATS
}

fn deserialize_ops<'de, D>(deserializer: D) -> Result<Vec<Op>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let names = Vec::<String>::deserialize(deserializer)?;
    names
        .into_iter()
        .map(|name| name.parse::<Op>().map_err(serde::de::Error::custom))
        .collect()
}

/// A sequence as its operation names, separated by spaces.
fn names(sequence: &[Op]) -> String {
    sequence
        .iter()
        .map(|op| op.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "total: {}", self.total)?;
        writeln!(f, "failed: {}", self.failed)?;
        writeln!(f, "passed: {}", self.passed)?;
        writeln!(f, "refused: {}", self.refused)?;
        writeln!(f, "unclear: {}", self.unclear)?;
        if self.missing_shards.is_empty() {
            writeln!(f, "missing shards: none")?;
        } else {
            let missing: Vec<String> = self
                .missing_shards
                .iter()
                .map(|shard| format!("sweep-{shard}.json"))
                .collect();
            writeln!(f, "missing shards: {}", missing.join(", "))?;
        }
        writeln!(f, "failed sequences: {}", self.failed_sequences.len())?;
        for sequence in &self.failed_sequences {
            writeln!(f, "  {}", names(sequence))?;
        }
        writeln!(f, "never run: {}", self.never_run.len())?;
        for sequence in &self.never_run {
            writeln!(f, "  {}", names(sequence))?;
        }
        match &self.found_2058 {
            Some(count) => writeln!(
                f,
                "#2058: {}, dead-point, {} of {}",
                names(&count.sequence),
                count.failed,
                count.of,
            )?,
            None => writeln!(f, "#2058: not found")?,
        }
        write_gate(f, "K1", &self.k1)?;
        write_gate(f, "K2 (sweep)", &self.k2)
    }
}

fn write_gate(f: &mut fmt::Formatter<'_>, name: &str, gate: &Gate) -> fmt::Result {
    if gate.met {
        writeln!(f, "{name}: met")
    } else {
        writeln!(f, "{name}: not met: {}", gate.reasons.join("; "))
    }
}
