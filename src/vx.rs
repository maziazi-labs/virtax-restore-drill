//! Runs the `vx` command with time limits that hold.
//! "Limits and cleanup" and "Results" of `docs/HANDOFF.md` say how it must behave.

use std::process::{Output, Stdio};
use std::time::Duration;

use tokio::process::Command;

use crate::cluster::Trouble;

/// The limit of `vx node list` after a call ran out of time.
const API_LIMIT: Duration = Duration::from_secs(10);

/// What the shell prints after the command inside a machine, followed by its exit code.
const MARKER: &str = "drill-exit:";

/// The exit code of `vx` when the cluster has no capacity for it.
/// `Exit for Class` in virtax's `cli/src/failure.rs`.
const EXHAUSTED: i32 = 5;

/// The exit code of `vx` when the API cannot be reached.
/// `Exit for Class` in virtax's `cli/src/failure.rs`.
const UNAVAILABLE: i32 = 7;

/// What a command inside a machine said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    /// The exit code of the command, from the marker that the shell prints after it.
    pub code: i32,
    /// What the command printed, without the marker.
    pub output: String,
}

/// Runs `vx` with the arguments and the limit, and answers its standard output.
///
/// `kill_on_drop(true)` and `tokio::time::timeout`: at the limit the child gets `SIGKILL` and nobody waits for its
/// exit. Then `vx node list` is asked with 10 seconds: if it answers the result is `Stuck`, otherwise `Unclear`.
///
/// A message that names no room or capacity, or a lost connection, is `Unclear`. Any other message of `vx` is
/// `Refused`; a caller that is making a machine or looking at a point turns that into `Unclear`. An error that does
/// not come from `vx`, such as one that prevents `vx` from starting, is `Trouble::Broken`.
pub async fn vx(args: &[&str], limit: Duration) -> Result<String, Trouble> {
    let output = match run(args, limit).await? {
        Answer::Finished(output) => output,
        Answer::Late => return Err(late(args, limit).await),
    };
    match output.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Some(code) => Err(failed(code, &output.stderr)),
        None => Err(Trouble::Broken(anyhow::anyhow!(
            "{} was killed by a signal",
            call(args)
        ))),
    }
}

