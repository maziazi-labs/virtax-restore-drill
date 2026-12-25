use std::process::{Command, Output, Stdio};

fn drill(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_drill"))
        .args(args)
        .output()
        .expect("drill was built")
}

#[test]
fn a_command_that_is_not_built_yet_never_looks_like_a_pass() {
    for command in ["hunt", "replay", "check"] {
        let output = drill(&[command]);
        assert_eq!(output.status.code(), Some(2), "{command}");
        let said = String::from_utf8(output.stderr).unwrap();
        assert_eq!(said, format!("drill: {command} is not built yet\n"));
    }
}

#[test]
fn no_command_and_an_unknown_command_are_usage_errors() {
    assert_eq!(drill(&[]).status.code(), Some(2));
    assert_eq!(drill(&["hnut"]).status.code(), Some(2));
}

#[test]
fn the_version_is_the_one_that_is_released() {
    let output = drill(&["--version"]);
    assert_eq!(output.status.code(), Some(0));
    let said = String::from_utf8(output.stdout).unwrap();
    assert_eq!(said, format!("drill {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn a_panic_is_a_broken_tool_and_not_a_finding() {
    // `eprintln!` panics when nobody reads it any more.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let status = Command::new(env!("CARGO_BIN_EXE_drill"))
        .arg("hunt")
        .stderr(Stdio::from(writer))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(70));
}
