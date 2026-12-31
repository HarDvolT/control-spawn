//! The only place where bytes for a keyboard are made: one question, and the reader of its answer.

use crate::Keyboard;

/// A raw HID report of QMK: <https://docs.qmk.fm/features/rawhid>.
pub const REPORT_LENGTH: usize = 32;
/// A report with its report id in front, as Windows wants it written and hands it back.
pub const MESSAGE_LENGTH: usize = 1 + REPORT_LENGTH;
/// The raw HID channel has no numbered reports, so the id is 0.
const REPORT_ID: u8 = 0;
/// The first byte of the question, and of its answer. From QMK's quantum/via.h.
const PROTOCOL_VERSION: u8 = 0x01;
/// Takes the place of the first byte when the keyboard doesn't know a question. From QMK's quantum/via.h.
const UNHANDLED: u8 = 0xFF;
/// Our own limit. VIA's documentation names versions up to 13, so a huge number is noise.
const MOST_VERSION: u16 = 255;

/// "Which protocol version do you speak?" It only reads. It is made only by [`Keyboard::version_question`], so there is
/// none for a refused device, and its bytes can't be changed.
///
/// A refused device has no [`Keyboard`], only an error:
/// ```compile_fail,E0599
/// controlspawn_qmk::Keyboard::accept(0x258A, 0x0049, 0xFF60, 0x61).version_question();
/// ```
/// It can't be filled in, made from bytes or started empty:
/// ```compile_fail,E0451
/// let question = controlspawn_qmk::VersionQuestion { bytes: [0; 33] };
/// ```
/// ```compile_fail,E0277
/// let question: controlspawn_qmk::VersionQuestion = [0u8; 33].into();
/// ```
/// ```compile_fail,E0599
/// let question = controlspawn_qmk::VersionQuestion::default();
/// ```
/// And a finished one can't be changed:
/// ```compile_fail,E0616
/// fn change(question: &mut controlspawn_qmk::VersionQuestion) { question.bytes[1] = 0x0B; }
/// ```
/// ```compile_fail,E0594
/// fn change(question: &mut controlspawn_qmk::VersionQuestion) { question.as_bytes()[1] = 0x0B; }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionQuestion {
    bytes: [u8; MESSAGE_LENGTH],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReplyError {
    #[error("the answer is {0} bytes long, not {MESSAGE_LENGTH}")]
    Length(usize),
    #[error("the answer has report id {0}, not 0")]
    ReportId(u8),
    #[error("the keyboard doesn't know the question")]
    Unhandled,
    #[error("this is not the answer to the question")]
    NotTheAnswer,
    #[error("{0} is not a believable protocol version")]
    Version(u16),
}

impl Keyboard {
    pub fn version_question(self) -> VersionQuestion {
        let mut bytes = [0; MESSAGE_LENGTH];
        bytes[0] = REPORT_ID;
        bytes[1] = PROTOCOL_VERSION;
        VersionQuestion { bytes }
    }
}

impl VersionQuestion {
    /// What to write to the device, exactly as it is: the report id, then the report.
    pub fn as_bytes(&self) -> &[u8; MESSAGE_LENGTH] {
        &self.bytes
    }

    /// Reads what came back, report id first. The answer is the question with the version filled in, high byte first, so
    /// every other byte must be as it was sent. Another program may be talking to the keyboard too.
    pub fn read(&self, answer: &[u8]) -> Result<u16, ReplyError> {
        let answer: &[u8; MESSAGE_LENGTH] = answer.try_into().map_err(|_| ReplyError::Length(answer.len()))?;
        let [id, first, high, low, rest @ ..] = *answer;
        if id != REPORT_ID {
            return Err(ReplyError::ReportId(id));
        }
        let version = u16::from_be_bytes([high, low]);
        if rest.iter().any(|byte| *byte != 0) {
            return Err(ReplyError::NotTheAnswer);
        }
        match first {
            PROTOCOL_VERSION if (1..=MOST_VERSION).contains(&version) => Ok(version),
            PROTOCOL_VERSION => Err(ReplyError::Version(version)),
            // Only the first byte is replaced, so where the version would be is still empty.
            UNHANDLED if version == 0 => Err(ReplyError::Unhandled),
            _ => Err(ReplyError::NotTheAnswer),
        }
    }
}
