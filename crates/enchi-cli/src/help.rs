// ./crates/enchi-cli/src/help.rs
//! Top-level help in two sizes.
//!
//! `enchi`, `enchi help` and `enchi --help` print a short list that fits a 24-line terminal;
//! `enchi --help --full` prints every command, wrapped to the terminal and paged when it is taller
//! than the screen. `enchi <command> --help` stays with clap.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::process::{Command, Stdio};

use enchi_core::{AppContext, lookup_i18n, lookup_i18n_args};

use crate::style::Style;

/// Width used when output is not a terminal, and the widest text is ever wrapped to.
const DEFAULT_WIDTH: usize = 100;
/// Below this many columns (a phone in portrait) argument placeholders are left out.
const NARROW: usize = 60;

/// `(command, arguments, description id)` for the short help, in the order a new user needs them.
const COMMON: &[(&str, &str, &str)] = &[
    ("use", "<version>", "cli-short-use"),
    ("install", "<version>", "cli-short-install"),
    ("available", "[prefix]", "cli-short-available"),
    ("versions", "", "cli-short-versions"),
    ("global", "<version>", "cli-short-global"),
    ("venv", "<command>", "cli-short-venv"),
    ("pip", "<command>", "cli-short-pip"),
    ("upgrade", "", "cli-short-upgrade"),
    ("uninstall", "<version>", "cli-short-uninstall"),
    ("status", "", "cli-short-status"),
    ("doctor", "", "cli-short-doctor"),
    ("self-update", "", "cli-short-self-update"),
];

