//! What the two files allow: rules 3, 4, 6 and 7, and the comparison of rule 5.
//!
//! The one mistake to avoid is reading our own speeds off the chip and saving them as the BIOS ones. So the chip is only
//! read when nothing at all suggests we wrote this boot, and only [`Verdict::capture`] makes a baseline from it.

use crate::VerifiedBoard;
use crate::boot::{BootIdentity, UnixMillis, When, place};
use crate::file::{self, Baseline, Distrust, HEADERS, HeaderRegs, is_manual, mark_bytes};

/// Who may write to the `fans` folder, as it was found. Locking an open folder before asking would hide that someone could
/// have removed the mark. A folder that isn't there is created locked, then asked about.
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
    /// We wrote fans this boot, or may have, and there are no BIOS values to trust. Every header goes to 100%, and the
    /// user is asked to restart.
    Lost(Distrust),
    /// No sign that anything of ours is on the chip, and why there is no baseline.
    Untouched(Distrust),
}

/// Not `Clone`: [`Verdict::capture`] uses it up, so one judgement reads the chip once at most.
#[derive(Debug, PartialEq, Eq)]
pub struct Verdict {
    state: State,
    no_drive: Option<Distrust>,
    mark_doubt: Option<Distrust>,
    boot: BootIdentity,
    marked: bool,
}

impl Verdict {
    pub fn state(&self) -> State {
        self.state
    }

    /// Why no fan may be driven and nothing saved. `None`: driving is allowed. [`Verdict::handback`] counts either way.
    pub fn no_drive(&self) -> Option<Distrust> {
        self.no_drive
    }

    /// Why the mark can't be believed. It then counts as present.
    pub fn mark_doubt(&self) -> Option<Distrust> {
        self.mark_doubt
    }

    /// What to write to each header to let go of the fans. `None`: write nothing, the BIOS has them.
    pub fn handback(&self) -> Option<[HeaderRegs; HEADERS]> {
        match self.state {
            State::Saved(baseline) => Some(baseline.regs()),
            State::Lost(_) => Some([file::FULL; HEADERS]),
            State::Untouched(_) => None,
        }
    }

    /// Takes the values just read off the chip as the BIOS ones. Gives the baseline and the bytes of the mark: save the
    /// baseline, then the mark, and only then write a fan.
    pub fn capture(self, regs: [HeaderRegs; HEADERS]) -> Result<(Baseline, Vec<u8>), Distrust> {
        if let Some(why) = self.no_drive {
            return Err(why);
        }
        if !matches!(self.state, State::Untouched(_)) {
            return Err(Distrust::ChipNotBios);
        }
        Ok((Baseline::new(self.boot, regs)?, mark_bytes(self.boot)))
    }

    /// The baseline to save before the first fan write, when the saved one was lost.
    pub fn save_first(&self) -> Option<Baseline> {
        let lost = matches!(self.state, State::Lost(why) if why != Distrust::FullSpeed);
        (lost && self.no_drive.is_none()).then(|| Baseline::full_speed(self.boot))
    }

    /// The mark to write before the first fan write, after any baseline, when a baseline or a loss is already known.
    /// When untouched, [`Verdict::capture`] gives it.
    pub fn mark_first(&self) -> Option<Vec<u8>> {
        let due = !matches!(self.state, State::Untouched(_)) && !self.marked;
        (due && self.no_drive.is_none()).then(|| mark_bytes(self.boot))
    }
}

/// Judges both files. A file can't say which board it is from, so this asks for the running board to be verified; a board
/// can only be changed with the PC off.
pub fn judge(_board: VerifiedBoard, files: Files, boot: BootIdentity, now: UnixMillis) -> Verdict {
    let mark = match files.mark {
        Found::Missing => Ok(false),
        Found::Unreadable => Err(Distrust::Unreadable),
        Found::Bytes(bytes) => file::read_mark(bytes).and_then(|saved| match place(saved, boot, now) {
            When::ThisBoot => Ok(true),
            When::OtherBoot => Ok(false),
            When::CantTell => Err(Distrust::CantTell),
            When::Future => Err(Distrust::Future),
        }),
    };
    let state = match trusted(&files, boot, now) {
        Ok(baseline) if baseline.is_full_speed() => State::Lost(Distrust::FullSpeed),
        Ok(baseline) => State::Saved(baseline),
        // Only no file, or one surely from an earlier boot, says nothing about this one. Any other baseline we can't use
        // may be ours from this boot, with its mark gone.
        Err(why @ (Distrust::Missing | Distrust::OtherBoot)) if mark == Ok(false) => State::Untouched(why),
        Err(why) => State::Lost(why),
    };
    let no_drive = if boot.id.is_none() {
        Some(Distrust::NoBootId)
    } else {
        match (files.folder, files.baseline, files.baseline_owner) {
            (Folder::Open, ..) => Some(Distrust::FolderOpen),
            (Folder::Unknown, ..) => Some(Distrust::FolderUnknown),
            (_, Found::Unreadable, _) => Some(Distrust::Unreadable),
            (_, Found::Bytes(_), Owner::Unknown) => Some(Distrust::OwnerUnknown),
            _ => None,
        }
    };
    Verdict { state, no_drive, mark_doubt: mark.err(), boot, marked: mark == Ok(true) }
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
        When::CantTell => Err(Distrust::CantTell),
        When::Future => Err(Distrust::Future),
    }
}

