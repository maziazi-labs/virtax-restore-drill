//! One trial: make a source machine, run a sequence of operations, look at every point and judge the source machine.
//! "Architecture", "Results", R4 and "Fault mode" of `docs/HANDOFF.md` say how it must behave.

use std::time::Instant;

use serde::Serialize;
use serde::ser::SerializeSeq;

use crate::cluster::{Cluster, Look, Source, Trouble, Witness};
use crate::judge::{Finding, Kind, judge, judge_fault, wrong_with};
use crate::ops::Op;

/// Serializes one operation as its kebab-case name. `ops.rs` is outside this issue's write scope, so no `Serialize`
/// impl for `Op` lives here that a later derive in `ops.rs` could conflict with.
fn serialize_op<S: serde::Serializer>(op: &Op, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(op.as_str())
}

fn serialize_ops<S: serde::Serializer>(sequence: &[Op], serializer: S) -> Result<S::Ok, S::Error> {
    let mut seq = serializer.serialize_seq(Some(sequence.len()))?;
    for op in sequence {
        seq.serialize_element(op.as_str())?;
    }
    seq.end()
}

/// What a trial proved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Failed,
    Passed,
    Refused,
    Unclear,
}

/// An operation that virtax said no to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub step: usize,
    #[serde(serialize_with = "serialize_op")]
    pub op: Op,
    pub said: String,
}

/// What a point showed: `runs`, `dead`, `stuck`, `failed` or `unclear`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PointSeen {
    pub step: usize,
    pub state: String,
}

/// The record of one trial in the report.
#[derive(Debug, Serialize)]
pub struct Trial {
    #[serde(serialize_with = "serialize_ops")]
    pub sequence: Vec<Op>,
    pub outcome: Outcome,
    pub findings: Vec<Finding>,
    pub refused: Vec<Refusal>,
    pub points: Vec<PointSeen>,
    /// Reasons, also when the source machine could not be made.
    pub unclear: Vec<String>,
    /// Steps whose wake took more than 60 seconds.
    pub slow: Vec<usize>,
    pub started: bool,
    pub leftover: usize,
    pub seconds: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub faults: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dm_fault: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub check_gc: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub check_cow: bool,
}

/// Runs one sequence on a made-up or real cluster. `Trouble::Broken` is passed on, never made into a result.
pub async fn trial(cluster: &impl Cluster, sequence: &[Op]) -> anyhow::Result<Trial> {
    run_trial(cluster, sequence, false).await
}

/// Runs one sequence in fault mode: the writer runs in the source machine, R5 judges the forks, and a pass
/// counts only when the writer lived. Only `replay --faults` makes such a sequence.
pub async fn fault_trial(cluster: &impl Cluster, sequence: &[Op]) -> anyhow::Result<Trial> {
    run_trial(cluster, sequence, true).await
}

