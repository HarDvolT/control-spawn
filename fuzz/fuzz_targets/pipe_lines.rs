//! Cutting a pipe's bytes into lines. Input: the limit (0 for the normal one), the size of each read, then the bytes.

#![no_main]

use cs_ipc::line::{self, LineDecoder, LineError, MAX_LINE};
use libfuzzer_sys::fuzz_target;

type Read = (Vec<String>, Option<LineError>, Result<(), LineError>);

fn read(longest: usize, bytes: &[u8], step: usize) -> Read {
    let mut decoder = LineDecoder::with_limit(longest);
    let (mut lines, mut failed) = (Vec::new(), None);
    for chunk in bytes.chunks(step) {
        decoder.push(chunk);
        loop {
            match decoder.next_line() {
                Ok(Some(line)) => lines.push(line),
                Ok(None) => break,
                Err(error) => {
                    assert_eq!(decoder.next_line(), Err(error), "after an error it must not carry on");
                    failed = Some(error);
                    break;
                }
            }
        }
    }
    (lines, failed, decoder.finish())
}

fuzz_target!(|data: &[u8]| {
    let [limit, step, bytes @ ..] = data else { return };
    let longest = if *limit == 0 { MAX_LINE } else { usize::from(*limit) };
    let whole = read(longest, bytes, bytes.len().max(1));
    assert_eq!(read(longest, bytes, usize::from(*step).max(1)), whole, "the size of each read must not matter");
    for line in &whole.0 {
        assert!(line.len() <= longest && !line.contains('\n') && !line.ends_with('\r'), "{line:?}");
        // A line sent on as text stays one line, and reads back as it was.
        if let Ok(written) = line::encode(line) {
            assert!(written.len() <= MAX_LINE + 1);
            assert_eq!(written.iter().position(|b| *b == b'\n'), Some(written.len() - 1));
            let back: String = serde_json::from_slice(&written).expect("what we write is JSON");
            assert_eq!(&back, line);
        }
    }
});
