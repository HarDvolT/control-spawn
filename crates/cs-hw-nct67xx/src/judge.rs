//! What the two files allow: rules 3, 4, 6 and 7, and the comparison of rule 5.

use crate::VerifiedBoard;
use crate::boot::{BootIdentity, UnixMillis, When, place};
use crate::file::{self, Baseline, Distrust, HEADERS, HeaderRegs, MANUAL};

/// Who may write to the `fans` folder. Lock a folder that isn't there yet before asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    /// Only SYSTEM and administrators.
    Locked,
    Open,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    SystemOrAdmins,
    Other,
    Unknown,
}

/// What the caller found where a file should be. Only a file that surely isn't there is `Missing`: access denied, a busy
/// file or any other error is `Unreadable`.
#[derive(Debug, Clone, Copy)]
pub enum Found<'a> {
    Missing,
    Unreadable,
    Bytes(&'a [u8]),
}

#[derive(Debug, Clone, Copy)]
pub struct Files<'a> {
    pub folder: Folder,
    pub baseline: Found<'a>,
    pub baseline_owner: Owner,
    /// Its owner isn't asked for: a planted mark can only make the fans louder.
    pub mark: Found<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The BIOS values of this boot. Reuse them, never read them off the chip again.
    Saved(Baseline),
    /// We wrote fans this boot, or may have, and the BIOS values are gone. Every header goes to 100%, and only a restart
    /// gives the BIOS the fans again. Ask the user for one.
    Lost(Distrust),
    /// No sign that anything of ours is on the chip, and why there is no baseline.
    Untouched(Distrust),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub state: State,
    /// False when a file or its safety couldn't be checked. Then save nothing and drive no fan. [`Verdict::handback`]
    /// still counts.
    pub may_drive: bool,
    /// Why the mark can't be believed. It then counts as present.
    pub mark_doubt: Option<Distrust>,
    marked: bool,
}

impl Verdict {
    /// What to write to each header to let go of the fans. `None`: write nothing, the BIOS has them.
    pub fn handback(&self) -> Option<[HeaderRegs; HEADERS]> {
        match self.state {
            State::Saved(baseline) => Some(baseline.regs()),
            State::Lost(_) => Some([file::FULL; HEADERS]),
            State::Untouched(_) => None,
        }
    }

    /// Before the first fan write: the baseline to save first, when the saved one was lost. When untouched, the caller reads
    /// the chip, builds a [`Baseline`] and saves that instead. No saved baseline, no write.
    pub fn save_first(&self, boot: BootIdentity) -> Option<Baseline> {
        let lost = matches!(self.state, State::Lost(why) if why != Distrust::FullSpeed);
        (lost && self.may_drive).then(|| Baseline::full_speed(boot))
    }

    /// Whether the mark must be written, after the baseline and before the first fan write.
    pub fn mark_first(&self) -> bool {
        self.may_drive && !self.marked
    }
}

/// Judges both files. A file can't say which board it is from, so this asks for the running board to be verified; a board
/// can only be changed with the PC off, and the next boot throws the files out.
pub fn judge(_board: VerifiedBoard, files: Files, boot: BootIdentity, now: UnixMillis) -> Verdict {
    let mark = match files.mark {
        Found::Missing => Ok(false),
        Found::Unreadable => Err(Distrust::Unreadable),
        Found::Bytes(bytes) => file::read_mark(bytes).and_then(|saved| match place(saved, boot, now) {
            When::ThisBoot => Ok(true),
            When::OtherBoot => Ok(false),
            When::Future => Err(Distrust::Future),
        }),
    };
    let wrote = mark != Ok(false);
    let state = match trusted(&files, boot, now) {
        Ok(baseline) if baseline.is_full_speed() => State::Lost(Distrust::FullSpeed),
        Ok(baseline) => State::Saved(baseline),
        Err(why) if wrote => State::Lost(why),
        Err(why) => State::Untouched(why),
    };
    let checked = match files.baseline {
        Found::Missing => true,
        Found::Unreadable => false,
        Found::Bytes(_) => files.baseline_owner != Owner::Unknown,
    };
    Verdict { state, may_drive: files.folder == Folder::Locked && checked, mark_doubt: mark.err(), marked: mark == Ok(true) }
}

