//! One trial: make a source machine, run a sequence of operations, look at every point and judge the source machine.
//! "Architecture", "Results" and R4 of `docs/HANDOFF.md` say how it must behave.

use std::time::Instant;

use serde::Serialize;

use crate::cluster::{Cluster, Look, Source, Trouble};
use crate::judge::{Finding, Kind, judge, wrong_with};
use crate::ops::Op;

/// `Op` lives in `ops.rs`, outside this issue's write scope; give it the kebab-case name that reports use.
impl Serialize for Op {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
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
    pub op: Op,
    pub said: String,
}

/// What a point showed: `runs`, `dead`, `stuck`, `failed` or `unclear`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PointSeen {
    pub step: usize,
    pub state: &'static str,
}

/// The record of one trial in the report.
#[derive(Debug, Serialize)]
pub struct Trial {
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
}

/// Runs one sequence on a made-up or real cluster. `Trouble::Broken` is passed on, never made into a result.
pub async fn trial(cluster: &impl Cluster, sequence: &[Op]) -> anyhow::Result<Trial> {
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
    };

    let mut source = match cluster.start().await {
        Ok(source) => source,
        Err(Trouble::Broken(error)) => return Err(error),
        Err(trouble) => {
            result.unclear.push(trouble_reason(trouble));
            result.seconds = began.elapsed().as_secs_f64();
            return Ok(result);
        }
    };
    result.started = true;

    // The source machine was made with 0 written; every write in the sequence gets a larger number, like the spike.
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
                    captures.push((step, point, completed.clone(), asked.clone()));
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
            Err(Trouble::Stuck(reason)) => result.findings.push(Finding {
                kind: Kind::Stuck,
                step: sequence.len(),
                reason,
            }),
            Err(Trouble::Lost(reason)) => result.findings.push(Finding {
                kind: Kind::SourceLost,
                step: sequence.len(),
                reason,
            }),
            Err(trouble) => result.unclear.push(trouble_reason(trouble)),
        }
    }

    for (step, point, done, tried) in captures {
        let look = cluster.look(&point).await?;
        let state = match &look {
            Look::Runs(_) => "runs",
            Look::Dead(_) => "dead",
            Look::Stuck(_) => "stuck",
            Look::Failed(_) => "failed",
            Look::Unclear(_) => "unclear",
        };
        result.points.push(PointSeen { step, state });
        if let Look::Unclear(reason) = &look {
            result.unclear.push(reason.clone());
        }
        if let Some(finding) = judge(&look, &done, &tried, step) {
            result.findings.push(finding);
        }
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

/// The reason inside a `Trouble`, without its kind prefix.
fn trouble_reason(trouble: Trouble) -> String {
    match trouble {
        Trouble::Refused(reason)
        | Trouble::Stuck(reason)
        | Trouble::Lost(reason)
        | Trouble::Unclear(reason) => reason,
        Trouble::Broken(error) => error.to_string(),
    }
}
