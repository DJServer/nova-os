use nova_abi::{
    desktop::Rect,
    surface::{Event, Extent},
    terminal::Input,
    widgets::{ButtonState, Pointer, TextField},
};

// Two enabled controls with a disabled control occupying the middle cell.
fn hit(x: usize, _: usize) -> Option<char> {
    match x {
        0..=9 => Some('a'),
        20..=29 => Some('b'),
        _ => None,
    }
}

#[test]
fn a_button_activates_only_when_its_own_press_is_released_on_it() {
    let mut pointer = Pointer::default();
    assert!(pointer.event(Event::Hover { x: 5, y: 0 }, hit).changed);
    assert_eq!(pointer.button_state('a', true), ButtonState::Hovered);
    pointer.event(Event::Press { x: 5, y: 0 }, hit);
    assert_eq!(pointer.button_state('a', true), ButtonState::Pressed);
    assert!(!pointer.event(Event::Leave, hit).changed);
    assert_eq!(pointer.button_state('a', true), ButtonState::Pressed);
    pointer.event(Event::Move { x: 25, y: 0 }, hit);
    assert_eq!(pointer.button_state('a', true), ButtonState::Idle);
    assert_eq!(
        pointer.event(Event::Release { x: 25, y: 0 }, hit).activated,
        None
    );

    pointer.event(Event::Press { x: 15, y: 0 }, hit);
    assert_eq!(pointer.button_state('d', false), ButtonState::Disabled);
    assert_eq!(
        pointer.event(Event::Release { x: 15, y: 0 }, hit).activated,
        None
    );
    pointer.event(Event::Press { x: 25, y: 0 }, hit);
    assert_eq!(
        pointer.event(Event::Release { x: 25, y: 0 }, hit).activated,
        Some('b')
    );
}

#[test]
fn changing_focus_or_layout_cancels_the_armed_control() {
    let mut pointer = Pointer::default();
    for reset in [
        Event::Focus(false),
        Event::Resize(Extent::new(8, 8).unwrap()),
    ] {
        pointer.event(Event::Press { x: 5, y: 0 }, hit);
        assert!(pointer.event(reset, hit).changed);
        assert_eq!(pointer.button_state('a', true), ButtonState::Idle);
        assert_eq!(
            pointer.event(Event::Release { x: 5, y: 0 }, hit).activated,
            None
        );
    }
    assert!(pointer.event(Event::Leave, hit).changed);
    assert_eq!(pointer.button_state('a', true), ButtonState::Idle);
}

#[test]
fn a_narrow_text_field_maps_clicks_through_its_scrolled_view() {
    let mut input = Input::default();
    for byte in b"abcdefgh" {
        assert!(input.key(*byte));
    }
    let bounds = Rect::new(10, 5, 34, 13);
    let field = TextField::new(bounds, &input);
    assert_eq!(field.position(10), 4);
    assert_eq!(field.position(15), 5);
    assert_eq!(field.position(43), 8);
    let insertion = field.position(18);
    assert!(input.place_caret(insertion));
    assert!(input.key(b'!'));
    assert_eq!(input.text(), b"abcde!fgh");
    assert_eq!(
        TextField::new(Rect::new(10, 5, 4, 13), &input).position(12),
        input.caret()
    );
    assert!(input.place_caret(usize::MAX));
    assert_eq!(input.caret(), input.text().len());
}
