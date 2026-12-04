//! Parser events, reduced to what the frontmatter loader reads.

use super::ScalarStyle;

/// One parser event.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The stream begins.
    StreamStart,
    /// The stream ends.
    StreamEnd,
    /// A document begins (explicitly with `---` or implicitly).
    DocumentStart,
    /// A document ends.
    DocumentEnd,
    /// A reference to an anchored node.
    Alias {
        /// The anchor name.
        anchor: String,
    },
    /// A scalar node.
    Scalar {
        /// The anchor name, if any.
        anchor: Option<String>,
        /// The resolved tag, if any, as libyaml's C string (it need not be UTF-8).
        tag: Option<Vec<u8>>,
        /// The scalar text.
        value: String,
        /// How the scalar was written.
        style: ScalarStyle,
    },
    /// A sequence begins.
    SequenceStart {
        /// The anchor name, if any.
        anchor: Option<String>,
        /// The resolved tag, if any, as libyaml's C string (it need not be UTF-8).
        tag: Option<Vec<u8>>,
    },
    /// A sequence ends.
    SequenceEnd,
    /// A mapping begins.
    MappingStart {
        /// The anchor name, if any.
        anchor: Option<String>,
        /// The resolved tag, if any, as libyaml's C string (it need not be UTF-8).
        tag: Option<Vec<u8>>,
    },
    /// A mapping ends.
    MappingEnd,
}
