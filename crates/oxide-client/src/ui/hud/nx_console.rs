//! Oxide-NX console HUD. Original vector glyphs, existing font and item atlas.
use super::*;
use crate::{block, targeting::Target};
use web_time::Instant;

pub(crate) const FOOTER: f32 = 20.;
pub(crate) const CHAT_RESERVE: f32 = 48.;
const WHITE: [f32;3] = [0.96,0.98,1.];
const INK: [f32;3] = [0.08,0.12,0.15];
const ACCENT: [f32;3] = [0.32,0.84,0.96];
const PANEL: [f32;3] = [0.055,0.075,0.09];

#[derive(Default)]
pub(super) struct ConsoleHud {
    pub(super) active: bool,
    last: Option<(u8, Option<(u16,u16)>)>,
    changed: Option<Instant>,
}
impl ConsoleHud {
    fn update(&mut self, inventory: &Inventory, now: Instant, active: bool) {
        self.active = active;
        if !active {
            self.last = None;
            self.changed = None;
            return;
        }
        // Ignore count and ordinary tool wear; neither is a hotbar selection.
        let identity = (inventory.selected, inventory.held().map(|s| {
            (s.id, if crate::item_names::has_subtypes(s.id) { s.damage } else { 0 })
        }));
        if self.last != Some(identity) {
            self.last = Some(identity);
            self.changed = Some(now);
        }
    }
}

// A chamfered pill matches the pixel grid, with only three quads instead of a texture.
fn pill(b: &mut Builder<'_>, [x,y,w,h]: [f32;4], color: [f32;3], alpha: f32) {
    if w < 4. || h < 4. { return; }
    b.alpha([x+2.,y,w-4.,h],color,alpha);
    b.alpha([x,y+2.,2.,h-4.],color,alpha);
    b.alpha([x+w-2.,y+2.,2.,h-4.],color,alpha);
}
fn glyph(b: &mut Builder<'_>, x: f32, y: f32, key: &str) -> f32 {
    let wide = key.len() > 1;
    let w = if wide { 19. } else { 13. };
    if wide {
        pill(b,[x,y,w,12.],WHITE,1.);
        b.center(key,x+w/2.,y+2.,INK);
    } else {
        // A/B/X/Y circular buttons; minus gets its actual horizontal mark.
        for (row, inset) in [4.,2.,1.,0.,0.,0.,0.,0.,0.,1.,2.,4.].into_iter().enumerate() {
            b.solid([x+inset,y+row as f32,w-2.*inset,1.],WHITE);
        }
        if key == "-" { b.solid([x+3.,y+5.,7.,2.],INK); }
        else { b.center(key,x+w/2.,y+2.,INK); }
    }
    w
}

fn hints(target: Option<Target>, held: Option<ItemStack>) -> (&'static str,&'static str) {
    let attack = match target {
        Some(Target::Block(_)) => "Mine",
        _ => "Attack",
    };
    if let Some(Target::Block(hit)) = target {
        let use_label = match hit.state.0 {
            block::CHEST => Some("Open chest"),
            block::CRAFTING_TABLE => Some("Craft"),
            block::FURNACE | block::FURNACE_LIT => Some("Furnace"),
            block::DISPENSER => Some("Dispenser"),
            block::WOOD_DOOR | block::TRAPDOOR => Some("Open/close"),
            block::LEVER | block::BUTTON => Some("Activate"),
            block::BED => Some("Sleep"),
            block::NOTE_BLOCK => Some("Tune"),
            block::REPEATER | block::REPEATER_LIT => Some("Adjust"),
            block::CAKE => Some("Eat cake"),
            block::JUKEBOX if hit.state.1 > 0 => Some("Eject disc"),
            _ => None,
        };
        if let Some(label) = use_label { return (label,attack); }
    }
    if matches!(target, Some(Target::Entity(_))) { return ("Interact",attack); }
    let use_label = match held.map(|s| s.id) {
        Some(260 | 282 | 297 | 319 | 320 | 322 | 349 | 350 | 357) => "Eat",
        Some(261) => "Shoot",
        Some(346) => "Fish",
        Some(332 | 344) => "Throw",
        Some(325..=327 | 335) => "Use bucket",
        Some(id) if crate::placement::block_item(id).is_some() && matches!(target,Some(Target::Block(_))) => "Place",
        _ => "Use",
    };
    (use_label,attack)
}

impl Hud {
    pub(crate) fn nx_console_update(&mut self, inventory: &Inventory, now: Instant, active: bool) {
        self.nx_console.update(inventory,now,active);
    }
    pub(crate) fn nx_console_draw(&self, inventory: &Inventory, target: Option<Target>,
        now: Instant, mode: u8, size: (u32,u32), glyph_widths: &[u8;256]) -> Mesh {
        let (scale,(w,h)) = gui_size(size);
        let mut b = Builder { mesh: Mesh::default(), scale, glyph_widths };
        if !self.nx_console.active || mode == 0 { return b.mesh; }
        let (use_label,attack) = hints(target,inventory.held());
        let full = mode == 2;
        let panel_width = (w-8.).min(if full { 430. } else { 232. });
        let x = ((w-panel_width)/2.).floor();
        let y = h-17.;
        pill(&mut b,[x,y,panel_width,15.],PANEL,0.88);
        b.alpha([x+3.,y,panel_width-6.,1.],ACCENT,0.85);
        let entries: &[(&str,&str,f32)] = if full {
            &[("ZL",use_label,1.38),("ZR",attack,1.02),("A","Jump",0.77),("X","Inventory",1.12),("-","Wheel",0.85)]
        } else { &[("ZL",use_label,1.30),("ZR",attack,1.),("-","Wheel",0.9)] };
        let total: f32 = entries.iter().map(|e| e.2).sum();
        let mut left = x+4.;
        for &(key,label,weight) in entries {
            let cell = (panel_width-8.)*weight/total;
            let badge = if key.len()>1 {19.} else {13.};
            let text = fit(label,&b,(cell-badge-5.).max(0.));
            let width = badge+3.+b.width(&text);
            let start = (left+(cell-width).max(0.)/2.).floor();
            let gw = glyph(&mut b,start,y+2.,key);
            b.text(&text,start+gw+3.,y+4.,WHITE);
            left += cell;
        }
        // Reserve a dedicated name lane above the bubbles and record message.
        // Don't compete with a record-playing notification.
        if self.record.1 <= 0. && self.nx_console.changed.is_some_and(|t|
            now.saturating_duration_since(t).as_secs_f32() < 1.8) {
            let name = inventory.held().map_or_else(|| "Empty hand".to_owned(), |s|
                crate::item_names::name(s).map(str::to_owned).unwrap_or_else(|| format!("Item {}",s.id)));
            let name = fit(&name,&b,(w-32.).min(190.));
            let width = b.width(&name)+20.;
            let x = ((w-width)/2.).floor();
            let y = h-80.;
            pill(&mut b,[x,y,width,15.],PANEL,0.86);
            b.solid([x+4.,y+4.,2.,7.],ACCENT);
            b.center(&name,w/2.+2.,y+4.,WHITE);
        }
        b.mesh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn food_and_tool_hints() {
        let item = |id| Some(ItemStack { id,count:1,damage:0 });
        assert_eq!(hints(None,item(297)),("Eat","Attack"));
        assert_eq!(hints(None,item(346)),("Fish","Attack"));
        assert_eq!(hints(None,None),("Use","Attack"));
        assert_eq!(hints(Some(Target::Entity(1)),item(297)),("Interact","Attack"));
    }
}