/// Every public command, grouped. Descriptions are the `cli-<command>-about` messages.
const SECTIONS: &[(&str, &[&str])] = &[
    (
        "cli-help-selection",
        &[
            "use",
            "global",
            "local",
            "shell",
            "latest",
            "version",
            "version-name",
            "version-origin",
            "prefix",
        ],
    ),
    (
        "cli-help-provisioning",
        &["install", "available", "versions", "upgrade", "uninstall"],
    ),
    ("cli-help-environment", &["venv", "pip"]),
    (
        "cli-help-interface",
        &[
            "init",
            "gui",
            "rehash",
            "shims",
            "prompt",
            "exec",
            "completions",
        ],
    ),
    (
        "cli-help-diagnostics",
        &[
            "doctor",
            "preflight",
            "environment",
            "status",
            "config",
            "root",
            "which",
            "whence",
            "version-file",
            "version-file-read",
        ],
    ),
    (
        "cli-help-maintenance",
        &[
            "self-install",
            "self-update",
            "self-uninstall",
            "agent-skills",
            "migrate",
        ],
    ),
    ("cli-help-support", &["help", "commands", "hooks"]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopLevelHelp {
    /// No arguments at all: the short help plus what is active right now.
    Overview,
    Short,
    Full,
}

/// Recognise a request for the top-level help. `args` excludes the program name. Anything that
/// names a command, or an option other than these, is left for clap.
pub(crate) fn requested(args: &[OsString]) -> Option<TopLevelHelp> {
    if args.is_empty() {
        return Some(TopLevelHelp::Overview);
    }
    let mut full = false;
    for (at, arg) in args.iter().enumerate() {
        match arg.to_str()? {
            "-h" | "--help" => {}
            // `enchi help help` asks about the `help` command itself.
            "help" if at == 0 => {}
            "--full" | "--all" | "-a" => full = true,
            _ => return None,
        }
    }
    Some(if full {
        TopLevelHelp::Full
    } else {
        TopLevelHelp::Short
    })
}

pub(crate) fn print(kind: TopLevelHelp) {
    let size = terminal_size::terminal_size().filter(|_| io::stdout().is_terminal());
    let width = size
        .map_or(DEFAULT_WIDTH, |(columns, _)| usize::from(columns.0))
        .clamp(30, DEFAULT_WIDTH);
    let lines = match kind {
        TopLevelHelp::Overview => short(width, active_line()),
        TopLevelHelp::Short => short(width, None),
        TopLevelHelp::Full => full(width),
    };
    let style = Style::detect();
    let text: String = lines
        .iter()
        .map(|line| style.help_line(line) + "\n")
        .collect();

    let too_tall = size.is_some_and(|(_, rows)| lines.len() >= usize::from(rows.0));
    if kind == TopLevelHelp::Full && too_tall && page(&text) {
        return;
    }
    let _ = io::stdout().write_all(text.as_bytes());
}

fn title() -> String {
    format!(
        "enchi {} - {}",
        env!("CARGO_PKG_VERSION"),
        lookup_i18n("cli-about")
    )
}

fn short(width: usize, active: Option<String>) -> Vec<String> {
    let narrow = width < NARROW;
    let label = |name: &str, arguments: &str| {
        if narrow || arguments.is_empty() {
            name.to_string()
        } else {
            format!("{name} {arguments}")
        }
    };
    let column = if narrow { 12 } else { 21 };

    let mut lines = wrap(&title(), width, "");
    lines.extend(wrap(&lookup_i18n("cli-help-usage"), width, ""));
    lines.extend(active.iter().flat_map(|line| wrap(line, width, "")));
    lines.push(String::new());
    lines.push(format!("{}:", lookup_i18n("cli-help-common")));
    for (name, arguments, about) in COMMON {
        lines.extend(row(
            &label(name, arguments),
            &lookup_i18n(about),
            column,
            width,
        ));
    }
    lines.push(String::new());
    let column = 23;
    for (command, about) in [
        ("enchi help <command>", "cli-help-one-command"),
        ("enchi --help --full", "cli-help-every-command"),
    ] {
        lines.extend(row(command, &lookup_i18n(about), column, width));
    }
    lines
}

fn full(width: usize) -> Vec<String> {
    let mut lines = wrap(&title(), width, "");
    lines.extend(wrap(&lookup_i18n("cli-help-usage"), width, ""));
    for (heading, commands) in SECTIONS {
        lines.push(String::new());
        lines.push(format!("{}:", lookup_i18n(heading)));
        for name in *commands {
            let about = lookup_i18n(&format!("cli-{name}-about"));
            lines.extend(row(name, &about, 19, width));
        }
    }
    lines.push(String::new());
    for line in lookup_i18n("cli-help-concepts").lines() {
        let body = line.trim_start();
        let indent = " ".repeat(line.len() - body.len());
        lines.extend(wrap(line, width, &format!("{indent}  ")));
    }
    lines
}

/// `  label   description`, with the description wrapped under itself.
fn row(label: &str, about: &str, column: usize, width: usize) -> Vec<String> {
    let first = format!("  {label:<column$}{about}");
    wrap(&first, width, &" ".repeat(column + 2))
}

/// Break `line` at spaces so it fits `width`, starting continuation lines with `indent`.
/// Counts characters, which is exact for the shipped Latin, Cyrillic and Arabic text and close
/// enough for the short CJK descriptions, which have no spaces to break at anyway.
fn wrap(line: &str, width: usize, indent: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line.to_string();
    while rest.chars().count() > width {
        let limit = rest
            .char_indices()
            .nth(width)
            .map_or(rest.len(), |(at, _)| at);
        // Never break inside the indentation or the label column.
        let floor = if out.is_empty() {
            indent.len().min(limit)
        } else {
            indent.len()
        };
        let window_end = rest[limit..]
            .chars()
            .next()
            .map_or(limit, |c| if c == ' ' { limit + 1 } else { limit });
        let Some(at) = rest[..window_end].rfind(' ').filter(|at| *at > floor) else {
            break;
        };
        let tail = rest[at + 1..].to_string();
        rest.truncate(at);
        out.push(rest.trim_end().to_string());
        rest = format!("{indent}{tail}");
    }
    out.push(rest.trim_end().to_string());
    out
}

/// "Active now: 3.14.10 (set by ~/project/.python-version)", or how to start when nothing is
/// installed.
fn active_line() -> Option<String> {
    let ctx = AppContext::from_system().ok()?;
    if enchi_core::installed_version_names(&ctx)
        .unwrap_or_default()
        .is_empty()
    {
        return Some(lookup_i18n("cli-help-first-run"));
    }
    let selected = enchi_core::resolve_selected_versions(&ctx, true);
    Some(lookup_i18n_args(
        "cli-help-active",
        &std::collections::HashMap::from([
            ("version".to_string(), selected.versions.join(", ")),
            ("origin".to_string(), selected.origin.to_string()),
        ]),
    ))
}

/// Show `text` in the user's pager. False when there is none, so the caller prints it instead.
fn page(text: &str) -> bool {
    // A pager cannot move around a dumb terminal (an editor's output pane, for one).
    if std::env::var_os("TERM").is_some_and(|term| term == "dumb") {
        return false;
    }
    let configured = ["ENCHI_PAGER", "PAGER"]
        .iter()
        .find_map(|name| std::env::var(name).ok());
    let command = match configured.as_deref().map(str::trim) {
        Some("" | "cat") => return false,
        Some(value) => value.to_string(),
        None => "less".to_string(),
    };
    let mut words = command.split_whitespace();
    let Some(program) = words.next() else {
        return false;
    };
    let mut pager = Command::new(program);
    pager.args(words).stdin(Stdio::piped());
    if std::env::var_os("LESS").is_none() {
        // Quit when it fits, keep colour, leave the text on screen afterwards.
        pager.env("LESS", "FRX");
    }
    let Ok(mut child) = pager.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        // Quitting the pager early closes the pipe; that is not an error.
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn recognises_every_spelling_of_top_level_help() {
        assert_eq!(requested(&[]), Some(TopLevelHelp::Overview));
        for words in [&["--help"][..], &["-h"], &["help"]] {
            assert_eq!(requested(&args(words)), Some(TopLevelHelp::Short));
        }
        for words in [
            &["--help", "--full"][..],
            &["--full", "--help"],
            &["help", "--full"],
            &["help", "--all"],
            &["help", "-a"],
            &["--full"],
        ] {
            assert_eq!(requested(&args(words)), Some(TopLevelHelp::Full));
        }
        for words in [
            &["help", "install"][..],
            &["help", "help"],
            &["install", "--help"],
            &["-V"],
        ] {
            assert_eq!(requested(&args(words)), None, "{words:?}");
        }
    }

    #[test]
    fn short_help_fits_a_small_terminal() {
        let active = Some("Active now: 3.14.10 (set by /home/me/.enchi/version)".to_string());
        let lines = short(80, active);
        // 24 rows, less the prompt that follows and the command line that was typed.
        assert!(lines.len() <= 22, "{} lines", lines.len());
        assert!(lines.iter().all(|line| line.chars().count() <= 80));
    }

    #[test]
    fn help_wraps_to_a_phone_sized_terminal() {
        for line in short(40, None).into_iter().chain(full(40)) {
            // Only an unbreakable word (the docs URL) may stick out.
            assert!(
                line.chars().count() <= 40 || line.contains("https://"),
                "{line:?}"
            );
        }
        assert!(short(40, None).len() <= 26);
    }

    #[test]
    fn wrapped_text_keeps_every_word_and_its_indent() {
        let lines = row("local", "one two three four five six", 8, 24);
        assert!(lines.len() > 1);
        assert!(lines[1].starts_with(&" ".repeat(10)));
        let words: Vec<&str> = lines.iter().flat_map(|l| l.split_whitespace()).collect();
        assert_eq!(words.join(" "), "local one two three four five six");
    }

    #[test]
    fn full_help_lists_every_visible_command_and_nothing_else() {
        use clap::CommandFactory;
        let mut listed: Vec<&str> = SECTIONS
            .iter()
            .flat_map(|(_, c)| c.iter().copied())
            .collect();
        let command = crate::cli::Cli::command();
        let mut visible: Vec<&str> = command
            .get_subcommands()
            .filter(|sub| !sub.is_hide_set())
            .map(|sub| sub.get_name())
            .collect();
        listed.sort_unstable();
        visible.sort_unstable();
        assert_eq!(listed, visible);
        for (name, _, _) in COMMON {
            assert!(listed.contains(name), "{name}");
        }
    }
}
