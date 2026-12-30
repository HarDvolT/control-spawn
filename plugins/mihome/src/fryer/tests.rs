use super::*;
use crate::pretend::{FRYER, LAMP, MS, Mood, Pretend, Room, id, token};
use crate::{Status, WhyOffline};

fn room(moods: &[Mood]) -> Room<Fryer> {
    let mut theirs = Pretend::new(FRYER, moods);
    theirs.values = vec![(2, 1, json!(4)), (2, 2, json!(0)), (2, 4, json!(180)), (2, 5, json!(12)), (2, 14, json!(2))];
    Room::new(Fryer::new(id(123), token()), theirs)
}

fn shown(room: &Room<Fryer>) -> &FryerState {
    room.events.iter().rev().find_map(|(_, e)| if let Event::Shows(s) = e { Some(s) } else { None }).unwrap()
}

#[test]
fn it_reads_what_the_fryer_is_doing() {
    let mut room = room(&[]);
    room.run_until(MS(4000));
    let state = shown(&room);
    assert_eq!((state.phase, state.target_temperature, state.minutes_left), (Phase::Cooking, Some(180.0), Some(12.0)));
    assert!(state.turn_food);
    assert_eq!((state.values.len(), state.values[0].label()), (18, Some("cooking")));
}

/// The safety rule: whatever happens, only questions go out.
#[test]
fn nothing_but_questions_is_ever_sent() {
    let mut room =
        room(&[Mood::Fine, Mood::SaysNo, Mood::Silent, Mood::Late(3000), Mood::Unreadable, Mood::SaysNo, Mood::SaysNo]);
    for _ in 0..200 {
        room.run_for(MS(1700));
        room.ours.read_now();
    }
    assert!(room.theirs.asked.len() > 50);
    assert!(room.theirs.methods().iter().all(|m| ["miIO.info", "get_properties"].contains(m)));
    assert!(room.most_in_a_minute() <= 60);
}

#[test]
fn everything_is_read_every_sixth_time_and_the_live_values_in_between() {
    let mut room = room(&[]);
    room.run_until(MS(36_000));
    let sizes: Vec<_> = room.theirs.asked[1..].iter().map(|(_, ask, _)| ask["params"].as_array().unwrap().len()).collect();
    assert_eq!(sizes, [10, 8, 7, 7, 7, 7, 7, 10, 8]);
}

#[test]
fn a_value_it_leaves_out_is_unknown_and_not_the_old_one() {
    let mut room = room(&[]);
    room.run_until(MS(4000));
    room.theirs.missing = vec![(2, 5)];
    room.run_for(MS(6000));
    assert_eq!((shown(&room).minutes_left, shown(&room).phase), (None, Phase::Cooking));
}

#[test]
fn a_no_keeps_it_online_and_only_silence_is_offline() {
    let mut room = room(&[Mood::Fine, Mood::SaysNo, Mood::SaysNo, Mood::OldAnswerOnly]);
    room.run_until(MS(60_000));
    assert_eq!((room.statuses(), room.refused()), (vec![Status::Online], vec!["get_properties"]));
    room.theirs.plugged_in = false;
    room.run_for(MS(60_000));
    assert_eq!(room.statuses(), [Status::Online, Status::Offline(WhyOffline::Silent)]);
    room.theirs.plugged_in = true;
    room.run_for(MS(35_000));
    assert_eq!(room.statuses().last(), Some(&Status::Online));
}

#[test]
fn an_unknown_model_is_left_alone() {
    for model in ["careli.fryer.maf10a.unknown", LAMP] {
        let mut room = Room::new(Fryer::new(id(123), token()), Pretend::new(model, &[]));
        room.run_until(MS(60_000));
        assert_eq!(room.theirs.methods(), ["miIO.info"]);
        assert_eq!(room.events.last().unwrap().1, Event::NotSupported { model: model.into() });
    }
}

#[test]
fn the_numbers_mean_the_same_as_in_the_c_sharp_app() {
    use Phase::*;
    let phases = [
        Idle, Idle, Paused, Scheduled, Cooking, Preheating, Done, Done, Paused, Paused, Cooking, Paused, Done, Cooking, Cooking,
        Unknown,
    ];
    let state = |values: Values| FryerState::from(tables::MAF10A, &values);
    for (number, phase) in phases.into_iter().enumerate() {
        assert_eq!(state([((2, 1), json!(number))].into()).phase, phase, "{number}");
    }
    assert_eq!(state([((2, 1), json!(4)), ((2, 2), json!(1))].into()).phase, Fault);
    assert_eq!(state(Values::new()).phase, Unknown);
}
