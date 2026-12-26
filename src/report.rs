//! The report on disk and its Markdown summary.
//! "The sweep", "Shrinking" and "Commands" of `docs/HANDOFF.md` say how it must behave.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::hunt::{About, Ended, Mode, Report};
use crate::ops::Op;
use crate::shrink::Minimal;
use crate::trial::{Outcome, Trial};

/// The directory where reports are written.
pub const DIRECTORY: &str = "results";

/// The name of the report: `sweep-K.json` for a sweep and `seed-N.json` for a seed.
pub fn file_name(about: &About) -> String {
    match about.mode {
        Mode::Seed => format!("seed-{}.json", about.run),
        Mode::Sweep => {
            let shard = about.run.split('/').next().unwrap_or(&about.run);
            format!("sweep-{shard}.json")
        }
    }
}

/// The path of the report: `results/sweep-K.json` or `results/seed-N.json`.
pub fn path(about: &About) -> PathBuf {
    Path::new(DIRECTORY).join(file_name(about))
}

/// The temporary file used to write the report, in the same directory so that the rename stays on one file system.
pub fn temp_path(about: &About) -> PathBuf {
    Path::new(DIRECTORY).join(temp_name(&file_name(about)))
}

fn temp_name(name: &str) -> String {
    format!(".{name}.tmp")
}

/// Removes the report and its temporary file of an earlier run of the same shard or seed.
pub fn remove(about: &About) {
    remove_in(Path::new(DIRECTORY), about);
}

/// Removes the report and its temporary file in `dir`.
pub fn remove_in(dir: &Path, about: &About) {
    let name = file_name(about);
    let _ = fs::remove_file(dir.join(&name));
    let _ = fs::remove_file(dir.join(temp_name(&name)));
}

/// Writes the report to `results/`, through a temporary file and a rename.
pub fn write(report: &Report) -> anyhow::Result<PathBuf> {
    write_in(Path::new(DIRECTORY), report)
}

/// Writes the report into `dir`, through a temporary file and a rename, so that a run that is stopped at any
/// moment leaves either the previous report or the new one, never half a JSON.
pub fn write_in(dir: &Path, report: &Report) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let name = file_name(&report.about);
    let target = dir.join(&name);
    let temp = dir.join(temp_name(&name));
    let written = (|| -> anyhow::Result<()> {
        let text = format!("{}\n", serde_json::to_string_pretty(report)?);
        let mut file = File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &target)?;
        Ok(())
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(target)
}

/// The exit code of `hunt`: 0 when the search was done, 1 when it stopped before the end.
pub fn exit_code(ended: Ended) -> u8 {
    match ended {
        Ended::Done => 0,
        Ended::Time | Ended::Errors | Ended::Leftovers | Ended::Sick => 1,
    }
}

/// Prints the Markdown summary to standard output and appends it to `GITHUB_STEP_SUMMARY` when that is set.
pub fn print_summary(report: &Report) {
    let text = summary(report);
    print!("{text}");
    if let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY")
        && let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = file.write_all(text.as_bytes());
    }
}

