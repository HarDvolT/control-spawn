// Every token here is made up.

use controlspawn_nanoleaf::{BadToken, LONGEST_TOKEN, Token};

#[test]
fn a_plain_token_is_kept_as_it_is() {
    assert_eq!(Token::new("MadeUpToken123").unwrap().reveal(), "MadeUpToken123");
    assert!(Token::new(&"a".repeat(LONGEST_TOKEN)).is_ok());
}

#[test]
fn anything_else_is_refused() {
    for bad in ["", " ", "two words", "a/b", "a?b=1", "a%2F", "..", "a\r\nb", "a\0", "t\u{f6}ken"] {
        assert!(Token::new(bad).is_err());
    }
    assert!(Token::new(&"a".repeat(LONGEST_TOKEN + 1)).is_err());
}

#[test]
fn a_token_is_never_printed() {
    let token = Token::new("MadeUpToken123").unwrap();
    assert_eq!(format!("{token:?}"), "Token(hidden)");
    assert_eq!(format!("{:?}", Some(token)), "Some(Token(hidden))");
}

#[test]
fn the_error_never_repeats_what_was_given() {
    let error = Token::new("MadeUp Token").unwrap_err();
    assert_eq!(error, BadToken);
    assert!(!error.to_string().contains("MadeUp"));
}
