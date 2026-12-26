// ./crates/enchi-core/src/meta/suggest.rs
//! "Did you mean" for mistyped commands.

use super::compat_docs::COMPATIBILITY_COMMAND_DOCS;
use super::docs::COMMAND_ALIASES;
use super::public_docs::PUBLIC_COMMAND_DOCS;

/// Error lines for a command that is neither built in nor a plugin.
pub(crate) fn unknown_command_lines(command: &str) -> Vec<String> {
    let mut lines = vec![format!("enchi: no such command `{command}`")];
    lines.push(if looks_like_version(command) {
        format!("hint: to use that Python version here, run `enchi use {command}`")
    } else if let Some(nearest) = nearest_command(command) {
        format!("hint: did you mean `enchi {nearest}`?")
    } else {
        "hint: run `enchi --help` for common commands, or `enchi --help --full` for all of them"
            .to_string()
    });
    lines
}

fn looks_like_version(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
}

fn nearest_command(typed: &str) -> Option<&'static str> {
    let typed = typed.to_ascii_lowercase();
    // One slip in a short word, two in a longer one: more than that is a different word.
    let allowed = if typed.chars().count() <= 4 { 1 } else { 2 };
    PUBLIC_COMMAND_DOCS
        .iter()
        .chain(COMPATIBILITY_COMMAND_DOCS)
        .map(|doc| doc.name)
        .chain(COMMAND_ALIASES.iter().map(|(alias, _)| *alias))
        .map(|name| (edit_distance(&typed, name), name))
        .filter(|(distance, _)| *distance <= allowed)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name)
}

/// Insertions, deletions, substitutions and swaps of neighbouring letters each count as one.
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut table = vec![vec![0; b.len() + 1]; a.len() + 1];
    for (i, row) in table.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in table[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let substitution = table[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut best = substitution
                .min(table[i - 1][j] + 1)
                .min(table[i][j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(table[i - 2][j - 2] + 1);
            }
            table[i][j] = best;
        }
    }
    table[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typos_point_at_the_intended_command() {
        for (typed, wanted) in [
            ("instal", "install"),
            ("isntall", "install"),
            ("verisons", "versions"),
            ("docter", "doctor"),
            ("INSTAL", "install"),
            ("lst", "list"),
        ] {
            assert_eq!(nearest_command(typed), Some(wanted), "{typed}");
        }
        assert_eq!(nearest_command("frobnicate"), None);
    }

    #[test]
    fn a_bare_version_suggests_use() {
        assert!(unknown_command_lines("3.14")[1].contains("enchi use 3.14"));
        assert!(unknown_command_lines("frobnicate")[1].contains("--help --full"));
    }
}
