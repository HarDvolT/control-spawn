//! Text that comes from outside and ends up on the screen.

/// Marks that show nothing and turn the text after them around. With one, a name can read as something it isn't.
pub fn turns_text(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A real name in Arabic or Hebrew may carry them, so they are taken out and the name stays.
pub(crate) fn without_marks(mut text: String) -> String {
    text.retain(|c| !turns_text(c));
    text
}
