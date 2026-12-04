//! libyaml's event parser: turns the token stream into node events.
//!
//! Only what the frontmatter loader reads is kept in the events (anchors, tags, scalar values
//! and styles); the grammar, the state machine and every error case follow libyaml.

use super::event::Event;
use super::scanner::Scanner;
use super::token::TokenData;
use super::{Error, Mark, Result, ScalarStyle};

/// A `%TAG` directive (or one of the two default ones).
struct TagDirective {
    handle: String,
    prefix: Vec<u8>,
}

/// `bytes` up to the first NUL: libyaml keeps tags as C strings, so an escaped `%00` ends one.
fn c_str(bytes: &[u8]) -> &[u8] {
    bytes
        .iter()
        .position(|&byte| byte == 0)
        .map_or(bytes, |end| bytes.get(..end).unwrap_or_default())
}

/// libyaml's event parser over a [`Scanner`].
pub struct Parser {
    scanner: Scanner,
    /// The parser states stack.
    states: Vec<ParserState>,
    /// The current parser state.
    state: ParserState,
    /// Start marks of the open collections (for error messages).
    marks: Vec<Mark>,
    /// The TAG directives of the current document.
    tag_directives: Vec<TagDirective>,
}

/// The states of the parser.
#[derive(Copy, Clone, Default, PartialEq, Eq, Debug)]
enum ParserState {
    /// Expect STREAM-START.
    #[default]
    StreamStart,
    /// Expect the beginning of an implicit document.
    ImplicitDocumentStart,
    /// Expect DOCUMENT-START.
    DocumentStart,
    /// Expect the content of a document.
    DocumentContent,
    /// Expect DOCUMENT-END.
    DocumentEnd,
    /// Expect a block node.
    BlockNode,
    /// Expect the first entry of a block sequence.
    BlockSequenceFirstEntry,
    /// Expect an entry of a block sequence.
    BlockSequenceEntry,
    /// Expect an entry of an indentless sequence.
    IndentlessSequenceEntry,
    /// Expect the first key of a block mapping.
    BlockMappingFirstKey,
    /// Expect a block mapping key.
    BlockMappingKey,
    /// Expect a block mapping value.
    BlockMappingValue,
    /// Expect the first entry of a flow sequence.
    FlowSequenceFirstEntry,
    /// Expect an entry of a flow sequence.
    FlowSequenceEntry,
    /// Expect a key of an ordered mapping.
    FlowSequenceEntryMappingKey,
    /// Expect a value of an ordered mapping.
    FlowSequenceEntryMappingValue,
    /// Expect the and of an ordered mapping entry.
    FlowSequenceEntryMappingEnd,
    /// Expect the first key of a flow mapping.
    FlowMappingFirstKey,
    /// Expect a key of a flow mapping.
    FlowMappingKey,
    /// Expect a value of a flow mapping.
    FlowMappingValue,
    /// Expect an empty value of a flow mapping.
    FlowMappingEmptyValue,
    /// Expect nothing.
    End,
}

impl Iterator for Parser {
    type Item = Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.scanner.stream_end_produced() || self.state == ParserState::End {
            None
        } else {
            Some(self.state_machine())
        }
    }
}

/// An empty plain scalar: a missing node.
const fn empty_scalar() -> Event {
    Event::Scalar {
        anchor: None,
        tag: None,
        value: String::new(),
        style: ScalarStyle::Plain,
    }
}

impl Parser {
    /// A parser over `input` (see [`Scanner::new`]).
    ///
    /// # Errors
    ///
    /// Fails when `input` holds a character YAML does not allow.
    pub fn new(input: &str) -> Result<Self> {
        Ok(Self {
            scanner: Scanner::new(input)?,
            states: Vec::with_capacity(16),
            state: ParserState::default(),
            marks: Vec::with_capacity(16),
            tag_directives: Vec::with_capacity(16),
        })
    }

