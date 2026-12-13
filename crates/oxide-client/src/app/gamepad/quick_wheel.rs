//! Oxide-NX v0.5.0 quick action wheel. Controller-only, no native threads.
use super::*;

const HOLD: Duration = Duration::from_millis(220);
const PAGES: [&str; 3] = ["Votes & commands", "Emotes", "Quick chat"];
const COMMANDS: [&str; 8] = [
    "/vote yes", "/vote no", "/vote day", "/vote rain",
    "/vote night", "/vote sun", "/home", "/spawn",
];
const CHAT: [&str; 8] = ["Hello!", "gg", "Thanks!", "Need help!", "BRB", "Sorry!", "Nice!", "Bye!"];
const EMOTE_NAMES: [&str; 8] = ["Wave", "Clap", "Dance", "Sit", "Facepalm", "Shrug", "Bow", "Rat dance"];

#[derive(Default)]
pub(super) struct QuickWheel {
    state: Gesture,
    page: usize,
    selected: Option<usize>,
}

#[derive(Default, Clone, Copy)]
enum Gesture {
    #[default]
    Idle,
    Pending(Instant),
    Open,
    Blocked,
}

impl QuickWheel {
    pub(super) fn cancel(&mut self) {
        self.state = Gesture::Blocked;
        self.selected = None;
    }
}

// Sticks report positive Y upwards. Clockwise from the top, like Oxide's emote wheel.
fn slot([x, y]: [f32; 2]) -> Option<usize> {
    if !x.is_finite() || !y.is_finite() || x*x + y*y < 0.35*0.35 {
        return None;
    }
    let turns = x.atan2(y) / std::f32::consts::TAU;
    Some((turns * 8.).round().rem_euclid(8.) as usize)
}

impl App {
    fn nx_quick_available(&self) -> bool {
        self.captured && self.gui.screen == gui::Screen::Game
            && !self.options.entity_preview && self.emote_editor.is_none()
            && !self.emote_wheel.open && !self.nx_keyboard_active()
            && self.remote.as_ref().is_some_and(|s| s.health > 0
                && s.disconnected.is_none() && s.inventory.window.is_none())
    }

    // Called before any other world button or shoulder action. A completed gesture
    // is consumed until all buttons and the selection stick have been released.
    pub(super) fn nx_quick_input(&mut self, pressed: u32, held: u32, right: [f32;2],
        now: Instant, event_loop: &ActiveEventLoop) -> bool {
        if matches!(self.pad.nx_quick.state, Gesture::Blocked) {
            if held == 0 && slot(right).is_none() {
                self.pad.nx_quick.state = Gesture::Idle;
            }
            return true;
        }
        if !self.nx_quick_available() {
            if !matches!(self.pad.nx_quick.state, Gesture::Idle) {
                self.pad.nx_quick.cancel();
                self.release_pad();
                return true;
            }
            return false;
        }
        let minus = self.pad.state.buttons & BACK != 0;
        match self.pad.nx_quick.state {
            Gesture::Idle => {
                if pressed & BACK == 0 { return false; }
                self.release_pad();
                self.pad.nx_quick.state = Gesture::Pending(now);
            }
            _ => {}
        }
        self.pad.forward = 0.;
        self.pad.strafe = 0.;
        self.pad.jump = false;
        if pressed & (B | START) != 0 {
            self.pad.nx_quick.cancel();
            return true;
        }
        if let Gesture::Pending(start) = self.pad.nx_quick.state {
            if !minus {
                self.pad.nx_quick.cancel();
                // No wheel was actually displayed, so treat this as a tap even
                // if a slow frame delayed observation of the release.
                let key = self.gui.options.bindings[settings::CHAT_BINDING];
                self.pad_key(key, event_loop);
                if self.gui.screen == gui::Screen::Chat {
                    self.nx_open_keyboard();
                }
                return true;
            }
            if now.duration_since(start) < HOLD { return true; }
            self.pad.nx_quick.state = Gesture::Open;
            self.pad.nx_quick.page = usize::from(self.remote.as_ref().is_some_and(|s| s.is_local()));
            self.pad.nx_quick.selected = None;
        }
        if matches!(self.pad.nx_quick.state, Gesture::Open) {
            // Use the last displayed selection on release (the stick may spring back
            // on the same poll). A neutral stick on a preceding poll clears it.
            if !minus {
                let page = self.pad.nx_quick.page;
                let chosen = self.pad.nx_quick.selected;
                self.pad.nx_quick.cancel();
                if let Some(i) = chosen { self.nx_quick_execute(page, i); }
                return true;
            }
            if pressed & LB != 0 {
                self.pad.nx_quick.page = (self.pad.nx_quick.page + PAGES.len()-1) % PAGES.len();
                self.pad.nx_quick.selected = None;
            } else if pressed & RB != 0 {
                self.pad.nx_quick.page = (self.pad.nx_quick.page + 1) % PAGES.len();
                self.pad.nx_quick.selected = None;
            } else {
                self.pad.nx_quick.selected = slot(right);
            }
            if pressed & A != 0 && let Some(i) = self.pad.nx_quick.selected {
                let page = self.pad.nx_quick.page;
                self.pad.nx_quick.cancel();
                self.nx_quick_execute(page, i);
            }
        }
        true
    }

