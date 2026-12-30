use super::*;

#[test]
fn a_colour_ends_a_white_tone_and_the_rest_stays() {
    let warm = LightState { on: Some(true), kelvin: Kelvin::try_from(2700).ok(), ..LightState::default() };
    let red = LightState { color: Some(Rgb { r: 255, g: 0, b: 0 }), ..LightState::default() };
    let after = changed(&warm, &red);
    assert_eq!((after.on, after.color, after.kelvin), (Some(true), red.color, None));
}
