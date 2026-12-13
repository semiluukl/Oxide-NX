//! Native controller input; retain Oxide's game and menu handling.
use super::*;
use horizon_nx::pad::{self, button as nx};

#[derive(Default)]
pub(super) struct Source {
    pad: Option<pad::Pad>,
    connected: bool,
}
impl Source {
    pub fn poll(&mut self, state: &mut State) -> bool {
        let snapshot = self.pad.get_or_insert_with(pad::Pad::new).update();
        let disconnected = self.connected && !snapshot.connected;
        self.connected = snapshot.connected;
        if !snapshot.connected {
            *state = State::default();
            return disconnected;
        }
        state.left = snapshot.sticks[0];
        state.right = snapshot.sticks[1];
        // Use the physical Nintendo labels rather than Xbox button positions.
        for (physical, logical) in [
            (nx::A, A), (nx::B, B), (nx::X, X), (nx::Y, Y),
            (nx::L, LB), (nx::R, RB), (nx::ZL, LT), (nx::ZR, RT),
            (nx::MINUS, BACK), (nx::PLUS, START),
            (nx::STICK_L, LEFT_STICK), (nx::STICK_R, RIGHT_STICK),
            (nx::UP, UP), (nx::DOWN, DOWN), (nx::LEFT, LEFT), (nx::RIGHT, RIGHT),
        ] {
            state.set(logical, snapshot.buttons & physical != 0);
        }
        false
    }
}