    fn state_machine(&mut self) -> Result<Event> {
        match self.state {
            ParserState::StreamStart => self.parse_stream_start(),
            ParserState::ImplicitDocumentStart => self.parse_document_start(true),
            ParserState::DocumentStart => self.parse_document_start(false),
            ParserState::DocumentContent => self.parse_document_content(),
            ParserState::DocumentEnd => self.parse_document_end(),
            ParserState::BlockNode => self.parse_node(true, false),
            ParserState::BlockSequenceFirstEntry => self.parse_block_sequence_entry(true),
            ParserState::BlockSequenceEntry => self.parse_block_sequence_entry(false),
            ParserState::IndentlessSequenceEntry => self.parse_indentless_sequence_entry(),
            ParserState::BlockMappingFirstKey => self.parse_block_mapping_key(true),
            ParserState::BlockMappingKey => self.parse_block_mapping_key(false),
            ParserState::BlockMappingValue => self.parse_block_mapping_value(),
            ParserState::FlowSequenceFirstEntry => self.parse_flow_sequence_entry(true),
            ParserState::FlowSequenceEntry => self.parse_flow_sequence_entry(false),
            ParserState::FlowSequenceEntryMappingKey => {
                self.parse_flow_sequence_entry_mapping_key()
            }
            ParserState::FlowSequenceEntryMappingValue => {
                self.parse_flow_sequence_entry_mapping_value()
            }
            ParserState::FlowSequenceEntryMappingEnd => {
                self.parse_flow_sequence_entry_mapping_end()
            }
            ParserState::FlowMappingFirstKey => self.parse_flow_mapping_key(true),
            ParserState::FlowMappingKey => self.parse_flow_mapping_key(false),
            ParserState::FlowMappingValue => self.parse_flow_mapping_value(false),
            ParserState::FlowMappingEmptyValue => self.parse_flow_mapping_value(true),
            ParserState::End => Ok(Event::StreamEnd),
        }
    }

    /// Return to the state saved when the current node began.
    ///
    /// The grammar always pushes before it pops; an empty stack is reported as a parser
    /// error rather than trusted.
    fn pop_state(&mut self) -> Result<()> {
        match self.states.pop() {
            Some(state) => {
                self.state = state;
                Ok(())
            }
            None => Err(Error::parser(
                "",
                Mark::default(),
                "parser state stack is empty",
                Mark::default(),
            )),
        }
    }

    /// The start mark of the innermost open collection.
    fn pop_mark(&mut self) -> Mark {
        self.marks.pop().unwrap_or_default()
    }

    fn parse_stream_start(&mut self) -> Result<Event> {
        let token = self.scanner.peek()?;
        if matches!(token.data, TokenData::StreamStart) {
            self.state = ParserState::ImplicitDocumentStart;
            self.scanner.skip_token();
            Ok(Event::StreamStart)
        } else {
            let mark = token.start_mark;
            Err(Error::parser(
                "",
                Mark::default(),
                "did not find expected <stream-start>",
                mark,
            ))
        }
    }

    fn parse_document_start(&mut self, implicit: bool) -> Result<Event> {
        let mut token = self.scanner.peek()?;
        if !implicit {
            while matches!(token.data, TokenData::DocumentEnd) {
                self.scanner.skip_token();
                token = self.scanner.peek()?;
            }
        }
        if implicit
            && !matches!(
                token.data,
                TokenData::VersionDirective { .. }
                    | TokenData::TagDirective { .. }
                    | TokenData::DocumentStart
                    | TokenData::StreamEnd
            )
        {
            self.process_directives()?;
            self.states.push(ParserState::DocumentEnd);
            self.state = ParserState::BlockNode;
            Ok(Event::DocumentStart)
        } else if matches!(token.data, TokenData::StreamEnd) {
            self.state = ParserState::End;
            self.scanner.skip_token();
            Ok(Event::StreamEnd)
        } else {
            self.process_directives()?;
            let token = self.scanner.peek()?;
            if matches!(token.data, TokenData::DocumentStart) {
                self.states.push(ParserState::DocumentEnd);
                self.state = ParserState::DocumentContent;
                self.scanner.skip_token();
                Ok(Event::DocumentStart)
            } else {
                Err(Error::parser(
                    "",
                    Mark::default(),
                    "did not find expected <document start>",
                    token.start_mark,
                ))
            }
        }
    }