async fn run_trial(cluster: &impl Cluster, sequence: &[Op], faults: bool) -> anyhow::Result<Trial> {
    let began = Instant::now();
    let leftover = cluster.clean().await?;
    let mut result = Trial {
        sequence: sequence.to_vec(),
        outcome: Outcome::Unclear,
        findings: Vec::new(),
        refused: Vec::new(),
        points: Vec::new(),
        unclear: Vec::new(),
        slow: Vec::new(),
        started: false,
        leftover,
        seconds: 0.0,
        faults,
        dm_fault: None,
        workload: None,
        check_gc: false,
        check_cow: false,
    };

    let mut source = match cluster.start().await {
        Ok(source) => source,
        Err(trouble) => {
            result.unclear.push(trouble_reason(trouble)?);
            result.seconds = began.elapsed().as_secs_f64();
            return Ok(result);
        }
    };
    result.started = true;

    // The source machine was made with 0 written; every write in the sequence gets a larger number.
    let mut next = 1u64;
    let mut completed = vec![0];
    let mut asked = vec![0];
    let mut captures = Vec::new();
    let mut stopped = false;

    for (step, &op) in sequence.iter().enumerate() {
        let answer: Result<(), Trouble> = match op {
            Op::Write => {
                asked.push(next);
                let value = next;
                next += 1;
                source.write(value).await.map(|()| completed.push(value))
            }
            Op::Capture => match source.capture().await {
                Ok(point) => {
                    // A point may hold writes asked later in the sequence, because virtax answers before
                    // the capture is taken, so `asked` is read after the sequence. Only the numbers
                    // completed before this request have to be in the point.
                    captures.push((step, point, completed.clone()));
                    Ok(())
                }
                Err(trouble) => Err(trouble),
            },
            Op::Plug => source.plug().await,
            Op::Unplug => source.unplug().await,
            Op::Hibernate => source.hibernate().await.map(|slow| {
                if slow {
                    result.slow.push(step);
                }
            }),
            Op::Pause => source.pause().await,
            Op::Crash if faults => source.crash().await,
            Op::Crash => Err(Trouble::Broken(anyhow::anyhow!(
                "crash is only an operation of replay --faults"
            ))),
        };
        match answer {
            Ok(()) => {}
            Err(Trouble::Refused(said)) => result.refused.push(Refusal { step, op, said }),
            Err(Trouble::Stuck(reason)) => {
                result.findings.push(Finding {
                    kind: Kind::Stuck,
                    step,
                    reason,
                });
                stopped = true;
                break;
            }
            Err(Trouble::Lost(reason)) => {
                result.findings.push(Finding {
                    kind: Kind::SourceLost,
                    step,
                    reason,
                });
                stopped = true;
                break;
            }
            Err(Trouble::Unclear(reason)) => {
                result.unclear.push(reason);
                stopped = true;
                break;
            }
            Err(Trouble::Broken(error)) => return Err(error),
        }
    }

    if faults {
        // Look at the points first: a look waits for `virtax-storage` to come back after a crash, and then
        // the last numbers of the source tell whether the writer lived.
        let captured = look_at_points(cluster, captures, &mut result, true, &asked).await?;
        if !stopped {
            match source.read().await {
                Ok(witness) => {
                    let alive = match (last_number(&witness), captured) {
                        (Some(source), Some(captured)) => source > captured,
                        (Some(source), None) => source > 0,
                        (None, _) => false,
                    };
                    // A pass counts only when the writer lived. With a finding the trial failed anyway.
                    if !alive && result.findings.is_empty() {
                        result
                            .unclear
                            .push("the numbers of the source stopped rising".into());
                    }
                }
                Err(trouble) => judge_source_trouble(trouble, sequence.len(), &mut result)?,
            }
        }
    } else {
        if !stopped {
            // R4: the last witness of the source machine is judged at the length of the sequence.
            match source.read().await {
                Ok(witness) => {
                    if let Some(reason) = wrong_with(&witness, &completed, &asked) {
                        result.findings.push(Finding {
                            kind: Kind::SourceLost,
                            step: sequence.len(),
                            reason,
                        });
                    }
                }
                Err(trouble) => judge_source_trouble(trouble, sequence.len(), &mut result)?,
            }
        }
        let _ = look_at_points(cluster, captures, &mut result, false, &asked).await?;
    }

    result.outcome = if !result.findings.is_empty() {
        Outcome::Failed
    } else if !result.unclear.is_empty() {
        Outcome::Unclear
    } else if !result.refused.is_empty()
        || result.points.iter().any(|point| point.state == "failed")
    {
        Outcome::Refused
    } else {
        Outcome::Passed
    };
    result.seconds = began.elapsed().as_secs_f64();
    Ok(result)
}

/// Looks at every captured point. In fault mode, answers the last number that the memory of any fork says.
async fn look_at_points(
    cluster: &impl Cluster,
    captures: Vec<(usize, String, Vec<u64>)>,
    result: &mut Trial,
    faults: bool,
    asked: &[u64],
) -> anyhow::Result<Option<u64>> {
    let mut latest = None;
    for (step, point, done) in captures {
        let look = cluster.look(&point).await?;
        let state = match &look {
            Look::Runs(_) => "runs".to_string(),
            Look::Dead(_) => "dead".to_string(),
            Look::Stuck(_) => "stuck".to_string(),
            Look::Failed(_) => "failed".to_string(),
            Look::Unclear(_) => "unclear".to_string(),
        };
        result.points.push(PointSeen { step, state });
        if let Look::Unclear(reason) = &look {
            result.unclear.push(reason.clone());
        }
        if faults {
            if let Look::Runs(witness) = &look
                && let Some(number) = last_number(witness)
            {
                latest = Some(latest.map_or(number, |old: u64| old.max(number)));
            }
            if let Some(finding) = judge_fault(&look, step) {
                result.findings.push(finding);
            }
        } else if let Some(finding) = judge(&look, &done, asked, step) {
            result.findings.push(finding);
        }
    }
    Ok(latest)
}

/// The last number that the writer noted in memory, if it noted any.
fn last_number(witness: &Witness) -> Option<u64> {
    witness.memory.iter().copied().max()
}

/// What a failed read of the source machine means: R4 at the length of the sequence, or an unclear reason.
fn judge_source_trouble(trouble: Trouble, step: usize, result: &mut Trial) -> anyhow::Result<()> {
    match trouble {
        Trouble::Stuck(reason) => result.findings.push(Finding {
            kind: Kind::Stuck,
            step,
            reason,
        }),
        Trouble::Lost(reason) => result.findings.push(Finding {
            kind: Kind::SourceLost,
            step,
            reason,
        }),
        trouble => result.unclear.push(trouble_reason(trouble)?),
    }
    Ok(())
}

/// The reason inside a `Trouble`, without its kind prefix. `Broken` is passed on, never made into a result.
fn trouble_reason(trouble: Trouble) -> anyhow::Result<String> {
    match trouble {
        Trouble::Refused(reason)
        | Trouble::Stuck(reason)
        | Trouble::Lost(reason)
        | Trouble::Unclear(reason) => Ok(reason),
        Trouble::Broken(error) => Err(error),
    }
}