    fn nx_quick_execute(&mut self, page: usize, i: usize) {
        if !self.nx_quick_available() || i >= 8 { return; }
        if page == 1 {
            let id = emote_wheel::DEFAULT_WHEEL[i];
            if let Some(clip) = self.emotes.find(id).cloned() {
                self.play_emote(clip);
            }
            return;
        }
        let text = if page == 0 { COMMANDS[i] } else { CHAT[i] };
        if let Some(session) = self.remote.as_mut() {
            if session.is_local() {
                // Votes and chat phrases are for servers, never run them as SPC commands.
                return;
            }
            if let Err(error) = session.say(text) {
                session.chat.push_back((format!("Quick chat failed: {error}"), Instant::now()));
                while session.chat.len() > 100 { session.chat.pop_front(); }
            }
        }
    }

    pub(in crate::app) fn nx_quick_wheel_mesh(&self, size: (u32,u32)) -> Option<Mesh> {
        if !matches!(self.pad.nx_quick.state, Gesture::Open) || !self.nx_quick_available() {
            return None;
        }
        let (scale, (w,h)) = hud::gui_size(size);
        let mut b = hud::Builder { mesh: Mesh::default(), scale, glyph_widths: &self.atlas.ui.glyph_widths };
        let page = self.pad.nx_quick.page;
        let selected = self.pad.nx_quick.selected;
        let center = [w/2., h/2.];
        let outer = (h/2. - 27.).min(w/2. - 8.).min(118.).max(40.);
        let inner = outer * 0.39;
        let labels = match page { 0 => &COMMANDS, 1 => &EMOTE_NAMES, _ => &CHAT };
        let local = self.remote.as_ref().is_some_and(|s| s.is_local());
        let point = |angle: f32, radius: f32| [center[0]+angle.sin()*radius, center[1]-angle.cos()*radius];
        b.alpha([0.,0.,w,h], [0.;3], 0.32);
        b.center(PAGES[page], center[0], center[1]-outer-13., [1.;3]);
        for (i,label) in labels.iter().enumerate() {
            let enabled = if page == 1 { self.emotes.find(emote_wheel::DEFAULT_WHEEL[i]).is_some() } else { !local };
            let chosen = selected == Some(i);
            let color = if chosen && enabled { [0.12,0.42,0.51] } else { [0.06,0.09,0.11] };
            let a = i as f32 * std::f32::consts::TAU / 8.;
            let half = std::f32::consts::TAU/16. - 0.022;
            for k in 0..8 {
                let t = a-half+2.*half*k as f32/8.;
                let u = a-half+2.*half*(k+1) as f32/8.;
                b.alpha_corners([point(t,inner),point(u,inner),point(u,outer),point(t,outer)], color, if enabled {0.92} else {0.55});
                if chosen && enabled {
                    b.alpha_corners([point(t,outer-2.),point(u,outer-2.),point(u,outer),point(t,outer)], [0.36,0.88,1.],1.);
                }
            }
            let at = point(a, (inner+outer)/2.);
            let fitted = hud::fit(label, &b, outer*0.72);
            b.center(&fitted, at[0], at[1]-4., if enabled { [1.;3] } else { [0.55;3] });
        }
        b.center(&format!("{} / {}",page+1,PAGES.len()),center[0],center[1]-13.,[0.75;3]);
        let middle = match selected {
            Some(_) if local && page != 1 => "Servers only",
            Some(i) if page == 1 && self.emotes.find(emote_wheel::DEFAULT_WHEEL[i]).is_none() => "Unavailable",
            Some(i) => labels[i],
            None => "Choose",
        };
        let middle = hud::fit(middle, &b, inner*1.85);
        b.center(&middle,center[0],center[1], [1.,1.,0.65]);
        b.center("L/R Page   Right stick Aim", center[0], center[1]+outer+4., [1.;3]);
        b.center("A / Release Minus: Select   B: Cancel", center[0], center[1]+outer+15., [1.;3]);
        Some(b.mesh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directions_clockwise() {
        for (i,stick) in [[0.,1.],[1.,1.],[1.,0.],[1.,-1.],[0.,-1.],[-1.,-1.],[-1.,0.],[-1.,1.]].into_iter().enumerate() {
            assert_eq!(slot(stick), Some(i));
        }
        assert_eq!(slot([0.,0.]),None);
        assert_eq!(slot([0.1,0.1]),None);
    }
}
