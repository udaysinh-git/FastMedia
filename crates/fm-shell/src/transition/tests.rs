//! The rows of the interruption table in 03 section 8, on steps that nobody waits for.

use std::time::{Duration, Instant};

use fm_core::SetId;

use super::*;

const CELL: Rect = Rect::new(200.0, 400.0, 160.0, 107.0);
const VIEWER: Rect = Rect::new(24.0, 32.0, 1152.0, 768.0);
const FRAME: f32 = 1.0 / 120.0;

fn item(slot: u32) -> ItemId {
    ItemId {
        set: SetId(1),
        slot,
    }
}

fn piece(id: u64) -> Piece<()> {
    Piece {
        id,
        frame: (),
        orient: Orientation::Normal,
    }
}

fn step(mode: MotionMode) -> Step {
    Step { dt: FRAME, mode }
}

fn ends() -> Ends<()> {
    Ends {
        viewer: Some(VIEWER),
        cell: Some(CELL),
        thumb: Thumb::Ready(piece(1)),
        height: 800.0,
    }
}

/// An opening flight after some frames. The thumbnail is 1 and the full picture is 2.
fn opening(frames: usize) -> Flights<()> {
    let mut flights = Flights::default();
    flights.start(item(1), Phase::Opening, CELL, piece(1), MotionMode::On);
    for _ in 0..frames {
        assert!(flights.step(step(MotionMode::On), &ends()));
    }
    flights
}

fn state(flights: &Flights<()>) -> ([f32; 4], [f32; 4]) {
    let rect = &flights.flight.as_ref().unwrap().rect;
    (rect.value, rect.velocity)
}

/// Runs to the end and returns the count of frames.
fn settle(flights: &mut Flights<()>, mode: MotionMode) -> usize {
    let frames = (0..200).take_while(|_| flights.step(step(mode), &ends()));
    let frames = frames.count();
    assert!(frames < 200, "it does not come to rest");
    frames
}

#[test]
fn an_opening_flight_lands_when_the_viewer_has_the_picture() {
    let mut flights = opening(3);
    assert_eq!(flights.hidden(), Some(item(1)));
    settle(&mut flights, MotionMode::On);
    assert_eq!(state(&flights).0, sides(VIEWER));
    assert!(!flights.land(2), "the thumbnail is still on screen");
    assert!(flights.offer(piece(2)));
    assert!(!flights.land(2), "the blend has not begun");
    // 80 ms at 120 Hz.
    assert_eq!(settle(&mut flights, MotionMode::On), 9);
    assert!(flights.land(2));
    assert!(!flights.is_active());
}

#[test]
fn esc_while_opening_turns_round_with_place_and_speed() {
    let mut flights = opening(6);
    assert!(flights.offer(piece(2)));
    let before = state(&flights);
    assert!(before.1[2] > 1000.0);
    flights.close(item(1));
    assert_eq!(state(&flights), before);
    assert!(flights.step(step(MotionMode::On), &ends()));
    assert!(state(&flights).0[2] > before.0[2], "it swings on");
    settle(&mut flights, MotionMode::On);
    assert!(!flights.is_active());
    assert_eq!(flights.hidden(), None);
}

#[test]
fn next_while_opening_ends_the_flight() {
    let mut flights = opening(3);
    assert!(flights.finish());
    assert!(!flights.is_active());
}

#[test]
fn other_commands_only_move_the_target() {
    let mut flights = opening(3);
    let before = state(&flights);
    let zoomed = Ends {
        viewer: Some(Rect::new(-500.0, -300.0, 2304.0, 1536.0)),
        ..ends()
    };
    assert!(flights.step(step(MotionMode::On), &zoomed));
    let after = state(&flights);
    let way = after.0[2] - before.0[2];
    assert!(way > 0.0 && way < 2.0 * after.1[2] * FRAME, "{way}");
}

#[test]
fn the_same_item_while_closing_goes_back_to_the_viewer() {
    let mut flights = opening(6);
    flights.close(item(1));
    for _ in 0..6 {
        assert!(flights.step(step(MotionMode::On), &ends()));
    }
    let before = state(&flights);
    flights.open(item(1), Some(CELL));
    assert_eq!(state(&flights), before);
    settle(&mut flights, MotionMode::On);
    assert_eq!(state(&flights).0, sides(VIEWER));
}

