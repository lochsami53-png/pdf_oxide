//! The facts about a file's bytes that a parsed object has lost: how an object
//! header is spaced, what follows `stream` and precedes `endstream`, whether
//! `/Length` is the length of the data, how a hex string is written, how big
//! a number or a string is as written.
//!
//! The loader records them where it already reads those bytes (see
//! `PdfDocument::object_facts`, the lexers' calls of [`note`]); nothing here
//! reads a file. A fact costs nothing to a load that does not ask for it: the
//! lexers set a bit of a thread-local word only for a token that breaks a rule,
//! and the object facts are a few booleans on the loader's stack.

use std::cell::Cell;

/// A hex string with an odd number of digits.
pub(crate) const HEX_ODD: u8 = 1;
/// A hex string with a character that is no hex digit or white-space.
pub(crate) const HEX_BAD: u8 = 2;
/// An integer outside the 32-bit range.
pub(crate) const INT_RANGE: u8 = 4;
/// A string of more than 32767 bytes.
pub(crate) const STRING_LENGTH: u8 = 8;
/// A name of more than 127 bytes.
pub(crate) const NAME_LENGTH: u8 = 16;

thread_local! {
    static LEXICAL: Cell<u8> = const { Cell::new(0) };
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// Starts listening: the tokens read until [`stop`] are the ones noted.
pub(crate) fn start() {
    LEXICAL.with(|c| c.set(0));
    ACTIVE.with(|a| a.set(true));
}

/// Stops listening and gives the rules the tokens read since [`start`] broke.
pub(crate) fn stop() -> u8 {
    ACTIVE.with(|a| a.set(false));
    LEXICAL.with(|c| c.replace(0))
}

/// Records that the token being read breaks the rule `bit` names, when
/// someone listens.
pub(crate) fn note(bit: u8) {
    if ACTIVE.with(Cell::get) {
        LEXICAL.with(|c| c.set(c.get() | bit));
    }
}

/// What the loader found of an indirect object's bytes that breaks a rule of
/// ISO 19005-2, 6.1.7.1 and 6.1.9. A default value is a clean object.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ObjectFacts {
    /// The object number, generation number and `obj` are not each separated
    /// by one space.
    pub bad_header_spacing: bool,
    /// The object number does not start a line.
    pub bad_number_start: bool,
    /// `obj` is not followed by an end-of-line marker.
    pub bad_obj_end: bool,
    /// `endobj` is not preceded by an end-of-line marker.
    pub bad_endobj_start: bool,
    /// `endobj` is not followed by an end-of-line marker.
    pub bad_endobj_end: bool,
    /// The facts of the stream, when the object is one.
    pub stream: Option<StreamFacts>,
}

/// The same for a stream.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StreamFacts {
    /// `stream` is not followed by CRLF or LF.
    pub bad_stream_end: bool,
    /// `endstream` is not preceded by an end-of-line marker.
    pub bad_endstream_start: bool,
    /// `/Length` is not the number of bytes between the end-of-line after
    /// `stream` and the one before `endstream`.
    pub bad_length: bool,
}

fn is_eol_byte(b: u8) -> bool {
    b == b'\n' || b == b'\r'
}

/// The length of the end-of-line marker (CRLF, LF or CR) that starts `bytes`.
fn eol_len(bytes: &[u8]) -> usize {
    match bytes {
        [b'\r', b'\n', ..] => 2,
        [b'\n', ..] | [b'\r', ..] => 1,
        _ => 0,
    }
}

/// Reads the head of an object, `N G obj` and what follows, as
/// `(bad spacing, obj not followed by an end-of-line marker)`.
pub(crate) fn header_facts(buf: &[u8]) -> (bool, bool) {
    let digits = |at: usize| buf.get(at..).unwrap_or(&[]).iter().take_while(|b| b.is_ascii_digit()).count();
    // One digit run, then exactly one space.
    let field = |at: usize| -> Option<usize> {
        let run = digits(at);
        let space = at + run;
        let single = run > 0 && buf.get(space) == Some(&b' ') && !buf.get(space + 1).is_some_and(|b| b.is_ascii_whitespace());
        single.then_some(space + 1)
    };
    let Some(at) = field(0).and_then(field) else {
        return (true, false);
    };
    if !buf.get(at..).is_some_and(|rest| rest.starts_with(b"obj")) {
        return (true, false);
    }
    (false, eol_len(buf.get(at + 3..).unwrap_or(&[])) == 0)
}

/// Whether the byte before an object's number ends a line (or there is none).
pub(crate) fn number_starts_line(before: Option<u8>) -> bool {
    before.is_none_or(is_eol_byte)
}

/// Whether `endobj` at `at` of `buf` is preceded by a line end and followed by
/// one, or by the end of the file; `file_ends` says `buf` ends where the file
/// does. Returns `(bad before, bad after)`.
pub(crate) fn endobj_facts(buf: &[u8], at: usize, file_ends: bool) -> (bool, bool) {
    let before_bad = at == 0 || !is_eol_byte(buf[at - 1]);
    let after = buf.get(at + 6..).unwrap_or(&[]);
    let after_bad = !(after.is_empty() && file_ends) && eol_len(after) == 0;
    (before_bad, after_bad)
}

/// The tail of a stream, from where its data ends: `prev` is the last byte of
/// the data, `tail` the bytes from there on, `declared_holds` whether `/Length`
/// named this very place. Returns the stream's facts and, when the tail holds
/// `endobj`, its `(bad before, bad after)`.
pub(crate) fn stream_tail(prev: Option<u8>, tail: &[u8], declared_holds: bool) -> (StreamFacts, Option<(bool, bool)>) {
    let gap = eol_len(tail);
    let keyword = tail.get(gap..).is_some_and(|rest| rest.starts_with(b"endstream"));
    let prev_eol = prev.is_some_and(is_eol_byte);
    let facts = StreamFacts {
        bad_stream_end: false,
        bad_endstream_start: !(gap > 0 || prev_eol),
        bad_length: !(declared_holds && keyword && (gap > 0 || !prev_eol)),
    };
    if !keyword {
        return (facts, None);
    }
    let rest = tail.get(gap + 9..).unwrap_or(&[]);
    let space = rest.iter().take_while(|b| b.is_ascii_whitespace() || **b == 0).count();
    let endobj = rest.get(space..).filter(|r| r.starts_with(b"endobj")).map(|r| {
        let before_bad = !(space > 0 && space == eol_len(rest));
        let after_bad = !r.get(6..).is_none_or(|a| a.is_empty() || eol_len(a) > 0);
        (before_bad, after_bad)
    });
    (facts, endobj)
}