    fn parse_document_content(&mut self) -> Result<Event> {
        let token = self.scanner.peek()?;
        if let TokenData::VersionDirective { .. }
        | TokenData::TagDirective { .. }
        | TokenData::DocumentStart
        | TokenData::DocumentEnd
        | TokenData::StreamEnd = &token.data
        {
            self.pop_state()?;
            Ok(empty_scalar())
        } else {
            self.parse_node(true, false)
        }
    }

    fn parse_document_end(&mut self) -> Result<Event> {
        let token = self.scanner.peek()?;
        if matches!(token.data, TokenData::DocumentEnd) {
            self.scanner.skip_token();
        }
        self.tag_directives.clear();
        self.state = ParserState::DocumentStart;
        Ok(Event::DocumentEnd)
    }

    /// The full tag of a node, resolving its handle against the TAG directives.
    ///
    /// The result is cut at the first NUL like the C strings libyaml builds it from.
    fn resolve_tag(
        &self,
        handle: Option<String>,
        suffix: Option<Vec<u8>>,
        start_mark: Mark,
        tag_mark: Mark,
    ) -> Result<Option<Vec<u8>>> {
        let Some(handle) = handle else {
            return Ok(None);
        };
        let suffix = suffix.unwrap_or_default();
        let suffix = c_str(&suffix);
        if handle.is_empty() {
            return Ok(Some(suffix.to_vec()));
        }
        self.tag_directives
            .iter()
            .find(|directive| directive.handle == handle)
            .map(|directive| Some([c_str(&directive.prefix), suffix].concat()))
            .ok_or_else(|| {
                Error::parser(
                    "while parsing a node",
                    start_mark,
                    "found undefined tag handle",
                    tag_mark,
                )
            })
    }

    fn parse_node(&mut self, block: bool, indentless_sequence: bool) -> Result<Event> {
        let mut anchor: Option<String> = None;
        let mut tag_handle: Option<String> = None;
        let mut tag_suffix: Option<Vec<u8>> = None;
        let mut tag_mark = Mark::default();

        let mut token = self.scanner.peek_mut()?;

        if let TokenData::Alias { value } = &mut token.data {
            let event = Event::Alias {
                anchor: core::mem::take(value),
            };
            self.pop_state()?;
            self.scanner.skip_token();
            return Ok(event);
        }

        let mut start_mark = token.start_mark;
        if let TokenData::Anchor { value } = &mut token.data {
            anchor = Some(core::mem::take(value));
            self.scanner.skip_token();
            token = self.scanner.peek_mut()?;
            if let TokenData::Tag { handle, suffix } = &mut token.data {
                tag_handle = Some(core::mem::take(handle));
                tag_suffix = Some(core::mem::take(suffix));
                tag_mark = token.start_mark;
                self.scanner.skip_token();
            }
        } else if let TokenData::Tag { handle, suffix } = &mut token.data {
            tag_handle = Some(core::mem::take(handle));
            tag_suffix = Some(core::mem::take(suffix));
            tag_mark = token.start_mark;
            start_mark = tag_mark;
            self.scanner.skip_token();
            token = self.scanner.peek_mut()?;
            if let TokenData::Anchor { value } = &mut token.data {
                anchor = Some(core::mem::take(value));
                self.scanner.skip_token();
            }
        }

        let tag = self.resolve_tag(tag_handle, tag_suffix, start_mark, tag_mark)?;

        let token = self.scanner.peek_mut()?;
        if indentless_sequence && matches!(token.data, TokenData::BlockEntry) {
            self.state = ParserState::IndentlessSequenceEntry;
            Ok(Event::SequenceStart { anchor, tag })
        } else if let TokenData::Scalar { value, style } = &mut token.data {
            let event = Event::Scalar {
                anchor,
                tag,
                value: core::mem::take(value),
                style: *style,
            };
            self.pop_state()?;
            self.scanner.skip_token();
            Ok(event)
        } else if matches!(token.data, TokenData::FlowSequenceStart) {
            self.state = ParserState::FlowSequenceFirstEntry;
            Ok(Event::SequenceStart { anchor, tag })
        } else if matches!(token.data, TokenData::FlowMappingStart) {
            self.state = ParserState::FlowMappingFirstKey;
            Ok(Event::MappingStart { anchor, tag })
        } else if block && matches!(token.data, TokenData::BlockSequenceStart) {
            self.state = ParserState::BlockSequenceFirstEntry;
            Ok(Event::SequenceStart { anchor, tag })
        } else if block && matches!(token.data, TokenData::BlockMappingStart) {
            self.state = ParserState::BlockMappingFirstKey;
            Ok(Event::MappingStart { anchor, tag })
        } else if anchor.is_some() || tag.is_some() {
            self.pop_state()?;
            Ok(Event::Scalar {
                anchor,
                tag,
                value: String::new(),
                style: ScalarStyle::Plain,
            })
        } else {
            Err(Error::parser(
                if block {
                    "while parsing a block node"
                } else {
                    "while parsing a flow node"
                },
                start_mark,
                "did not find expected node content",
                token.start_mark,
            ))
        }
    }

