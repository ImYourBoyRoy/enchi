// ./crates/enchi-core/src/meta/docs.rs
//! Shared command-doc structures and lookup helpers for built-in and compatibility-facing
//! command help.

use super::compat_docs::COMPATIBILITY_COMMAND_DOCS;
use super::public_docs::PUBLIC_COMMAND_DOCS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CommandDoc {
    pub(super) name: &'static str,
    pub(super) summary: &'static str,
    pub(super) usage: &'static str,
    pub(super) help: &'static [&'static str],
    pub(super) completions: &'static [&'static str],
}

/// Everyday spellings the CLI accepts for a command (`enchi ls` is `enchi versions`).
pub(super) const COMMAND_ALIASES: &[(&str, &str)] = &[
    ("list", "versions"),
    ("ls", "versions"),
    ("search", "available"),
    ("remove", "uninstall"),
    ("rm", "uninstall"),
    ("run", "exec"),
];

pub(super) fn command_doc(name: &str) -> Option<&'static CommandDoc> {
    let name = COMMAND_ALIASES
        .iter()
        .find(|(alias, _)| alias.eq_ignore_ascii_case(name))
        .map_or(name, |(_, command)| command);
    PUBLIC_COMMAND_DOCS
        .iter()
        .find(|doc| doc.name.eq_ignore_ascii_case(name))
        .or_else(|| {
            COMPATIBILITY_COMMAND_DOCS
                .iter()
                .find(|doc| doc.name.eq_ignore_ascii_case(name))
        })
}