/// Rule 5: the headers (1 to 7) that don't read as handed back. The mode must match. In manual mode the duty must too, or a
/// fan left slow would pass. In the other modes the chip moves the duty itself. Manual is [`is_manual`], not only mode 0.
pub fn unconfirmed(expected: &[HeaderRegs; HEADERS], read: &[HeaderRegs; HEADERS]) -> Vec<usize> {
    (1..)
        .zip(expected.iter().zip(read))
        .filter(|(_, (want, got))| got.mode != want.mode || (is_manual(want.mode) && got.duty != want.duty))
        .map(|(header, _)| header)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChipId, MAX_BYTES, verify};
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
    fn bios_regs() -> [HeaderRegs; HEADERS] {
        let mut regs = [HeaderRegs { mode: 4, duty: 120 }; HEADERS];
        regs[6] = file::FULL;
        regs
    }

    fn bios(id: i64) -> Baseline {
        Baseline::new(boot(id), bios_regs()).unwrap()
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
        assert_eq!(verdict.state(), State::Saved(bios(412)));
        assert_eq!(verdict.handback(), Some(bios_regs()));
        assert_eq!((verdict.no_drive(), verdict.mark_doubt()), (None, None));
        assert_eq!((verdict.save_first(), verdict.mark_first()), (None, None));
        assert_eq!(verdict.capture(bios_regs()), Err(Distrust::ChipNotBios));
    }

    #[test]
    fn a_baseline_without_a_mark_is_still_handed_back_and_marked_before_a_write() {
        let (saved, old) = (bios(412).to_bytes(), mark_bytes(boot(411)));
        for mark in [Found::Missing, Found::Bytes(&old)] {
            let verdict = good(Found::Bytes(&saved), mark);
            assert_eq!(verdict.handback(), Some(bios_regs()));
            assert_eq!(verdict.mark_first(), Some(mark_bytes(boot(412))));
        }
    }

    #[test]
    fn the_chip_is_read_only_when_nothing_points_at_this_boot() {
        let (old_saved, old_mark) = (bios(411).to_bytes(), mark_bytes(boot(411)));
        for (baseline, why) in [(Found::Missing, Distrust::Missing), (Found::Bytes(&old_saved), Distrust::OtherBoot)] {
            for mark in [Found::Missing, Found::Bytes(&old_mark)] {
                let verdict = good(baseline, mark);
                assert_eq!(verdict.state(), State::Untouched(why));
                assert_eq!(verdict.handback(), None);
                assert_eq!((verdict.save_first(), verdict.mark_first()), (None, None));
                assert_eq!(verdict.capture(bios_regs()), Ok((bios(412), mark_bytes(boot(412)))));
            }
        }
    }

    #[test]
    fn a_reading_that_cant_be_right_is_not_captured() {
        let mut regs = bios_regs();
        regs[6] = HeaderRegs { mode: 0, duty: 0 };
        assert_eq!(good(Found::Missing, Found::Missing).capture(regs), Err(Distrust::Pump));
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
            (locked, bios(413).to_bytes(), system, Distrust::Future),
            (locked, text.replace("2026", "2027").into_bytes(), system, Distrust::Future),
            (locked, text.replace("412", "null").replace("2026", "2025").into_bytes(), system, Distrust::CantTell),
            (locked, text.replace("[4,4,", "[4,").into_bytes(), system, Distrust::Headers),
            (locked, text.replace("120", "999").into_bytes(), system, Distrust::Value),
        ]
    }

    #[test]
    fn an_unusable_baseline_means_full_speed_with_or_without_a_mark() {
        let (mine, old) = (mark_bytes(boot(412)), mark_bytes(boot(411)));
        for (folder, bytes, owner, why) in bad_baselines() {
            for mark in [Found::Bytes(&mine), Found::Bytes(&old), Found::Missing] {
                let verdict = judged(folder, Found::Bytes(&bytes), owner, mark);
                assert_eq!(verdict.state(), State::Lost(why), "{why}");
                assert_eq!(verdict.handback(), FULL_SPEED, "{why}");
                assert!(verdict.capture(bios_regs()).is_err(), "{why}");
            }
        }
        assert_eq!(good(Found::Unreadable, Found::Missing).handback(), FULL_SPEED);
        assert_eq!(good(Found::Missing, Found::Bytes(&mine)).handback(), FULL_SPEED);
    }

    #[test]
    fn what_could_not_be_checked_is_neither_saved_nor_driven() {
        let (saved, mark) = (bios(412).to_bytes(), mark_bytes(boot(412)));
        let system = Owner::SystemOrAdmins;
        let cases = [
            (judged(Folder::Open, Found::Missing, system, Found::Missing), Distrust::FolderOpen),
            (judged(Folder::Unknown, Found::Missing, system, Found::Bytes(&mark)), Distrust::FolderUnknown),
            (judged(Folder::Open, Found::Bytes(&saved), system, Found::Bytes(&mark)), Distrust::FolderOpen),
            (judged(Folder::Locked, Found::Bytes(&saved), Owner::Unknown, Found::Missing), Distrust::OwnerUnknown),
            (good(Found::Unreadable, Found::Bytes(&mark)), Distrust::Unreadable),
            (good(Found::Unreadable, Found::Missing), Distrust::Unreadable),
        ];
        for (verdict, why) in cases {
            assert_eq!(verdict.no_drive(), Some(why), "{why}");
            assert_eq!((verdict.save_first(), verdict.mark_first()), (None, None), "{why}");
            assert_eq!(verdict.capture(bios_regs()), Err(why));
        }
    }

    #[test]
    fn without_a_boot_counter_nothing_is_driven_or_saved() {
        let running = BootIdentity { id: None, ..boot(412) };
        let (saved, old) = (bios(412).to_bytes(), bios(411).to_bytes());
        let (mine, older) = (mark_bytes(boot(412)), mark_bytes(boot(411)));
        for baseline in [Found::Missing, Found::Unreadable, Found::Bytes(&saved), Found::Bytes(&old)] {
            for mark in [Found::Missing, Found::Unreadable, Found::Bytes(&mine), Found::Bytes(&older)] {
                let files = Files { folder: Folder::Locked, baseline, baseline_owner: Owner::SystemOrAdmins, mark };
                let verdict = judge(board(), files, running, NOW);
                assert_eq!(verdict.no_drive(), Some(Distrust::NoBootId), "{files:?}");
                assert_eq!((verdict.save_first(), verdict.mark_first()), (None, None), "{files:?}");
                assert_eq!(verdict.capture(bios_regs()), Err(Distrust::NoBootId), "{files:?}");
            }
        }
    }

    /// We wrote, then the clock was moved: the running boot's start and "now" both move with it. The files must never
    /// look like another boot's.
    #[test]
    fn moving_the_clock_or_losing_the_counter_never_makes_the_chip_look_untouched() {
        const HOUR: i64 = 3_600_000;
        let moves = [-30 * 24 * HOUR, -2 * HOUR, -HOUR, -120_000, -119_999, 0, 119_999, 120_000, HOUR, 30 * 24 * HOUR];
        for (saved_id, running_id) in [(Some(412), Some(412)), (None, Some(412)), (Some(412), None), (None, None)] {
            let at_save = BootIdentity { id: saved_id, started_at: UnixMillis(START) };
            let saved = Baseline::new(at_save, bios_regs()).unwrap().to_bytes();
            let mark = mark_bytes(at_save);
            for moved in moves {
                let running = BootIdentity { id: running_id, started_at: UnixMillis(START + moved) };
                let now = UnixMillis(NOW.0 + moved);
                // With both counters, only a clock set back past the save is odd. Without, the times must still match.
                let why = if saved_id.is_some() && running_id.is_some() {
                    (moved < -HOUR - 120_000).then_some(Distrust::Future)
                } else {
                    (moved.abs() >= 120_000).then_some(Distrust::CantTell)
                };
                for (baseline, mark) in [
                    (Found::Bytes(&saved), Found::Bytes(&mark)),
                    (Found::Bytes(&saved), Found::Missing),
                    (Found::Missing, Found::Bytes(&mark)),
                ] {
                    let files = Files { folder: Folder::Locked, baseline, baseline_owner: Owner::SystemOrAdmins, mark };
                    let verdict = judge(board(), files, running, now);
                    let case = format!("{saved_id:?} {running_id:?} {moved} {files:?}");
                    let expected = match (baseline, why) {
                        (Found::Missing, _) => State::Lost(Distrust::Missing),
                        (_, Some(why)) => State::Lost(why),
                        (_, None) => State::Saved(Baseline::new(at_save, bios_regs()).unwrap()),
                    };
                    assert_eq!(verdict.state(), expected, "{case}");
                    let regs = if matches!(expected, State::Saved(_)) { Some(bios_regs()) } else { FULL_SPEED };
                    assert_eq!(verdict.handback(), regs, "{case}");
                    assert_eq!(verdict.no_drive(), running_id.is_none().then_some(Distrust::NoBootId), "{case}");
                    assert!(verdict.capture(bios_regs()).is_err(), "{case}");
                }
            }
        }
    }

    #[test]
    fn a_mark_that_cant_tell_counts_as_present() {
        let old_without_id = BootIdentity { id: None, started_at: UnixMillis(START - 86_400_000) };
        let mark = mark_bytes(old_without_id);
        let verdict = good(Found::Missing, Found::Bytes(&mark));
        assert_eq!(verdict.state(), State::Lost(Distrust::Missing));
        assert_eq!(verdict.mark_doubt(), Some(Distrust::CantTell));
        // A trusted baseline of this boot is still used beside it.
        let saved = bios(412).to_bytes();
        assert_eq!(good(Found::Bytes(&saved), Found::Bytes(&mark)).state(), State::Saved(bios(412)));
    }

    #[test]
    fn a_lost_baseline_is_saved_as_full_speed_once() {
        let mark = mark_bytes(boot(412));
        let first = good(Found::Missing, Found::Bytes(&mark));
        let full = first.save_first().unwrap();
        assert!(full.is_full_speed() && full.boot() == boot(412));
        assert_eq!(first.mark_first(), None);
        // A restart in the same boot, with that file there, still knows the BIOS values are gone.
        let bytes = full.to_bytes();
        for mark in [Found::Bytes(&mark), Found::Missing] {
            let next = good(Found::Bytes(&bytes), mark);
            assert_eq!(next.state(), State::Lost(Distrust::FullSpeed));
            assert_eq!(next.handback(), FULL_SPEED);
            assert_eq!(next.save_first(), None);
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
            assert_eq!(verdict.state(), State::Lost(Distrust::Missing), "{why}");
            assert_eq!(verdict.mark_doubt(), Some(why));
            // Writing a good one over it means the next boot starts clean.
            assert!(verdict.mark_first().is_some());
        }
    }

    #[test]
    fn a_handback_is_checked_by_mode_and_in_manual_by_duty_too() {
        let mut want = bios_regs();
        for header in &mut want[..6] {
            header.mode = 0x40;
        }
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

    #[test]
    fn the_low_bits_of_a_mode_dont_make_it_automatic() {
        let all = |mode, duty| [HeaderRegs { mode, duty }; HEADERS];
        for mode in [0x01, 0x04, 0x0F, 0x80] {
            assert_eq!(unconfirmed(&all(mode, 120), &all(mode, 30)), [1, 2, 3, 4, 5, 6, 7], "{mode}");
        }
        for mode in [0x10, 0x40, 0x44] {
            assert_eq!(unconfirmed(&all(mode, 120), &all(mode, 30)), Vec::<usize>::new(), "{mode}");
        }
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
            with_mark: bool,
        ) {
            let mark = if with_mark { Found::Bytes(&mark) } else { Found::Missing };
            let verdict = judged(folder, Found::Bytes(&baseline), owner, mark);
            prop_assert!(matches!(verdict.state(), State::Lost(_)));
            prop_assert_eq!(verdict.mark_doubt().is_some(), with_mark);
            prop_assert_eq!(verdict.handback(), FULL_SPEED);
        }

        /// A good file with a few bytes changed: whatever is still trusted must be of this boot and safe to write, and the
        /// chip is only read if the file still says, readably, that it is from an earlier boot.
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
            match good(Found::Bytes(&bytes), Found::Missing).state() {
                State::Saved(baseline) => {
                    prop_assert_eq!(Baseline::new(baseline.boot(), baseline.regs()), Ok(baseline));
                    prop_assert_eq!(baseline.boot().id, Some(412));
                }
                State::Untouched(why) => prop_assert_eq!(why, Distrust::OtherBoot),
                State::Lost(_) => {}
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
