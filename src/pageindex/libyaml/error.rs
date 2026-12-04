//! Errors raised while reading, scanning or parsing a YAML stream.

pub type Result<T, E = Error> = core::result::Result<T, E>;

/// A position in the input.
#[derive(Copy, Clone, Default, Debug, PartialEq, Eq)]
pub struct Mark {
    /// UTF-8 byte offset from the start of the input.
    pub index: usize,
    /// Zero-based line.
    pub line: usize,
    /// Zero-based column, in characters.
    pub column: usize,
}

impl core::fmt::Display for Mark {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "line {} column {}", self.line + 1, self.column + 1)
    }
}

/// Which stage rejected the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Reader,
    Scanner,
    Parser,
}

/// Why the input is not a valid YAML stream.
#[derive(Debug)]
pub struct Error(Box<Report>);

#[derive(Debug)]
struct Report {
    stage: Stage,
    problem: &'static str,
    problem_mark: Mark,
    context: &'static str,
    context_mark: Mark,
    /// The rejected character, for a reader error.
    value: u32,
}

impl Error {
    /// The input holds a character that YAML does not allow.
    pub fn reader(problem: &'static str, offset: usize, value: u32) -> Self {
        Self(Box::new(Report {
            stage: Stage::Reader,
            problem,
            problem_mark: Mark {
                index: offset,
                line: 0,
                column: 0,
            },
            context: "",
            context_mark: Mark::default(),
            value,
        }))
    }

    /// The token scanner rejected the input.
    pub fn scanner(
        context: &'static str,
        context_mark: Mark,
        problem: &'static str,
        problem_mark: Mark,
    ) -> Self {
        Self(Box::new(Report {
            stage: Stage::Scanner,
            problem,
            problem_mark,
            context,
            context_mark,
            value: 0,
        }))
    }

    /// The event parser rejected the token stream.
    pub fn parser(
        context: &'static str,
        context_mark: Mark,
        problem: &'static str,
        problem_mark: Mark,
    ) -> Self {
        Self(Box::new(Report {
            stage: Stage::Parser,
            problem,
            problem_mark,
            context,
            context_mark,
            value: 0,
        }))
    }
}

impl std::error::Error for Error {}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Report {
            stage,
            problem,
            problem_mark,
            context,
            context_mark,
            value,
        } = &*self.0;
        match stage {
            Stage::Reader => write!(
                f,
                "reader error: {problem} (offset {}, value {value:#x})",
                problem_mark.index
            ),
            Stage::Scanner | Stage::Parser => {
                let name = if *stage == Stage::Scanner {
                    "scanner"
                } else {
                    "parser"
                };
                if context.is_empty() {
                    write!(f, "{name} error: {problem_mark}: {problem}")
                } else {
                    write!(
                        f,
                        "{name} error: {problem_mark}: {problem} {context} ({context_mark})"
                    )
                }
            }
        }
    }
}