    /// Record the start of a collection and skip its opening token.
    fn open_collection(&mut self) -> Result<()> {
        let mark = self.scanner.peek()?.start_mark;
        self.marks.push(mark);
        self.scanner.skip_token();
        Ok(())
    }

    /// End the current collection at its closing token.
    fn close_collection(&mut self, event: Event) -> Result<Event> {
        self.pop_state()?;
        self.marks.pop();
        self.scanner.skip_token();
        Ok(event)
    }

    fn parse_block_sequence_entry(&mut self, first: bool) -> Result<Event> {
        if first {
            self.open_collection()?;
        }
        let token = self.scanner.peek()?;
        if matches!(token.data, TokenData::BlockEntry) {
            self.scanner.skip_token();
            let token = self.scanner.peek()?;
            if matches!(token.data, TokenData::BlockEntry | TokenData::BlockEnd) {
                self.state = ParserState::BlockSequenceEntry;
                Ok(empty_scalar())
            } else {
                self.states.push(ParserState::BlockSequenceEntry);
                self.parse_node(true, false)
            }
        } else if matches!(token.data, TokenData::BlockEnd) {
            self.close_collection(Event::SequenceEnd)
        } else {
            let token_mark = token.start_mark;
            let mark = self.pop_mark();
            Err(Error::parser(
                "while parsing a block collection",
                mark,
                "did not find expected '-' indicator",
                token_mark,
            ))
        }
    }

    fn parse_indentless_sequence_entry(&mut self) -> Result<Event> {
        let token = self.scanner.peek()?;
        if matches!(token.data, TokenData::BlockEntry) {
            self.scanner.skip_token();
            let token = self.scanner.peek()?;
            if matches!(
                token.data,
                TokenData::BlockEntry | TokenData::Key | TokenData::Value | TokenData::BlockEnd
            ) {
                self.state = ParserState::IndentlessSequenceEntry;
                Ok(empty_scalar())
            } else {
                self.states.push(ParserState::IndentlessSequenceEntry);
                self.parse_node(true, false)
            }
        } else {
            self.pop_state()?;
            Ok(Event::SequenceEnd)
        }
    }