fn trusted(files: &Files, boot: BootIdentity, now: UnixMillis) -> Result<Baseline, Distrust> {
    if matches!(files.baseline, Found::Missing) {
        return Err(Distrust::Missing);
    }
    match files.folder {
        Folder::Locked => {}
        Folder::Open => return Err(Distrust::FolderOpen),
        Folder::Unknown => return Err(Distrust::FolderUnknown),
    }
    let Found::Bytes(bytes) = files.baseline else { return Err(Distrust::Unreadable) };
    match files.baseline_owner {
        Owner::SystemOrAdmins => {}
        Owner::Other => return Err(Distrust::Owner),
        Owner::Unknown => return Err(Distrust::OwnerUnknown),
    }
    let (saved, modes, duties) = file::read_baseline(bytes)?;
    match place(saved, boot, now) {
        When::ThisBoot => file::values(saved, &modes, &duties),
        When::OtherBoot => Err(Distrust::OtherBoot),
        When::Future => Err(Distrust::Future),
    }
}

/// Rule 5: the headers (1 to 7) that don't read as handed back. The mode must match. In manual mode the duty must too, or a
/// fan left slow would pass. In the other modes the chip moves the duty itself.
pub fn unconfirmed(expected: &[HeaderRegs; HEADERS], read: &[HeaderRegs; HEADERS]) -> Vec<usize> {
    (1..)
        .zip(expected.iter().zip(read))
        .filter(|(_, (want, got))| got.mode != want.mode || (want.mode == MANUAL && got.duty != want.duty))
        .map(|(header, _)| header)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChipId, MAX_BYTES, mark_bytes, verify};
    use proptest::prelude::*;

    const START: i64 = 1_798_618_140_000;
    const NOW: UnixMillis = UnixMillis(START + 3_600_000);

    fn board() -> VerifiedBoard {
        verify("ROG STRIX B850-F GAMING WIFI", ChipId(0xD806), 0x290).unwrap()
    }

    fn boot(id: i64) -> BootIdentity {
        BootIdentity { id: Some(id), started_at: UnixMillis(START) }
    }

    /// BIOS curves on the first six headers, the pump manual at 100%.
    fn bios(id: i64) -> Baseline {
        let mut regs = [HeaderRegs { mode: 4, duty: 120 }; HEADERS];
        regs[6] = file::FULL;
        Baseline::new(boot(id), regs).unwrap()
    }

    fn judged(folder: Folder, baseline: Found, owner: Owner, mark: Found) -> Verdict {
        judge(board(), Files { folder, baseline, baseline_owner: owner, mark }, boot(412), NOW)
    }

    fn good(baseline: Found, mark: Found) -> Verdict {
        judged(Folder::Locked, baseline, Owner::SystemOrAdmins, mark)
    }

    const FULL_SPEED: Option<[HeaderRegs; HEADERS]> = Some([file::FULL; HEADERS]);

    #[test]
    fn the_saved_values_of_this_boot_are_reused() {
        let (saved, mark) = (bios(412).to_bytes(), mark_bytes(boot(412)));
        let verdict = good(Found::Bytes(&saved), Found::Bytes(&mark));
        assert_eq!(verdict.state, State::Saved(bios(412)));
        assert_eq!(verdict.handback(), Some(bios(412).regs()));
        assert!(verdict.may_drive && !verdict.mark_first());
        assert_eq!(verdict.save_first(boot(412)), None);
        assert_eq!(verdict.mark_doubt, None);
    }

    #[test]
    fn a_baseline_without_a_mark_is_still_handed_back_and_marked_before_a_write() {
        let (saved, old) = (bios(412).to_bytes(), mark_bytes(boot(411)));
        for mark in [Found::Missing, Found::Bytes(&old)] {
            let verdict = good(Found::Bytes(&saved), mark);
            assert_eq!(verdict.handback(), Some(bios(412).regs()));
            assert!(verdict.mark_first());
        }
    }

    #[test]
    fn with_no_baseline_and_no_mark_the_chip_is_left_alone_and_may_be_read() {
        let old = mark_bytes(boot(411));
        for mark in [Found::Missing, Found::Bytes(&old)] {
            let verdict = good(Found::Missing, mark);
            assert_eq!(verdict.state, State::Untouched(Distrust::Missing));
            assert_eq!(verdict.handback(), None);
            assert!(verdict.may_drive && verdict.mark_first());
            assert_eq!(verdict.save_first(boot(412)), None);
        }
    }

    #[test]
    fn files_from_an_earlier_boot_are_read_again() {
        let (saved, mark) = (bios(411).to_bytes(), mark_bytes(boot(411)));
        let verdict = good(Found::Bytes(&saved), Found::Bytes(&mark));
        assert_eq!(verdict.state, State::Untouched(Distrust::OtherBoot));
        assert!(verdict.may_drive);
    }

    /// Every way a baseline can fail: the folder, what is there, the owner, and the reason.
    fn bad_baselines() -> Vec<(Folder, Vec<u8>, Owner, Distrust)> {
        let fine = bios(412).to_bytes();
        let (locked, system) = (Folder::Locked, Owner::SystemOrAdmins);
        let text = String::from_utf8(fine.clone()).unwrap();
        vec![
            (Folder::Open, fine.clone(), system, Distrust::FolderOpen),
            (Folder::Unknown, fine.clone(), system, Distrust::FolderUnknown),
            (locked, fine.clone(), Owner::Other, Distrust::Owner),
            (locked, fine, Owner::Unknown, Distrust::OwnerUnknown),
            (locked, vec![b' '; MAX_BYTES + 1], system, Distrust::TooBig),
            (locked, Vec::new(), system, Distrust::Damaged),
            (locked, b"{ not json".to_vec(), system, Distrust::Damaged),
            (locked, text.replace("2026", "soon").into_bytes(), system, Distrust::Time),
            (locked, bios(411).to_bytes(), system, Distrust::OtherBoot),
            (locked, bios(413).to_bytes(), system, Distrust::Future),
            (locked, text.replace("2026", "2027").into_bytes(), system, Distrust::Future),
            (locked, text.replace("[4,4,", "[4,").into_bytes(), system, Distrust::Headers),
            (locked, text.replace("120", "999").into_bytes(), system, Distrust::Value),
        ]
    }

    #[test]
    fn a_lost_baseline_after_a_write_means_full_speed_never_a_guess() {
        let mark = mark_bytes(boot(412));
        for (folder, bytes, owner, why) in bad_baselines() {
            let verdict = judged(folder, Found::Bytes(&bytes), owner, Found::Bytes(&mark));
            assert_eq!(verdict.state, State::Lost(why), "{why}");
            assert_eq!(verdict.handback(), FULL_SPEED, "{why}");
        }
        for gone in [Found::Missing, Found::Unreadable] {
            assert_eq!(good(gone, Found::Bytes(&mark)).handback(), FULL_SPEED);
        }
    }

    #[test]
    fn a_bad_baseline_without_a_mark_is_not_used() {
        for (folder, bytes, owner, why) in bad_baselines() {
            let verdict = judged(folder, Found::Bytes(&bytes), owner, Found::Missing);
            assert_eq!(verdict.state, State::Untouched(why), "{why}");
            assert_eq!(verdict.handback(), None, "{why}");
        }
    }

    #[test]
    fn what_could_not_be_checked_is_neither_overwritten_nor_driven() {
        let (saved, mark) = (bios(412).to_bytes(), mark_bytes(boot(412)));
        let cases = [
            judged(Folder::Open, Found::Missing, Owner::SystemOrAdmins, Found::Missing),
            judged(Folder::Unknown, Found::Missing, Owner::SystemOrAdmins, Found::Bytes(&mark)),
            judged(Folder::Open, Found::Bytes(&saved), Owner::SystemOrAdmins, Found::Bytes(&mark)),
            judged(Folder::Locked, Found::Bytes(&saved), Owner::Unknown, Found::Bytes(&mark)),
            good(Found::Unreadable, Found::Bytes(&mark)),
            good(Found::Unreadable, Found::Missing),
        ];
        for verdict in cases {
            assert!(!verdict.may_drive, "{verdict:?}");
            assert!(!verdict.mark_first());
            assert_eq!(verdict.save_first(boot(412)), None);
        }
    }

    #[test]
    fn a_lost_baseline_is_saved_as_full_speed_once() {
        let mark = mark_bytes(boot(412));
        let first = good(Found::Missing, Found::Bytes(&mark));
        let full = first.save_first(boot(412)).unwrap();
        assert!(full.is_full_speed() && !first.mark_first());
        // A restart in the same boot, with that file there, still knows the BIOS values are gone.
        let bytes = full.to_bytes();
        for mark in [Found::Bytes(&mark), Found::Missing] {
            let next = good(Found::Bytes(&bytes), mark);
            assert_eq!(next.state, State::Lost(Distrust::FullSpeed));
            assert_eq!(next.handback(), FULL_SPEED);
            assert_eq!(next.save_first(boot(412)), None);
        }
    }

    #[test]
    fn a_mark_that_cant_be_believed_counts_as_present() {
        let later = mark_bytes(boot(413));
        let huge = vec![b' '; MAX_BYTES + 1];
        let ahead = mark_bytes(BootIdentity { id: Some(412), started_at: UnixMillis(NOW.0 + 600_000) });
        for (mark, why) in [
            (Found::Unreadable, Distrust::Unreadable),
            (Found::Bytes(b""), Distrust::Damaged),
            (Found::Bytes(b"null"), Distrust::Damaged),
            (Found::Bytes(b"{}"), Distrust::Damaged),
            (Found::Bytes(&huge), Distrust::TooBig),
            (Found::Bytes(br#"{"BootId":412,"BootStartedAt":""}"#), Distrust::Time),
            (Found::Bytes(&later), Distrust::Future),
            (Found::Bytes(&ahead), Distrust::Future),
        ] {
            let verdict = good(Found::Missing, mark);
            assert_eq!(verdict.state, State::Lost(Distrust::Missing), "{why}");
            assert_eq!(verdict.mark_doubt, Some(why));
            // Writing a good one over it means the next boot starts clean.
            assert!(verdict.mark_first());
        }
    }

    #[test]
    fn without_boot_ids_the_time_decides_for_both_files() {
        let none = |after| BootIdentity { id: None, started_at: UnixMillis(START + after) };
        let (saved, mark) = (Baseline::new(none(0), bios(412).regs()).unwrap().to_bytes(), mark_bytes(none(0)));
        let files = Files {
            folder: Folder::Locked,
            baseline: Found::Bytes(&saved),
            baseline_owner: Owner::SystemOrAdmins,
            mark: Found::Bytes(&mark),
        };
        assert!(matches!(judge(board(), files, none(60_000), NOW).state, State::Saved(_)));
        assert_eq!(judge(board(), files, none(600_000), NOW).state, State::Untouched(Distrust::OtherBoot));
    }

    #[test]
    fn a_handback_is_checked_by_mode_and_in_manual_by_duty_too() {
        let want = bios(412).regs();
        assert_eq!(unconfirmed(&want, &want), Vec::<usize>::new());

        let mut read = want;
        read[0].duty = 7; // A BIOS curve moves the duty itself.
        read[6].duty = 76; // The pump is manual.
        assert_eq!(unconfirmed(&want, &read), [7]);
        read[1].mode = 0;
        assert_eq!(unconfirmed(&want, &read), [2, 7]);

        let slow = [HeaderRegs { mode: 0, duty: 0x33 }; HEADERS];
        assert_eq!(unconfirmed(&[file::FULL; HEADERS], &slow), [1, 2, 3, 4, 5, 6, 7]);
    }

    fn folders() -> impl Strategy<Value = Folder> {
        prop_oneof![Just(Folder::Locked), Just(Folder::Open), Just(Folder::Unknown)]
    }

    fn owners() -> impl Strategy<Value = Owner> {
        prop_oneof![Just(Owner::SystemOrAdmins), Just(Owner::Other), Just(Owner::Unknown)]
    }

    proptest! {
        #[test]
        fn random_bytes_are_never_trusted(
            baseline in prop::collection::vec(any::<u8>(), 0..600),
            mark in prop::collection::vec(any::<u8>(), 0..600),
            folder in folders(),
            owner in owners(),
        ) {
            let verdict = judged(folder, Found::Bytes(&baseline), owner, Found::Bytes(&mark));
            prop_assert!(matches!(verdict.state, State::Lost(_)));
            prop_assert!(verdict.mark_doubt.is_some());
            prop_assert_eq!(verdict.handback(), FULL_SPEED);
        }

        /// A good file with a few bytes changed: whatever is still trusted must be of this boot and safe to write.
        #[test]
        fn a_damaged_file_never_gives_an_unsafe_handback(
            changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4),
            cut in any::<prop::sample::Index>(),
            truncate: bool,
        ) {
            let mut bytes = bios(412).to_bytes();
            for (at, byte) in changes {
                let at = at.index(bytes.len());
                bytes[at] = byte;
            }
            if truncate {
                let keep = cut.index(bytes.len());
                bytes.truncate(keep);
            }
            let verdict = good(Found::Bytes(&bytes), Found::Missing);
            if let State::Saved(baseline) = verdict.state {
                prop_assert_eq!(Baseline::new(baseline.boot(), baseline.regs()), Ok(baseline));
                prop_assert_eq!(baseline.boot().id, Some(412));
            }
        }

        #[test]
        fn any_values_are_refused_or_read_back_the_same(modes: [u8; 7], duties: [u8; 7]) {
            let regs = std::array::from_fn(|i| HeaderRegs { mode: modes[i], duty: duties[i] });
            if let Ok(baseline) = Baseline::new(boot(412), regs) {
                let bytes = baseline.to_bytes();
                let verdict = good(Found::Bytes(&bytes), Found::Missing);
                prop_assert_eq!(verdict.handback(), Some(regs));
                prop_assert_ne!(regs[6], HeaderRegs { mode: 0, duty: 0 });
            }
        }
    }
}
