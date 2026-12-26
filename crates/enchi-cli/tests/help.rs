// ./crates/enchi-cli/tests/help.rs
//! `enchi help <command>` must work for every command the top-level help lists.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

fn pyenv(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_enchi"))
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("PYENV_ROOT", home.join(".pyenv"))
        // An empty PATH keeps `enchi-gui`, `enchi-mcp` and any other `pyenv-*` program on the
        // developer's machine from being picked up as plugin commands that have help.
        .env("PATH", home)
        .env_remove("PYENV_VERSION")
        .env_remove("PYENV_LANG")
        .output()
        .expect("run pyenv")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Command names from the rows of `enchi --help --full` (`  name   description`).
fn listed_commands(home: &Path) -> Vec<String> {
    let help = pyenv(home, &["--help", "--full"]);
    assert!(help.status.success(), "{}", stderr(&help));
    stdout(&help)
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("  ")?;
            let name = rest.split_whitespace().next()?;
            let described = rest.len() > name.len() && rest[name.len()..].starts_with(' ');
            (described
                && name.chars().next()?.is_ascii_lowercase()
                && name.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
            .then(|| name.to_string())
        })
        .collect()
}

#[test]
fn help_shows_the_usage_and_description_of_a_command() {
    let home = TempDir::new().unwrap();
    let output = pyenv(home.path(), &["help", "install"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).starts_with("Usage: enchi install"),
        "{}",
        stdout(&output)
    );

    let usage = pyenv(home.path(), &["help", "--usage", "install"]);
    assert!(usage.status.success(), "{}", stderr(&usage));
    assert_eq!(stdout(&usage).lines().count(), 1);
}

#[test]
fn the_default_help_is_short_and_points_at_the_full_list() {
    let home = TempDir::new().unwrap();
    let short = pyenv(home.path(), &["--help"]);
    assert!(short.status.success(), "{}", stderr(&short));
    let text = stdout(&short);
    assert!(text.contains("Usage: enchi <command>"), "{text}");
    assert!(text.contains("enchi --help --full"), "{text}");
    assert!(text.lines().count() <= 22, "too tall for a laptop: {text}");
    for spelling in [&["-h"][..], &["help"]] {
        assert_eq!(stdout(&pyenv(home.path(), spelling)), text, "{spelling:?}");
    }
}

#[test]
fn every_spelling_of_the_full_help_prints_the_same_list() {
    let home = TempDir::new().unwrap();
    let full = pyenv(home.path(), &["--help", "--full"]);
    assert!(full.status.success(), "{}", stderr(&full));
    assert!(stdout(&full).lines().count() > 40);
    for spelling in [&["help", "--full"][..], &["help", "--all"], &["--full"]] {
        assert_eq!(
            stdout(&pyenv(home.path(), spelling)),
            stdout(&full),
            "{spelling:?}"
        );
    }
}

#[test]
fn enchi_alone_says_how_to_start_and_keeps_its_exit_code() {
    let home = TempDir::new().unwrap();
    let output = pyenv(home.path(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("enchi use"), "{}", stdout(&output));
}

#[test]
fn a_mistyped_command_is_answered_with_the_nearest_one() {
    let home = TempDir::new().unwrap();
    for (typed, expected) in [("instal", "install"), ("verions", "versions")] {
        let output = pyenv(home.path(), &[typed]);
        assert!(!output.status.success());
        let message = format!("{}{}", stdout(&output), stderr(&output));
        assert!(message.contains(expected), "{typed}: {message}");
    }
}

#[test]
fn familiar_names_from_other_tools_work() {
    let home = TempDir::new().unwrap();
    for (alias, command) in [("list", "versions"), ("ls", "versions")] {
        let by_alias = pyenv(home.path(), &[alias]);
        let by_name = pyenv(home.path(), &[command]);
        assert_eq!(by_alias.status.code(), by_name.status.code(), "{alias}");
        assert_eq!(stdout(&by_alias), stdout(&by_name), "{alias}");
        let help = pyenv(home.path(), &["help", alias]);
        assert!(help.status.success(), "{alias}: {}", stderr(&help));
    }
}

#[test]
fn help_for_an_unknown_command_fails_by_naming_it() {
    let home = TempDir::new().unwrap();
    let output = pyenv(home.path(), &["help", "no-such-command"]);
    assert!(!output.status.success());
    let message = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        message.contains("no such command `no-such-command`"),
        "{message}"
    );
}

#[test]
fn the_older_manual_help_spelling_still_works() {
    let home = TempDir::new().unwrap();
    let output = pyenv(home.path(), &["manual-help", "install"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).starts_with("Usage: enchi install"));
}

#[test]
fn every_command_listed_by_the_top_level_help_has_help_of_its_own() {
    let home = TempDir::new().unwrap();
    let commands = listed_commands(home.path());
    assert!(
        commands.len() > 30,
        "the command list looks too short to be real: {commands:?}"
    );
    let mut problems = Vec::new();
    for command in &commands {
        let output = pyenv(home.path(), &["help", command]);
        if !output.status.success() {
            problems.push(format!(
                "`enchi help {command}` failed: {}{}",
                stdout(&output),
                stderr(&output)
            ));
        } else if !stdout(&output).starts_with(&format!("Usage: enchi {command}")) {
            problems.push(format!(
                "`enchi help {command}` printed: {}",
                stdout(&output)
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    // The commands that used to be missing are among them.
    for command in [
        "self-install",
        "self-uninstall",
        "status",
        "prompt",
        "agent-skills",
    ] {
        assert!(commands.iter().any(|c| c == command), "{command}");
    }
}