    fn parse_block_mapping_key(&mut self, first: bool) -> Result<Event> {
        if first {
            self.open_collection()?;
        }
        let token = self.scanner.peek()?;
        if matches!(token.data, TokenData::Key) {
            self.scanner.skip_token();
            let token = self.scanner.peek()?;
            if matches!(
                token.data,
                TokenData::Key | TokenData::Value | TokenData::BlockEnd
            ) {
                self.state = ParserState::BlockMappingValue;
                Ok(empty_scalar())
            } else {
                self.states.push(ParserState::BlockMappingValue);
                self.parse_node(true, true)
            }
        } else if matches!(token.data, TokenData::BlockEnd) {
            self.close_collection(Event::MappingEnd)
        } else {
            let token_mark = token.start_mark;
            let mark = self.pop_mark();
            Err(Error::parser(
                "while parsing a block mapping",
                mark,
                "did not find expected key",
                token_mark,
            ))
        }
    }

    fn parse_block_mapping_value(&mut self) -> Result<Event> {
        let token = self.scanner.peek()?;
        if matches!(token.data, TokenData::Value) {
            self.scanner.skip_token();
            let token = self.scanner.peek()?;
            if matches!(
                token.data,
                TokenData::Key | TokenData::Value | TokenData::BlockEnd
            ) {
                self.state = ParserState::BlockMappingKey;
                Ok(empty_scalar())
            } else {
                self.states.push(ParserState::BlockMappingKey);
                self.parse_node(true, true)
            }
        } else {
            self.state = ParserState::BlockMappingKey;
            Ok(empty_scalar())
        }
    }

    fn parse_flow_sequence_entry(&mut self, first: bool) -> Result<Event> {
        if first {
            self.open_collection()?;
        }
        let mut token = self.scanner.peek()?;
        if !matches!(token.data, TokenData::FlowSequenceEnd) {
            if !first {
                if matches!(token.data, TokenData::FlowEntry) {
                    self.scanner.skip_token();
                    token = self.scanner.peek()?;
                } else {
                    let token_mark = token.start_mark;
                    let mark = self.pop_mark();
                    return Err(Error::parser(
                        "while parsing a flow sequence",
                        mark,
                        "did not find expected ',' or ']'",
                        token_mark,
                    ));
                }
            }
            if matches!(token.data, TokenData::Key) {
                self.state = ParserState::FlowSequenceEntryMappingKey;
                self.scanner.skip_token();
                return Ok(Event::MappingStart {
                    anchor: None,
                    tag: None,
                });
            } else if !matches!(token.data, TokenData::FlowSequenceEnd) {
                self.states.push(ParserState::FlowSequenceEntry);
                return self.parse_node(false, false);
            }
        }
        self.close_collection(Event::SequenceEnd)
    }

    fn parse_flow_sequence_entry_mapping_key(&mut self) -> Result<Event> {
        let token = self.scanner.peek()?;
        if matches!(
            token.data,
            TokenData::Value | TokenData::FlowEntry | TokenData::FlowSequenceEnd
        ) {
            self.scanner.skip_token();
            self.state = ParserState::FlowSequenceEntryMappingValue;
            Ok(empty_scalar())
        } else {
            self.states.push(ParserState::FlowSequenceEntryMappingValue);
            self.parse_node(false, false)
        }
    }

    fn parse_flow_sequence_entry_mapping_value(&mut self) -> Result<Event> {
        let token = self.scanner.peek()?;
        if matches!(token.data, TokenData::Value) {
            self.scanner.skip_token();
            let token = self.scanner.peek()?;
            if !matches!(
                token.data,
                TokenData::FlowEntry | TokenData::FlowSequenceEnd
            ) {
                self.states.push(ParserState::FlowSequenceEntryMappingEnd);
                return self.parse_node(false, false);
            }
        }
        self.state = ParserState::FlowSequenceEntryMappingEnd;
        Ok(empty_scalar())
    }

    fn parse_flow_sequence_entry_mapping_end(&mut self) -> Result<Event> {
        self.scanner.peek()?;
        self.state = ParserState::FlowSequenceEntry;
        Ok(Event::MappingEnd)
    }

