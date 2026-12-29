// ./crates/enchi-core/src/install/compiler_compat.rs
//! Older CPython releases were written for older compilers. When a build fails because this
//! system's compiler is stricter, it is run again with the setting that answers the complaint.
//!
//! The choice comes from what the compiler says, not from a list of versions, so it also covers
//! releases and compilers that did not exist when Enchi was built. A build that the compiler
//! accepts is not affected.

/// One compiler setting, and the diagnostics that call for it.
#[derive(Debug)]
pub(super) struct CompilerFix {
    pub flag: &'static str,
    markers: &'static [&'static str],
}

/// Also added with any other fix. Code that this compiler rejects predates its default language
/// standard, and under C23 an old `configure` script gets answers wrong without saying so.
const OLDER_STANDARD: CompilerFix = CompilerFix {
    flag: "-std=gnu17",
    // C23, the default since GCC 15, made `bool`, `true` and `false` keywords and made `f()`
    // mean that `f` takes no arguments.
    markers: &[
        "cannot use keyword",
        "cannot be defined via",
        "too many arguments to function",
    ],
};

const FIXES: &[CompilerFix] = &[
    // GCC 10 stopped merging a global that several files declare.
    CompilerFix {
        flag: "-fcommon",
        markers: &["multiple definition of"],
    },
    // GCC 14 and recent Clang turned these warnings into errors.
    CompilerFix {
        flag: "-Wno-error=implicit-function-declaration",
        markers: &[
            "-Wimplicit-function-declaration]",
            "-Werror=implicit-function-declaration]",
        ],
    },
    CompilerFix {
        flag: "-Wno-error=implicit-int",
        markers: &["-Wimplicit-int]", "-Werror=implicit-int]"],
    },
    CompilerFix {
        flag: "-Wno-error=int-conversion",
        markers: &["-Wint-conversion]", "-Werror=int-conversion]"],
    },
    CompilerFix {
        flag: "-Wno-error=incompatible-pointer-types",
        markers: &[
            "-Wincompatible-pointer-types]",
            "-Werror=incompatible-pointer-types]",
        ],
    },
    CompilerFix {
        flag: "-Wno-error=return-mismatch",
        markers: &["-Wreturn-mismatch]", "-Werror=return-mismatch]"],
    },
    // The build runs the interpreter it has just compiled. Old code relies on overflow and
    // pointer behaviour that newer optimizers assume never happens, and then it crashes.
    CompilerFix {
        flag: "-fno-strict-aliasing -fwrapv",
        markers: CRASH,
    },
    // Releases before 3.8 can place an object on an 8-byte boundary that its type says is on a
    // 16-byte one, and vectorized code then faults on it (`ctypes` with GCC 15).
    CompilerFix {
        flag: "-fno-tree-vectorize",
        markers: CRASH,
    },
];

const CRASH: &[&str] = &["Segmentation fault", "] Error 139"];

/// Lines of a build's output that can call for a fix. Warnings carry the same tags as errors and
/// are no reason to change anything.
const PROBLEMS: &[&str] = &[
    "error:",
    "multiple definition of",
    "Segmentation fault",
    "] Error 139",
];

const OPAQUE_STRUCT: &[&str] = &[
    "invalid use of incomplete typedef",
    "incomplete definition of type",
];

/// The file a diagnostic is about: everything before `:line:column:`.
fn source_file(line: &str) -> &str {
    line.split(':').next().unwrap_or(line)
}

/// The fixes that the errors in `output` call for and that are not in use yet.
pub(super) fn fixes_for(
    output: &str,
    applied: &[&'static CompilerFix],
) -> Vec<&'static CompilerFix> {
    // A library that hid a structure cannot be answered with a compiler setting, so nothing
    // else in a file that runs into that is worth another build.
    let hopeless: Vec<&str> = output
        .lines()
        .filter(|line| OPAQUE_STRUCT.iter().any(|marker| line.contains(marker)))
        .map(source_file)
        .collect();
    let problems: Vec<&str> = output
        .lines()
        .filter(|line| PROBLEMS.iter().any(|problem| line.contains(problem)))
        .filter(|line| !hopeless.contains(&source_file(line)))
        .collect();
    let unused = |fix: &CompilerFix| !applied.iter().any(|used| used.flag == fix.flag);
    let called_for = |fix: &CompilerFix| {
        problems
            .iter()
            .any(|line| fix.markers.iter().any(|marker| line.contains(marker)))
    };

    let mut fixes: Vec<&'static CompilerFix> = FIXES
        .iter()
        .filter(|fix| unused(fix) && called_for(fix))
        .collect();
    if unused(&OLDER_STANDARD) && (!fixes.is_empty() || called_for(&OLDER_STANDARD)) {
        fixes.insert(0, &OLDER_STANDARD);
    }
    fixes
}

/// Everything not tried yet. An old `configure` script whose test programs are rejected records
/// the wrong answer and carries on, so the build can fail without naming the cause. This is for
/// a release the compiler has already been seen to reject, never for a first failure.
pub(super) fn remaining_fixes(applied: &[&'static CompilerFix]) -> Vec<&'static CompilerFix> {
    std::iter::once(&OLDER_STANDARD)
        .chain(FIXES)
        .filter(|fix| !applied.iter().any(|used| used.flag == fix.flag))
        .collect()
}

pub(super) fn flags(fixes: &[&CompilerFix]) -> String {
    fixes
        .iter()
        .map(|fix| fix.flag)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The value for `CC`: the compiler that would have been used, with the fixes added. `CC` rather
/// than `CFLAGS`, because every part of every release's build compiles through it.
pub(super) fn compiler_command(base: Option<&str>, fixes: &[&CompilerFix]) -> String {
    let base = base
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .unwrap_or("cc");
    format!("{base} {}", flags(fixes))
}
