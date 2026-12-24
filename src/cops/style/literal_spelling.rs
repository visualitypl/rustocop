//! Helpers of the short string/word literal cops.
use crate::source::SourceFile;

/// Inspect syntax only at character starts from the main parse's encoding.
/// In Windows-31J, for example, a character's trailing byte can be `\\`.
pub(super) fn character_heads(
    file: &SourceFile,
    range: std::ops::Range<usize>,
) -> impl Iterator<Item = u8> + '_ {
    file.character_offsets(range).map(|i| file.bytes[i])
}

/// RuboCop's double_quotes_required?: single quotes or odd backslash runs
/// followed by anything except a double quote. Scan each static fragment once.
pub(super) fn double_quotes_required(bytes: impl Iterator<Item = u8>) -> bool {
    let mut bytes = bytes.peekable();
    while let Some(byte) = bytes.next() {
        if byte == b'\'' {
            return true;
        }
        if byte == b'\\' {
            let mut odd = true;
            while bytes.next_if_eq(&b'\\').is_some() {
                odd = !odd;
            }
            if odd && bytes.peek().is_none_or(|&b| b != b'"') {
                return true;
            }
        }
    }
    false
}
