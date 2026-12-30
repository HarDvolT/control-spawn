/// Names from a controller end up on screen and in logs: no control characters, nothing that turns the reading direction
/// around or can't be seen, and no novels. `None` when nothing readable is left.
pub(crate) fn clean(text: &str, longest: usize) -> Option<String> {
    let text: String = text.chars().filter(|c| !c.is_control() && !unseen(*c)).take(longest).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn unseen(c: char) -> bool {
    matches!(c,
        '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
        | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}
