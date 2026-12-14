//! Oxide-NX v0.5.3 expanded quick action wheel.
use super::*;

const HOLD: Duration = Duration::from_millis(220);
const SLOTS: usize = 8;
const VOTES: [&str; SLOTS] = [
    "/vote yes", "/vote no", "/vote day", "/vote rain",
    "/vote night", "/vote sun", "/home", "/spawn",
];
const COMMANDS: [&str; SLOTS] = [
    "/list", "/tpaccept", "/tpa", "/msg", "/help", "/rules", "/tpdeny", "/back",
];
const CHAT: [(&str, [&str; SLOTS]); 5] = [
    ("Greetings", ["Hello!", "Hey!", "Welcome!", "Good morning!", "How are you?", "Bye!", "See you later!", "Good night!"]),
    ("Reactions", ["gg", "Nice!", "Thanks!", "You're welcome!", "Sorry!", "No problem!", "Wow!", "Well done!"]),
    ("Teamwork", ["Need help!", "Follow me!", "Come here!", "Wait here!", "Let's go!", "Watch out!", "I'm ready!", "On my way!"]),
    ("Building & trade", ["Need wood!", "Need stone!", "Need food!", "Need tools!", "Anyone trading?", "Can I build here?", "Nice base!", "Let's build!"]),
    ("Status & replies", ["Yes!", "No!", "BRB", "AFK", "I'm back!", "One moment!", "I don't know.", "Maybe later!"]),
];