/// A Markdown summary of the report. It shows all four outcomes that a trial can have and says of a passing
/// sequence only that it did not fail in one try.
pub fn summary(report: &Report) -> String {
    let mut out = String::new();
    let title = match report.about.mode {
        Mode::Sweep => format!("Sweep {}", report.about.run),
        Mode::Seed => format!("Seed {}", report.about.run),
    };
    let _ = writeln!(out, "### {title} on virtax {}", report.about.virtax);
    let _ = writeln!(out);
    let _ = writeln!(out, "Ended: `{}`", ended_name(report.ended));
    if report.about.planned > 0 {
        let _ = writeln!(out, "Planned trials: {}", report.about.planned);
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "| Outcome | Trials |");
    let _ = writeln!(out, "| --- | ---: |");
    for outcome in [
        Outcome::Failed,
        Outcome::Passed,
        Outcome::Refused,
        Outcome::Unclear,
    ] {
        let count = report
            .results
            .iter()
            .filter(|trial| trial.outcome == outcome)
            .count();
        let _ = writeln!(out, "| `{}` | {count} |", outcome_name(outcome));
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "A sequence that passed did not fail in one try; every sequence is judged once."
    );

    if report.groups.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "No failures were found.");
    } else {
        let _ = writeln!(out);
        let _ = writeln!(out, "#### Failures");
        let _ = writeln!(out);
        for group in &report.groups {
            let _ = writeln!(out, "- **{}**: {}", group.kind.as_str(), group.reason);
            let _ = writeln!(
                out,
                "  - needs capture: {}",
                if group.needs_capture { "yes" } else { "no" }
            );
            let _ = writeln!(out, "  - sequences:");
            for sequence in &group.sequences {
                let _ = writeln!(out, "    - `{}`", sequence_name(sequence));
            }
            match &group.confirmed {
                None => {
                    let _ = writeln!(out, "  - not shrunk: no time");
                }
                Some(confirmed) => {
                    let _ = writeln!(
                        out,
                        "  - shortest: `{}` failed {} of {}; minimal: {}",
                        sequence_name(&confirmed.main.sequence),
                        confirmed.main.failed,
                        confirmed.main.of,
                        minimal_name(confirmed.minimal)
                    );
                    if let Some(longer) = &confirmed.longer {
                        let _ = writeln!(
                            out,
                            "  - longer: `{}` failed {} of {}",
                            sequence_name(&longer.sequence),
                            longer.failed,
                            longer.of
                        );
                    }
                    for shorter in &confirmed.shorter {
                        let _ = writeln!(
                            out,
                            "  - shorter: `{}` failed {} of {}",
                            sequence_name(&shorter.sequence),
                            shorter.failed,
                            shorter.of
                        );
                    }
                }
            }
        }
    }

    if !report.repeats.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "#### Repeats");
        let _ = writeln!(out);
        for repeat in &report.repeats {
            let _ = writeln!(
                out,
                "- `{}` — {}: {} ({} of {} failed)",
                sequence_name(&repeat.count.sequence),
                repeat.kind.as_str(),
                repeat.reason,
                repeat.count.failed,
                repeat.count.of
            );
        }
    }

    if !report.results.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "#### Trials");
        let _ = writeln!(out);
        let _ = writeln!(out, "| # | Sequence | Outcome | Notes |");
        let _ = writeln!(out, "| ---: | --- | --- | --- |");
        for (index, trial) in report.results.iter().enumerate() {
            let _ = writeln!(
                out,
                "| {} | `{}` | `{}` | {} |",
                index + 1,
                sequence_name(&trial.sequence),
                outcome_name(trial.outcome),
                trial_notes(trial)
            );
        }
    }

    out
}

fn trial_notes(trial: &Trial) -> String {
    let mut notes: Vec<String> = Vec::new();
    for finding in &trial.findings {
        notes.push(format!("{}: {}", finding.kind.as_str(), finding.reason));
    }
    if !trial.refused.is_empty() {
        notes.push(format!("{} refused", trial.refused.len()));
    }
    for reason in &trial.unclear {
        notes.push(format!("unclear: {reason}"));
    }
    let text = if notes.is_empty() {
        "did not fail in one try".to_owned()
    } else {
        notes.join("; ")
    };
    text.replace('|', "\\|").replace('\n', " ")
}

fn sequence_name(sequence: &[Op]) -> String {
    sequence
        .iter()
        .map(|op| op.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Failed => "failed",
        Outcome::Passed => "passed",
        Outcome::Refused => "refused",
        Outcome::Unclear => "unclear",
    }
}

fn ended_name(ended: Ended) -> &'static str {
    match ended {
        Ended::Done => "done",
        Ended::Time => "time",
        Ended::Errors => "errors",
        Ended::Leftovers => "leftovers",
        Ended::Sick => "sick",
    }
}

fn minimal_name(minimal: Minimal) -> &'static str {
    match minimal {
        Minimal::Yes => "yes",
        Minimal::No => "no",
        Minimal::Unknown => "unknown",
    }
}
