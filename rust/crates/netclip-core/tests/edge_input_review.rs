use netclip_core::geometry::{Alignment, Direction, ScreenLayout, SharedBand};
use netclip_core::input::{ControlAction, ControlMachine, ControlState, InputEvent};

fn layout(direction: Direction) -> ScreenLayout {
    ScreenLayout {
        local: [-1920, 0, 1920, 1080].into(),
        peer: [0, 0, 2560, 1440].into(),
        direction,
        local_band: SharedBand::default(),
        peer_band: SharedBand::default(),
        inset: 8,
    }
}

#[test]
fn top_and_bottom_entry_are_on_facing_edges() {
    let lower = layout(Direction::Up);
    let upper = ScreenLayout {
        local: lower.peer,
        peer: lower.local,
        direction: Direction::Down,
        ..lower
    };
    let (lo, hi) = lower.shared_spans(Alignment::Center).unwrap();
    assert!(lo.0 >= 0. && hi.1 <= 1.);
    let (_, y) = ScreenLayout::entry(lower.peer, Direction::Down, hi, 0.5, 8);
    assert_eq!(y, 1431);
    let (_, y) = ScreenLayout::entry(upper.local, upper.direction, SharedBand::default(), 0.5, 8);
    assert_eq!(y, 1431);
    let (_, y) = ScreenLayout::entry(lower.local, Direction::Up, lo, 0.5, 8);
    assert_eq!(y, 8);
}

#[test]
fn drag_does_not_enter_and_pause_releases() {
    let mut machine = ControlMachine::new(layout(Direction::Up));
    machine.process(InputEvent::Button { button: 0, down: true }, 0);
    let move_up = InputEvent::Move { x: -960, y: 0, dx: 0, dy: -4 };
    assert!(machine.process(move_up, 0).is_empty());
    machine.process(InputEvent::Button { button: 0, down: false }, 1);
    assert!(matches!(machine.process(move_up, 2).as_slice(), [ControlAction::Enter { .. }]));
    assert_eq!(machine.state, ControlState::Remote);
    let actions = machine.pause();
    assert!(actions.contains(&ControlAction::ReleaseAll));
    assert!(actions.contains(&ControlAction::Leave));
    assert_eq!(machine.state, ControlState::Paused);
}

#[test]
fn disconnect_clears_remote_state() {
    let mut machine = ControlMachine::new(layout(Direction::Up));
    let event = InputEvent::Move { x: -960, y: 0, dx: 0, dy: -4 };
    machine.process(event, 0);
    assert_eq!(machine.state, ControlState::Remote);
    assert!(machine.disconnect().contains(&ControlAction::ReleaseAll));
    assert_eq!(machine.state, ControlState::Local);
}
