//! Cuts a stream of bytes into lines, with a hard limit. The other side of a pipe is never trusted to stop.

use thiserror::Error;

/// The longest line any of our pipes accepts, without the line break. The C# service uses the same number.
pub const MAX_LINE: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum LineError {
    #[error("the line is too long")]
    TooLong,
    #[error("the line isn't UTF-8")]
    NotText,
    #[error("the connection closed in the middle of a line")]
    CutOff,
}

/// Feed it bytes in any sizes and take whole lines out. After an error the connection has to be closed:
/// there is no safe place to start reading again, so the decoder keeps returning that error.
#[derive(Debug)]
pub struct LineDecoder {
    longest: usize,
    buffer: Vec<u8>,
    /// Bytes before this one hold no line break, so a slow sender can't make us search them again and again.
    searched: usize,
    failed: Option<LineError>,
}

impl Default for LineDecoder {
    fn default() -> Self {
        Self::with_limit(MAX_LINE)
    }
}

impl LineDecoder {
    /// Only for the app's side of today's pipe: the service sends an hour of history in one line. Everywhere else, the
    /// normal limit is there for a reason.
    pub fn with_limit(longest: usize) -> Self {
        Self { longest, buffer: Vec::new(), searched: 0, failed: None }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        if self.failed.is_none() {
            self.buffer.extend_from_slice(bytes);
        }
    }

    /// The next whole line, or `None` when more bytes are needed. Call it until it returns `None` after each push.
    pub fn next_line(&mut self) -> Result<Option<String>, LineError> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        let Some(end) = self.buffer[self.searched..].iter().position(|b| *b == b'\n').map(|i| i + self.searched) else {
            self.searched = self.buffer.len();
            return if self.buffer.len() > self.longest { self.fail(LineError::TooLong) } else { Ok(None) };
        };
        if end > self.longest {
            return self.fail(LineError::TooLong);
        }
        let rest = self.buffer.split_off(end + 1);
        let mut line = std::mem::replace(&mut self.buffer, rest);
        self.searched = 0;
        line.pop();
        while line.last() == Some(&b'\r') {
            line.pop();
        }
        match String::from_utf8(line) {
            Ok(line) => Ok(Some(line)),
            Err(_) => self.fail(LineError::NotText),
        }
    }

    /// Call when the other side closed the connection.
    pub fn finish(&self) -> Result<(), LineError> {
        match self.failed {
            Some(error) => Err(error),
            None if self.buffer.is_empty() => Ok(()),
            None => Err(LineError::CutOff),
        }
    }

    fn fail<T>(&mut self, error: LineError) -> Result<T, LineError> {
        self.failed = Some(error);
        self.buffer = Vec::new();
        Err(error)
    }
}

#[derive(Debug, Error)]
pub enum EncodeError {
    #[error("the message is too long")]
    TooLong,
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// One message as a line, ready to write. serde_json escapes line breaks inside text, so the only one is at the end.
pub fn encode<T: serde::Serialize>(message: &T) -> Result<Vec<u8>, EncodeError> {
    encode_up_to(message, MAX_LINE)
}

/// Only for a message whose reader uses [`LineDecoder::with_limit`] with the same number.
pub fn encode_up_to<T: serde::Serialize>(message: &T, longest: usize) -> Result<Vec<u8>, EncodeError> {
    let mut line = serde_json::to_vec(message)?;
    if line.len() > longest {
        return Err(EncodeError::TooLong);
    }
    line.push(b'\n');
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn all(decoder: &mut LineDecoder) -> Result<Vec<String>, LineError> {
        let mut lines = Vec::new();
        while let Some(line) = decoder.next_line()? {
            lines.push(line);
        }
        Ok(lines)
    }

    #[test]
    fn splits_lines_and_drops_windows_line_ends() {
        let mut d = LineDecoder::default();
        d.push(b"{\"a\":1}\r\n\n{\"b\"");
        assert_eq!(all(&mut d).unwrap(), ["{\"a\":1}", ""]);
        assert_eq!(d.finish(), Err(LineError::CutOff));
        d.push(b":2}\n");
        assert_eq!(all(&mut d).unwrap(), ["{\"b\":2}"]);
        assert_eq!(d.finish(), Ok(()));
    }

    #[test]
    fn the_limit_is_exact() {
        for (length, ok) in [(MAX_LINE, true), (MAX_LINE + 1, false)] {
            let mut d = LineDecoder::default();
            d.push(&vec![b'x'; length]);
            d.push(b"\n");
            assert_eq!(d.next_line().is_ok(), ok, "{length}");
        }
    }

    #[test]
    fn an_endless_line_is_refused_before_it_ends_and_frees_its_memory() {
        let mut d = LineDecoder::default();
        d.push(&vec![b'x'; MAX_LINE + 1]);
        assert_eq!(d.next_line(), Err(LineError::TooLong));
        d.push(b"\n{}\n");
        assert_eq!(d.next_line(), Err(LineError::TooLong), "it must not carry on after an error");
        assert_eq!((d.buffer.capacity(), d.finish()), (0, Err(LineError::TooLong)));
    }

    #[test]
    fn refuses_bytes_that_are_not_text() {
        let mut d = LineDecoder::default();
        d.push(&[0xFF, b'\n']);
        assert_eq!(d.next_line(), Err(LineError::NotText));
    }

    #[test]
    fn encode_keeps_to_one_line_and_to_the_limit() {
        assert_eq!(encode(&"two\nlines").unwrap(), b"\"two\\nlines\"\n");
        assert!(encode(&"x".repeat(MAX_LINE - 2)).is_ok());
        assert!(matches!(encode(&"x".repeat(MAX_LINE - 1)), Err(EncodeError::TooLong)));
    }

    proptest! {
        #[test]
        fn the_size_of_each_read_does_not_matter(lines in prop::collection::vec("[^\r\n]{0,40}", 0..12), cuts in prop::collection::vec(1..9usize, 1..60)) {
            let bytes = lines.iter().flat_map(|l| [l.as_bytes(), b"\n"].concat()).collect::<Vec<u8>>();
            let (mut d, mut rest, mut got) = (LineDecoder::default(), &bytes[..], Vec::new());
            for cut in cuts.iter().cycle() {
                if rest.is_empty() { break; }
                let (now, later) = rest.split_at((*cut).min(rest.len()));
                d.push(now);
                got.extend(all(&mut d).unwrap());
                rest = later;
            }
            prop_assert_eq!(got, lines);
            prop_assert_eq!(d.finish(), Ok(()));
        }

        #[test]
        fn any_bytes_at_all_never_panic(chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..50), 0..20)) {
            let mut d = LineDecoder::default();
            for chunk in chunks {
                d.push(&chunk);
                while let Ok(Some(_)) = d.next_line() {}
            }
            let _ = d.finish();
        }
    }
}