    fn parse_flow_mapping_key(&mut self, first: bool) -> Result<Event> {
        if first {
            self.open_collection()?;
        }
        let mut token = self.scanner.peek()?;
        if !matches!(token.data, TokenData::FlowMappingEnd) {
            if !first {
                if matches!(token.data, TokenData::FlowEntry) {
                    self.scanner.skip_token();
                    token = self.scanner.peek()?;
                } else {
                    let token_mark = token.start_mark;
                    let mark = self.pop_mark();
                    return Err(Error::parser(
                        "while parsing a flow mapping",
                        mark,
                        "did not find expected ',' or '}'",
                        token_mark,
                    ));
                }
            }
            if matches!(token.data, TokenData::Key) {
                self.scanner.skip_token();
                let token = self.scanner.peek()?;
                if !matches!(
                    token.data,
                    TokenData::Value | TokenData::FlowEntry | TokenData::FlowMappingEnd
                ) {
                    self.states.push(ParserState::FlowMappingValue);
                    return self.parse_node(false, false);
                }
                self.state = ParserState::FlowMappingValue;
                return Ok(empty_scalar());
            } else if !matches!(token.data, TokenData::FlowMappingEnd) {
                self.states.push(ParserState::FlowMappingEmptyValue);
                return self.parse_node(false, false);
            }
        }
        self.close_collection(Event::MappingEnd)
    }

    fn parse_flow_mapping_value(&mut self, empty: bool) -> Result<Event> {
        let token = self.scanner.peek()?;
        if empty {
            self.state = ParserState::FlowMappingKey;
            return Ok(empty_scalar());
        }
        if matches!(token.data, TokenData::Value) {
            self.scanner.skip_token();
            let token = self.scanner.peek()?;
            if !matches!(token.data, TokenData::FlowEntry | TokenData::FlowMappingEnd) {
                self.states.push(ParserState::FlowMappingKey);
                return self.parse_node(false, false);
            }
        }
        self.state = ParserState::FlowMappingKey;
        Ok(empty_scalar())
    }

    /// Read the `%YAML` and `%TAG` directives before a document, then add the default handles.
    fn process_directives(&mut self) -> Result<()> {
        let mut seen_version = false;
        let mut token = self.scanner.peek_mut()?;
        loop {
            if let TokenData::VersionDirective { major, minor } = &token.data {
                let mark = token.start_mark;
                if seen_version {
                    return Err(Error::parser(
                        "",
                        Mark::default(),
                        "found duplicate %YAML directive",
                        mark,
                    ));
                } else if *major != 1 || *minor != 1 && *minor != 2 {
                    return Err(Error::parser(
                        "",
                        Mark::default(),
                        "found incompatible YAML document",
                        mark,
                    ));
                }
                seen_version = true;
            } else if let TokenData::TagDirective { handle, prefix } = &mut token.data {
                let value = TagDirective {
                    handle: core::mem::take(handle),
                    prefix: core::mem::take(prefix),
                };
                let mark = token.start_mark;
                append_tag_directive(&mut self.tag_directives, value, false, mark)?;
            } else {
                break;
            }
            self.scanner.skip_token();
            token = self.scanner.peek_mut()?;
        }

        let start_mark = token.start_mark;
        for (handle, prefix) in [("!", "!"), ("!!", "tag:yaml.org,2002:")] {
            let directive = TagDirective {
                handle: handle.to_owned(),
                prefix: prefix.as_bytes().to_vec(),
            };
            append_tag_directive(&mut self.tag_directives, directive, true, start_mark)?;
        }
        Ok(())
    }
}

/// Register a TAG directive; a duplicate handle fails unless `allow_duplicates`.
fn append_tag_directive(
    tag_directives: &mut Vec<TagDirective>,
    value: TagDirective,
    allow_duplicates: bool,
    mark: Mark,
) -> Result<()> {
    if tag_directives
        .iter()
        .any(|directive| directive.handle == value.handle)
    {
        if allow_duplicates {
            return Ok(());
        }
        return Err(Error::parser(
            "",
            Mark::default(),
            "found duplicate %TAG directive",
            mark,
        ));
    }
    tag_directives.push(value);
    Ok(())
}