/// Runs `( COMMAND ); echo "drill-exit:$?"` with `sh -c` in the machine.
///
/// That marker gives the exit code of the command. It is needed because `vx machine exec` passes the exit code of
/// the command on, and exits 125 (`EXEC_FAILED`) when `vx` itself fails. Without the marker it was `vx` that
/// failed: an error, never an answer.
pub async fn inside(machine: &str, command: &str, limit: Duration) -> Result<Said, Trouble> {
    let script = format!("( {command} ); echo \"{MARKER}$?\"");
    let args = [
        "machine",
        "exec",
        "--no-terminal",
        machine,
        "--",
        "sh",
        "-c",
        &script,
    ];
    let output = match run(&args, limit).await? {
        Answer::Finished(output) => output,
        Answer::Late => return Err(late(&args, limit).await),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(said) = marker(&stdout) {
        return Ok(said);
    }
    match output.status.code() {
        // `vx` says that it ran, yet the shell did not print the marker: `vx` did not run the command.
        Some(0) => Err(Trouble::Unclear(format!(
            "{} printed no {MARKER} marker",
            call(&args)
        ))),
        Some(code) => Err(failed(code, &output.stderr)),
        None => Err(Trouble::Broken(anyhow::anyhow!(
            "{} was killed by a signal",
            call(&args)
        ))),
    }
}

/// The answer of one `vx` process.
enum Answer {
    Finished(Output),
    /// The limit passed first. The child has already been killed.
    Late,
}

/// The first two words of the call, for a reason that reads well.
fn call(args: &[&str]) -> String {
    let words: Vec<&str> = args.iter().take(2).copied().collect();
    format!("vx {}", words.join(" "))
}

/// Starts `vx` and waits for its answer, but not longer than the limit.
async fn run(args: &[&str], limit: Duration) -> Result<Answer, Trouble> {
    let mut command = Command::new("vx");
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = command.spawn().map_err(|error| {
        Trouble::Broken(
            anyhow::Error::new(error).context(format!("{} cannot be started", call(args))),
        )
    })?;
    // `timeout` consumes the future, and with it the child, as soon as it settles. At the limit that drops the
    // child before this function returns, so `kill_on_drop` sends SIGKILL right away and before the caller asks
    // whether the API still answers.
    let answer = tokio::time::timeout(limit, child.wait_with_output()).await;
    match answer {
        Ok(output) => output.map(Answer::Finished).map_err(|error| {
            Trouble::Broken(
                anyhow::Error::new(error).context(format!("{} cannot be read", call(args))),
            )
        }),
        Err(_) => Ok(Answer::Late),
    }
}

/// The error when a call ran out of time: `Stuck` when the API still answers, `Unclear` when it does not.
async fn late(args: &[&str], limit: Duration) -> Trouble {
    let reason = format!("{} did not answer in {limit:?}", call(args));
    if api_answers().await {
        Trouble::Stuck(reason)
    } else {
        Trouble::Unclear(format!(
            "{reason}, and vx node list did not answer in {API_LIMIT:?}"
        ))
    }
}

/// Asks the API whether it answers, with a limit of 10 seconds.
async fn api_answers() -> bool {
    match run(&["node", "list", "--json"], API_LIMIT).await {
        Ok(Answer::Finished(output)) => output.status.success(),
        // Does not answer in time, or cannot be started: either way it gave no answer.
        Ok(Answer::Late) | Err(_) => false,
    }
}

/// Reads the last marker in the output of `inside`. The shell prints it after the command, so the last one is ours.
fn marker(output: &str) -> Option<Said> {
    let at = output.rfind(MARKER)?;
    let code = output[at + MARKER.len()..].trim().parse::<i32>().ok()?;
    Some(Said {
        code,
        output: output[..at].to_owned(),
    })
}

/// The error that a failed `vx` becomes.
fn failed(code: i32, stderr: &[u8]) -> Trouble {
    let (reason, class) = read_error(&String::from_utf8_lossy(stderr));
    let reason = if reason.is_empty() {
        format!("vx exited with {code}")
    } else {
        reason
    };
    let no_capacity = is_capacity_error(&reason);
    let no_answer = matches!(class.as_deref(), Some("exhausted" | "unavailable"))
        || code == EXHAUSTED
        || code == UNAVAILABLE
        || lost_connection(&reason);
    if no_capacity || no_answer {
        Trouble::Unclear(reason)
    } else {
        Trouble::Refused(reason)
    }
}

/// The reason from the error output of `vx` and, when it gave one, the class of the failure.
///
/// With `--json`, `vx` prints one JSON object: `{"failure":"<class>","reason":"..."}`, sometimes after progress
/// lines on stderr. Without it, the first line that starts with `error:` holds the reason; the lines after it are
/// details and are not part of it.
fn read_error(stderr: &str) -> (String, Option<String>) {
    for line in stderr.lines().rev() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line)
            && let Some(reason) = value.get("reason").and_then(serde_json::Value::as_str)
        {
            let class = value
                .get("failure")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            return (reason.to_owned(), class);
        }
    }
    for line in stderr.lines() {
        if let Some(reason) = line.strip_prefix("error:") {
            return (reason.trim().to_owned(), None);
        }
    }
    (stderr.trim().to_owned(), None)
}

/// Whether a message names no room, no capacity, or insufficient host memory.
///
/// Virtax 0.1.24+ checks host memory before starting a fork and calls off the start with phrases such as
/// `"the host has too little memory for it"` or `"lacks memory"`, which never name `"room"` or `"capacity"`.
pub(crate) fn is_capacity_error(reason: &str) -> bool {
    let lower = reason.to_ascii_lowercase();
    has_word(&lower, "room")
        || has_word(&lower, "capacity")
        || lower.contains("too little memory")
        || lower.contains("lacks memory")
}

/// The same as the regular expression `\bword\b`: `word` with no letter, digit or `_` beside it.
fn has_word(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    text.match_indices(word).any(|(at, _)| {
        !at.checked_sub(1)
            .is_some_and(|before| is_word(bytes[before]))
            && !bytes
                .get(at + word.len())
                .is_some_and(|&after| is_word(after))
    })
}

/// Whether a message names a lost connection to the API rather than something about a machine.
///
/// These are the words that `virtax_client` uses when the API cannot be reached or the link breaks:
/// `Unreachable` and `Route` in its source, and the samples of `tests/samples/api-unreachable.json`.
fn lost_connection(reason: &str) -> bool {
    const PHRASES: [&str; 11] = [
        "dns",
        "no control node of the api answers",
        "tls to ",
        "the connection to ",
        "the api at ",
        "connection refused",
        "connection reset",
        "broken pipe",
        "no route to host",
        "network is unreachable",
        "unexpected end of file",
    ];
    let reason = reason.to_ascii_lowercase();
    PHRASES.iter().any(|phrase| reason.contains(phrase))
}