#[derive(Clone, Copy)]
enum RecipientCommand { Teleport, Message }
impl RecipientCommand {
    fn prefix(self) -> &'static str {
        match self { Self::Teleport => "/tpa", Self::Message => "/msg" }
    }
}
#[derive(Clone, Copy)]
enum WheelAction { Say(&'static str), Pick(RecipientCommand), Emote(usize) }

struct Picker {
    command: RecipientCommand,
    host: String,
    names: Vec<String>,
    selected: usize, // zero is always manual entry
    ready: bool,
    repeat: Repeat<i8>,
    status: &'static str,
}
impl Picker {
    fn merge(&mut self, names: Vec<String>, own: &str) {
        let selected = self.selected.checked_sub(1).and_then(|i| self.names.get(i)).cloned();
        self.names.extend(names.into_iter().filter(|n|
            crate::player_appearance::valid_name(n) && !n.eq_ignore_ascii_case(own)));
        self.names.sort_by_key(|n| n.to_ascii_lowercase());
        self.names.dedup_by(|a,b| a.eq_ignore_ascii_case(b));
        self.selected = selected.and_then(|n| self.names.iter().position(|v| v.eq_ignore_ascii_case(&n)))
            .map_or(0, |i| i + 1);
    }
}
type RosterJob = (String, std::thread::JoinHandle<Option<(Vec<String>, bool)>>);

#[derive(Default)]
pub(super) struct QuickWheel {
    state: Gesture,
    page: usize,
    selected: Option<usize>,
    aim_ready: bool,
    clips: Vec<Arc<emote::Clip>>,
    picker: Option<Picker>,
    // One asynchronous directory request at a time; even cancellation does not spawn duplicates.
    roster_job: Option<RosterJob>,
}
#[derive(Default, Clone, Copy)]
enum Gesture {
    #[default]
    Idle,
    Pending(Instant),
    Open,
    Picker,
    Blocked,
}
impl QuickWheel {
    pub(super) fn cancel(&mut self) {
        self.state = Gesture::Blocked;
        self.selected = None;
        self.picker = None;
    }
    fn emote_pages(&self) -> usize { self.clips.len().div_ceil(SLOTS).max(1) }
    fn chat_start(&self) -> usize { 2 + self.emote_pages() }
    fn pages(&self) -> usize { self.chat_start() + CHAT.len() }
    fn title(&self, page: usize) -> String {
        match page {
            0 => "Votes & shortcuts".into(),
            1 => "Server commands".into(),
            p if p < self.chat_start() => format!("Emotes {}/{}", p-1, self.emote_pages()),
            p => format!("Quick chat {}/{} - {}", p-self.chat_start()+1, CHAT.len(), CHAT[p-self.chat_start()].0),
        }
    }
    fn entry(&self, page: usize, i: usize) -> Option<(&str, WheelAction)> {
        if i >= SLOTS { return None; }
        match page {
            0 => Some((VOTES[i], WheelAction::Say(VOTES[i]))),
            1 => Some((COMMANDS[i], match i {
                2 => WheelAction::Pick(RecipientCommand::Teleport),
                3 => WheelAction::Pick(RecipientCommand::Message),
                _ => WheelAction::Say(COMMANDS[i]),
            })),
            p if p < self.chat_start() => {
                let index = (p-2)*SLOTS+i;
                self.clips.get(index).map(|c| (c.name.as_str(), WheelAction::Emote(index)))
            }
            p => CHAT.get(p-self.chat_start()).map(|(_, slots)| (slots[i], WheelAction::Say(slots[i]))),
        }
    }
    fn change_page(&mut self, forward: bool, local: bool) {
        let (first, count) = if local { (2, self.emote_pages()) } else { (0, self.pages()) };
        self.page = first + ((self.page.saturating_sub(first) % count) + if forward { 1 } else { count-1 }) % count;
        self.selected = None;
        self.aim_ready = false;
    }
}

// Sticks report positive Y upwards. Clockwise from the top.
fn slot([x, y]: [f32; 2]) -> Option<usize> {
    if !x.is_finite() || !y.is_finite() || x*x + y*y < 0.35*0.35 { return None; }
    let turns = x.atan2(y) / std::f32::consts::TAU;
    Some((turns * SLOTS as f32).round().rem_euclid(SLOTS as f32) as usize)
}

impl App {
    fn nx_quick_available(&self) -> bool {
        self.captured && self.gui.screen == gui::Screen::Game
            && !self.options.entity_preview && self.emote_editor.is_none()
            && !self.emote_wheel.open && !self.nx_keyboard_active()
            && self.remote.as_ref().is_some_and(|s| s.health > 0
                && s.disconnected.is_none() && s.inventory.window.is_none())
    }
    fn nx_quick_local(&self) -> bool { self.remote.as_ref().is_some_and(|s| s.is_local()) }

    pub(super) fn nx_quick_input(&mut self, pressed: u32, held: u32, right: [f32;2],
        now: Instant, event_loop: &ActiveEventLoop) -> bool {
        // Reap a completed directory worker even if the player closed its picker.
        if !matches!(self.pad.nx_quick.state, Gesture::Picker)
            && self.pad.nx_quick.roster_job.as_ref().is_some_and(|(_, job)| job.is_finished()) {
            if let Some((_, job)) = self.pad.nx_quick.roster_job.take() { let _ = job.join(); }
        }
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
        if matches!(self.pad.nx_quick.state, Gesture::Idle) {
            if pressed & BACK == 0 { return false; }
            self.release_pad();
            self.pad.nx_quick.state = Gesture::Pending(now);
        }
        self.pad.forward = 0.;
        self.pad.strafe = 0.;
        self.pad.jump = false;
        if matches!(self.pad.nx_quick.state, Gesture::Picker) {
            self.nx_picker_input(pressed, held, right, now);
            return true;
        }
        if pressed & (B | START) != 0 {
            self.pad.nx_quick.cancel();
            return true;
        }
        if let Gesture::Pending(start) = self.pad.nx_quick.state {
            if !minus {
                self.pad.nx_quick.cancel();
                let key = self.gui.options.bindings[settings::CHAT_BINDING];
                self.pad_key(key, event_loop);
                if self.gui.screen == gui::Screen::Chat { self.nx_open_keyboard(); }
                return true;
            }
            if now.duration_since(start) < HOLD { return true; }
            // Same library loader as Oxide's desktop emote wheel. Keep the eight familiar
            // slots first, then append every other built-in or custom clip exactly once.
            self.reload_emotes();
            let mut clips: Vec<_> = emote_wheel::DEFAULT_WHEEL.iter()
                .filter_map(|id| self.emotes.find(id).cloned()).collect();
            for clip in &self.emotes.clips {
                if !clips.iter().any(|known| known.id == clip.id) { clips.push(clip.clone()); }
            }
            self.pad.nx_quick.clips = clips;
            self.pad.nx_quick.page = if self.nx_quick_local() { 2 } else { 0 };
            self.pad.nx_quick.state = Gesture::Open;
            self.pad.nx_quick.selected = None;
            self.pad.nx_quick.aim_ready = true;
        }
        if matches!(self.pad.nx_quick.state, Gesture::Open) {
            if !minus {
                let page = self.pad.nx_quick.page;
                let chosen = self.pad.nx_quick.selected;
                self.pad.nx_quick.cancel();
                if let Some(i) = chosen { self.nx_quick_execute(page, i); }
                return true;
            }
            if pressed & (LB | RB) != 0 {
                let local = self.nx_quick_local();
                self.pad.nx_quick.change_page(pressed & RB != 0, local);
                return true;
            }
            let aim = slot(right);
            if aim.is_none() { self.pad.nx_quick.aim_ready = true; }
            self.pad.nx_quick.selected = if self.pad.nx_quick.aim_ready { aim } else { None };
            if pressed & A != 0 && let Some(i) = self.pad.nx_quick.selected {
                let page = self.pad.nx_quick.page;
                self.pad.nx_quick.cancel();
                self.nx_quick_execute(page, i);
            }
        }
        true
    }

    fn nx_quick_execute(&mut self, page: usize, i: usize) {
        if !self.nx_quick_available() { return; }
        let Some((_, action)) = self.pad.nx_quick.entry(page, i) else { return; };
        match action {
            WheelAction::Emote(index) => {
                if let Some(clip) = self.pad.nx_quick.clips.get(index).cloned() { self.play_emote(clip); }
            }
            WheelAction::Say(text) => self.nx_quick_say(text),
            WheelAction::Pick(command) if !self.nx_quick_local() => self.nx_picker_start(command),
            _ => {}
        }
    }
    fn nx_quick_say(&mut self, text: &str) {
        if let Some(session) = self.remote.as_mut() {
            if session.is_local() || session.disconnected.is_some() { return; }
            if let Err(error) = session.say(text) {
                session.chat.push_back((format!("Quick chat failed: {error}"), Instant::now()));
                while session.chat.len() > 100 { session.chat.pop_front(); }
            }
        }
    }
    fn nx_nearby_names(&self) -> Vec<String> {
        self.remote.as_ref().map_or_else(Vec::new, |s| s.entities.tracked.iter()
            .filter_map(|(id, entity)| {
                if Some(*id) == s.entities.own_id { return None; }
                match &entity.kind { entities::Kind::Player(name) => Some(name.clone()), _ => None }
            }).collect())
    }
    fn nx_picker_start(&mut self, command: RecipientCommand) {
        let mut picker = Picker { command, host: self.options.server.clone().unwrap_or_default(),
            names: Vec::new(), selected: 0, ready: false, repeat: Repeat { held: None },
            status: "Nearby players only" };
        picker.merge(self.nx_nearby_names(), &self.options.username);
        self.pad.nx_quick.picker = Some(picker);
        self.pad.nx_quick.state = Gesture::Picker;
        self.nx_picker_refresh();
    }
    fn nx_picker_refresh(&mut self) {
        let nearby = self.nx_nearby_names();
        let Some(p) = self.pad.nx_quick.picker.as_mut() else { return; };
        // Keep the selected name stable if it is still known nearby.
        let selected = p.selected.checked_sub(1).and_then(|i| p.names.get(i)).cloned();
        p.names.clear(); p.selected = 0;
        p.merge(nearby, &self.options.username);
        if let Some(name) = selected { p.selected = p.names.iter().position(|n| n.eq_ignore_ascii_case(&name)).map_or(0, |i| i+1); }
        if settings::offline() || p.host.is_empty() {
            p.status = "Nearby only - directory unavailable";
            return;
        }
        if self.pad.nx_quick.roster_job.is_some() {
            p.status = "Loading directory - nearby shown";
            return;
        }
        let host = p.host.clone();
        let query = host.clone();
        let path = settings::root().join("legacy-tracker-api-v1.json");
        match std::thread::Builder::new().name("nx-player-directory".into()).spawn(move || {
            let directory = crate::server_directory::fetch(true, &path).ok()?;
            let profile = directory.profile(&query)?;
            Some((profile.players.clone(), profile.cached))
        }) {
            Ok(job) => {
                self.pad.nx_quick.roster_job = Some((host, job));
                p.status = "Loading directory - nearby shown";
            }
            Err(_) => p.status = "Nearby only - refresh failed",
        }
    }
    // A changed roster consumes this frame's confirm, avoiding selection races.
    fn nx_picker_poll(&mut self) -> bool {
        if !self.pad.nx_quick.roster_job.as_ref().is_some_and(|(_, job)| job.is_finished()) { return false; }
        let Some((host, job)) = self.pad.nx_quick.roster_job.take() else { return false; };
        let reply = job.join().ok().flatten();
        let Some(p) = self.pad.nx_quick.picker.as_mut() else { return false; };
        if p.host != host {
            self.nx_picker_refresh();
            return true;
        }
        match reply {
            Some((names, cached)) => {
                p.merge(names, &self.options.username);
                p.status = if cached { "Cached directory + nearby (may be stale)" }
                    else { "Tracker + nearby (may be stale)" };
            }
            None => p.status = "Nearby only - server not listed or offline",
        }
        true
    }
    fn nx_picker_input(&mut self, pressed: u32, held: u32, right: [f32;2], now: Instant) {
        if self.nx_quick_local() || self.pad.nx_quick.picker.as_ref().is_none_or(|p|
            p.host != self.options.server.as_deref().unwrap_or_default()) {
            self.pad.nx_quick.cancel(); return;
        }
        if pressed & (B | START) != 0 { self.pad.nx_quick.cancel(); return; }
        let changed = self.nx_picker_poll();
        let left = self.pad.state.left;
        let Some(p) = self.pad.nx_quick.picker.as_mut() else { return; };
        if !p.ready {
            if held == 0 && slot(right).is_none() && left[1].abs() < 0.45 { p.ready = true; }
            return;
        }
        if changed { return; }
        if pressed & X != 0 { self.nx_picker_refresh(); return; }
        let direction = if held & UP != 0 || left[1] > 0.65 || right[1] > 0.65 { Some(-1) }
            else if held & DOWN != 0 || left[1] < -0.65 || right[1] < -0.65 { Some(1) } else { None };
        if let Some(d) = p.repeat.update(direction, now) {
            p.selected = p.selected.saturating_add_signed(d as isize).min(p.names.len());
            return;
        }
        if pressed & LB != 0 { p.selected = p.selected.saturating_sub(8); return; }
        if pressed & RB != 0 { p.selected = (p.selected+8).min(p.names.len()); return; }
        if pressed & A == 0 { return; }
        let name = p.selected.checked_sub(1).and_then(|i| p.names.get(i)).cloned();
        let command = p.command;
        self.pad.nx_quick.cancel();
        match (command, name) {
            (RecipientCommand::Teleport, Some(name)) => self.nx_quick_say(&format!("/tpa {name}")),
            (command, name) => {
                // Existing async keyboard and Y-to-send chat path; never submit a message
                // automatically when the keyboard closes. Manual entry is always available.
                let prefix = name.map_or_else(|| format!("{} ", command.prefix()),
                    |n| format!("{} {n} ", command.prefix()));
                self.gui.open_chat(false);
                self.gui.text(&prefix);
                self.capture(false);
                self.nx_open_keyboard();
            }
        }
    }

    fn nx_picker_mesh(&self, size: (u32,u32), p: &Picker) -> Mesh {
        let (scale, (w,h)) = hud::gui_size(size);
        let mut b = hud::Builder { mesh: Mesh::default(), scale, glyph_widths: &self.atlas.ui.glyph_widths };
        let width = (w-20.).min(280.);
        let height = (h-14.).min(232.);
        let x = (w-width)/2.; let y = (h-height)/2.;
        b.alpha([0.,0.,w,h], [0.;3], 0.42);
        b.alpha([x,y,width,height], [0.055,0.085,0.105], 0.97);
        b.solid([x,y,width,2.], [0.36,0.88,1.]);
        b.center(if matches!(p.command, RecipientCommand::Teleport) { "Teleport to player" } else { "Private message" }, w/2., y+9., [1.;3]);
        let status = hud::fit(p.status, &b, width-14.);
        b.center(&status, w/2., y+21., [0.73,0.84,0.88]);
        let rows = (((height-80.)/17.).floor() as usize).max(1);
        let total = p.names.len()+1;
        let first = p.selected.saturating_sub(rows-1).min(total.saturating_sub(rows));
        for i in first..(first+rows).min(total) {
            let ry = y+36.+(i-first) as f32*17.;
            let chosen = i == p.selected;
            b.alpha([x+7.,ry,width-14.,15.], if chosen {[0.13,0.39,0.48]} else {[0.13,0.17,0.19]}, 0.97);
            if chosen { b.solid([x+7.,ry,2.,15.],[0.36,0.88,1.]); }
            let label = if i == 0 { "Type username manually" } else { p.names[i-1].as_str() };
            b.text(label, x+13., ry+4., [1.;3]);
        }
        b.center(&format!("{} known players   {} / {}", p.names.len(), p.selected+1, total), w/2., y+height-37., [0.75;3]);
        if p.ready {
            b.center("Up/Down Move   L/R Page   X Refresh", w/2., y+height-24., [1.;3]);
            b.center("A Select   B Cancel", w/2., y+height-13., [1.;3]);
        } else {
            b.center("Release buttons to select", w/2., y+height-18., [1.;3]);
        }
        b.mesh
    }

    pub(in crate::app) fn nx_quick_wheel_mesh(&self, size: (u32,u32)) -> Option<Mesh> {
        if !self.nx_quick_available() { return None; }
        let wheel = &self.pad.nx_quick;
        if matches!(wheel.state, Gesture::Picker) {
            return wheel.picker.as_ref().map(|p| self.nx_picker_mesh(size, p));
        }
        if !matches!(wheel.state, Gesture::Open) { return None; }
        let (scale, (w,h)) = hud::gui_size(size);
        let mut b = hud::Builder { mesh: Mesh::default(), scale, glyph_widths: &self.atlas.ui.glyph_widths };
        let page = wheel.page;
        let selected = wheel.selected;
        let center = [w/2., h/2.];
        let outer = (h/2. - 30.).min(w/2. - 8.).min(118.).max(40.);
        let inner = outer * 0.39;
        let point = |angle: f32, radius: f32| [center[0]+angle.sin()*radius, center[1]-angle.cos()*radius];
        b.alpha([0.,0.,w,h], [0.;3], 0.32);
        b.center(&wheel.title(page), center[0], center[1]-outer-23., [1.;3]);
        if let Some((label,_)) = selected.and_then(|i| wheel.entry(page,i)) {
            let fitted = hud::fit(label, &b, w-12.);
            b.center(&fitted,center[0],center[1]-outer-12.,[0.60,0.92,1.]);
        }
        for i in 0..SLOTS {
            let entry = wheel.entry(page,i);
            let enabled = entry.is_some();
            let chosen = selected == Some(i);
            let color = if chosen && enabled { [0.12,0.42,0.51] } else { [0.06,0.09,0.11] };
            let a = i as f32 * std::f32::consts::TAU / SLOTS as f32;
            let half = std::f32::consts::TAU/16. - 0.022;
            for k in 0..8 {
                let t = a-half+2.*half*k as f32/8.;
                let u = a-half+2.*half*(k+1) as f32/8.;
                b.alpha_corners([point(t,inner),point(u,inner),point(u,outer),point(t,outer)], color, if enabled {0.92} else {0.55});
                if chosen && enabled {
                    b.alpha_corners([point(t,outer-2.),point(u,outer-2.),point(u,outer),point(t,outer)], [0.36,0.88,1.],1.);
                }
            }
            if let Some((label,_)) = entry {
                let at = point(a, (inner+outer)/2.);
                let fitted = hud::fit(label, &b, outer*0.65);
                b.center(&fitted, at[0], at[1]-4., [1.;3]);
            }
        }
        let (num,total) = if self.nx_quick_local() { (page-1,wheel.emote_pages()) } else { (page+1,wheel.pages()) };
        b.center(&format!("{num} / {total}"),center[0],center[1]-13.,[0.75;3]);
        let middle = match selected.and_then(|i| wheel.entry(page,i)) {
            Some((_, WheelAction::Pick(_))) => "Pick player",
            Some((label,_)) => label,
            None if !wheel.aim_ready => "Centre stick",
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
    }
    #[test]
    fn every_clip_and_chat_has_a_slot() {
        let wheel = QuickWheel { clips: emote::Library::built_in().clips, ..Default::default() };
        let count = (2..wheel.chat_start()).flat_map(|p| (0..SLOTS).map(move |i| (p,i)))
            .filter(|&(p,i)| matches!(wheel.entry(p,i),Some((_,WheelAction::Emote(_))))).count();
        assert_eq!(count,wheel.clips.len());
        assert_eq!((wheel.chat_start()..wheel.pages()).flat_map(|p| (0..SLOTS).map(move |i| (p,i)))
            .filter(|&(p,i)| wheel.entry(p,i).is_some()).count(),40);
    }
    #[test]
    fn picker_filters_and_keeps_selection() {
        let mut p = Picker { command: RecipientCommand::Message, host: String::new(), names: vec![], selected:0,
            ready:false, repeat:Repeat {held:None}, status:"" };
        p.merge(vec!["Bob".into(),"bob".into(),"Me".into(),"bad name".into()],"me");
        assert_eq!(p.names,vec!["Bob".to_owned()]);
        p.selected=1;
        p.merge(vec!["Alice".into()],"me");
        assert_eq!(p.names[p.selected-1],"Bob");
    }
}