#[test]
fn another_item_while_closing_starts_a_new_flight() {
    let mut flights = opening(6);
    flights.close(item(1));
    flights.open(item(2), Some(CELL));
    assert!(flights.flight.is_none());
    let want = Want::Open {
        item: item(2),
        from: CELL,
    };
    assert_eq!(flights.take_want(), Some(want));
}

#[test]
fn a_press_takes_the_picture_where_it_is() {
    let mut flights = opening(6);
    let before = state(&flights).0;
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    flights.grab(item(1), [400.0, 420.0], at(0));
    assert!(!flights.step(step(MotionMode::On), &ends()));
    for (held, before) in state(&flights).0.into_iter().zip(before) {
        assert!((held - before).abs() < 0.01, "{held} is not {before}");
    }
    assert!(flights.drag([400.0, 430.0], at(10)));
    assert!(!flights.release(at(200), 800.0), "too short and too slow");
    settle(&mut flights, MotionMode::On);
    assert_eq!(state(&flights).0, sides(VIEWER));

    flights.grab(item(1), [400.0, 420.0], at(0));
    for frame in 1..=4 {
        assert!(flights.drag([400.0, 420.0 + 12.0 * frame as f32], at(8 * frame)));
    }
    flights.step(step(MotionMode::On), &ends());
    let held = state(&flights).0;
    assert!(flights.release(at(34), 800.0));
    flights.close(item(1));
    assert!(flights.step(step(MotionMode::On), &ends()));
    assert!(state(&flights).0[1] > held[1], "it is thrown");
    settle(&mut flights, MotionMode::On);
    assert!(!flights.is_active());
}

#[test]
fn without_a_cell_it_fades_in_place() {
    let mut flights = opening(8);
    flights.close(item(1));
    let gone = Ends {
        cell: None,
        ..ends()
    };
    assert!(flights.step(step(MotionMode::On), &gone));
    assert_eq!(flights.hidden(), None);
    let mut frames = 1;
    while flights.step(step(MotionMode::On), &gone) {
        frames += 1;
    }
    assert!(!flights.is_active());
    assert!(frames < 60, "{frames}");
}

#[test]
fn it_waits_in_the_cell_for_a_thumbnail() {
    let mut flights = opening(6);
    flights.close(item(1));
    let mut late = Ends {
        thumb: Thumb::Pending,
        ..ends()
    };
    flights.offer(piece(2));
    while flights.step(step(MotionMode::On), &late) {}
    assert_eq!(state(&flights).0, sides(CELL));
    late.thumb = Thumb::Ready(piece(1));
    assert!(flights.step(step(MotionMode::On), &late));
    while flights.step(step(MotionMode::On), &late) {}
    assert!(!flights.is_active());
}

#[test]
fn reduced_motion_only_fades() {
    let mode = MotionMode::Reduced;
    let mut flights = Flights::default();
    flights.start(item(1), Phase::Opening, CELL, piece(1), mode);
    assert!(flights.step(step(mode), &ends()));
    assert_eq!(state(&flights).0, sides(VIEWER));
    let flight = flights.flight.as_ref().unwrap();
    assert!(flight.fade.value() < 0.2);
    assert_eq!(settle(&mut flights, mode), 8);
    flights.close(item(1));
    assert!(flights.step(step(mode), &ends()));
    assert_eq!(state(&flights).0, sides(VIEWER));
    settle(&mut flights, mode);
    assert!(!flights.is_active());
}

#[test]
fn a_blend_turns_round_without_a_pop() {
    let mut flights = opening(1);
    flights.offer(piece(2));
    for _ in 0..4 {
        assert!(flights.step(step(MotionMode::On), &ends()));
    }
    let shown = |flights: &Flights<()>| {
        let flight = flights.flight.as_ref().unwrap();
        let next = flight.next.as_ref();
        (
            flight.piece.id,
            next.map(|(next, blend)| (next.id, blend.value())),
        )
    };
    let before = shown(&flights);
    assert!(flights.offer(piece(1)));
    assert_eq!(shown(&flights), before);
    for _ in 0..12 {
        flights.step(step(MotionMode::On), &ends());
    }
    assert_eq!(shown(&flights), (1, None));
}
