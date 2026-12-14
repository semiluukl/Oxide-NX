//! Switch controller reference, drawn with the existing HUD mesh (no new textures).
use super::*;

const CYAN: [f32; 3] = [0.35, 0.88, 1.];
const WHITE: [f32; 3] = [0.96, 0.96, 0.96];
const MUTED: [f32; 3] = [0.72, 0.78, 0.82];
const DARK: [f32; 3] = [0.075, 0.09, 0.11];

fn rect(b: &mut Builder<'_>, x: f32, y: f32, w: f32, h: f32, c: [f32;3]) {
    b.solid([x,y,w,h],c);
}
fn round(b: &mut Builder<'_>, x: f32, y: f32, w: f32, h: f32, r: f32, c: [f32;3]) {
    // Pixel-stepped rounded corners suit the original Minecraft GUI.
    rect(b,x+r,y,w-2.*r,h,c);
    rect(b,x,y+r,r,h-2.*r,c);
    rect(b,x+w-r,y+r,r,h-2.*r,c);
    for i in 0..r.ceil() as usize {
        let dy = i as f32 + 0.5;
        let inset = r - (r*r-(r-dy).powi(2)).max(0.).sqrt();
        rect(b,x+inset,y+i as f32,w-2.*inset,1.,c);
        rect(b,x+inset,y+h-1.-i as f32,w-2.*inset,1.,c);
    }
}
fn disk(b: &mut Builder<'_>, x: f32, y: f32, r: f32, c: [f32;3]) {
    for i in -(r.ceil() as i32)..(r.ceil() as i32) {
        let dy = i as f32 + 0.5;
        let half = (r*r-dy*dy).max(0.).sqrt();
        if half > 0. { rect(b,x-half,y+i as f32,2.*half,1.,c); }
    }
}
fn line(b: &mut Builder<'_>, a: [f32;2], z: [f32;2], color: [f32;3]) {
    let dx=z[0]-a[0]; let dy=z[1]-a[1];
    let len=dx.hypot(dy);
    if len < 0.1 { return; }
    let n=[-dy/len*0.55,dx/len*0.55];
    b.alpha_corners([[a[0]+n[0],a[1]+n[1]], [z[0]+n[0],z[1]+n[1]],
        [z[0]-n[0],z[1]-n[1]], [a[0]-n[0],a[1]-n[1]]],color,1.);
}
fn arrow(b: &mut Builder<'_>, a: [f32;2], target: [f32;2]) {
    let dx=target[0]-a[0]; let dy=target[1]-a[1]; let len=dx.hypot(dy);
    if len < 6. { return; }
    let u=[dx/len,dy/len];
    let z=[target[0]-u[0]*4.,target[1]-u[1]*4.];
    line(b,a,z,CYAN);
    for side in [-1.,1.] {
        let wing=[z[0]-u[0]*4.-u[1]*side*2.,z[1]-u[1]*4.+u[0]*side*2.];
        line(b,wing,z,CYAN);
    }
}
fn key(b: &mut Builder<'_>, x: f32, y: f32, name: &str) {
    disk(b,x,y,5.7,[0.035,0.045,0.055]);
    disk(b,x,y,4.6,[0.19,0.22,0.25]);
    if !name.is_empty() { b.center(name,x,y-4.,WHITE); }
}
fn stick(b: &mut Builder<'_>, x: f32, y: f32) {
    disk(b,x,y,8.5,DARK); disk(b,x,y,7.,[0.24,0.28,0.31]);
    disk(b,x,y,5.2,[0.105,0.13,0.15]);
}
fn callout(b: &mut Builder<'_>, w: f32, c: f32, side: bool, y: f32, target: [f32;2], title: &str, subtitle: &str) {
    let margin=(w/2.-200.).max(5.);
    let x=if side {c+79.} else {margin};
    let available=if side {w-margin-x} else {c-79.-x};
    let start=if side {c+76.} else {c-76.};
    arrow(b,[start,y+4.],target);
    b.text(&fit(title,b,available),x,y,WHITE);
    if !subtitle.is_empty() { b.text(&fit(subtitle,b,available),x,y+9.,MUTED); }
}

pub(super) fn draw(b: &mut Builder<'_>, w: f32, h: f32, page: usize) {
    let c=(w/2.).floor();
    let t=((h-240.)/2.).max(0.).floor();
    let margin=(w/2.-200.).max(5.);
    b.alpha([margin-2.,43.+t,w-2.*margin+4.,155.],[0.025,0.04,0.055],0.88);
    let yy=|y:f32| y+t;
    let p=|x:f32,y:f32| [c+x,yy(y)];
    // Front view: both Joy-Con, bezel, triggers, sticks, four face buttons and directional buttons.
    round(b,c-68.,yy(74.),136.,85.,12.,[0.025,0.035,0.045]);
    round(b,c-66.,yy(76.),23.,81.,10.,[0.06,0.62,0.80]);
    round(b,c+43.,yy(76.),23.,81.,10.,[0.82,0.18,0.21]);
    rect(b,c-43.,yy(77.),86.,79.,[0.09,0.11,0.13]);
    rect(b,c-40.,yy(88.),80.,56.,[0.025,0.045,0.06]);
    rect(b,c-37.,yy(91.),74.,50.,[0.10,0.16,0.18]);
    b.center("OXIDE-NX",c,yy(108.),CYAN);
    b.center(["Gameplay","Menus","Quick wheel"][page.min(2)],c,yy(120.),WHITE);
    for x in [c-65.,c+45.] {
        round(b,x,yy(62.),20.,6.,2.,[0.25,0.28,0.31]);
        round(b,x,yy(69.),20.,6.,2.,[0.13,0.17,0.20]);
    }
    // Minus and Plus are separate from the stick and face-button cluster.
    rect(b,c-59.,yy(84.),8.,3.,DARK);
    rect(b,c+51.,yy(84.),8.,3.,DARK); rect(b,c+53.5,yy(81.5),3.,8.,DARK);
    stick(b,c-54.,yy(105.));
    stick(b,c+54.,yy(142.));
    for (x,y,label) in [(-54.,125.,""),(-62.,133.,""),(-46.,133.,""),(-54.,141.,""),
        (54.,96.,"X"),(46.,104.,"Y"),(62.,104.,"A"),(54.,112.,"B")] {
        key(b,c+x,yy(y),label);
    }
    // Capture / HOME shown for orientation; they are reserved by the OS.
    rect(b,c-58.,yy(150.),6.,6.,DARK); disk(b,c+54.,yy(154.),3.2,DARK);
    let left: &[(&str,&str,f32,f32,f32)];
    let right: &[(&str,&str,f32,f32,f32)];
    match page {
        0 => {
            left=&[("ZL: Use / place","",53.,-55.,65.),("L: Prev item","",68.,-55.,72.),
                ("Minus: Chat","Hold: Wheel",83.,-55.,85.),("L stick: Move","Click: Camera",108.,-54.,105.),
                ("D-pad","Shortcuts below",139.,-54.,133.)];
            right=&[("ZR: Mine / hit","",53.,55.,65.),("R: Next item","",68.,55.,72.),
                ("Plus: Pause","",83.,55.,85.),("X/Y: Inventory","",98.,54.,96.),
                ("A: Jump","",113.,62.,104.),("B: Drop","",128.,54.,112.),
                ("R stick: Look","Click: Sneak",145.,54.,142.)];
        }
        1 => {
            left=&[("ZL: Slider -","",53.,-55.,65.),("L: Scroll up","",68.,-55.,72.),
                ("Minus: Keyboard","",85.,-55.,85.),("L stick: Navigate","",109.,-54.,105.),
                ("D-pad: Navigate","",139.,-54.,133.)];
            right=&[("ZR: Slider +","",53.,55.,65.),("R: Scroll down","",68.,55.,72.),
                ("Plus: Escape","",83.,55.,85.),("X: Right click","",98.,54.,96.),
                ("A: Select","",113.,62.,104.),("B: Back","",128.,54.,112.),
                ("R stick: Cursor","",145.,54.,142.)];
        }
        _ => {
            left=&[("ZL: Chat page up","",53.,-55.,65.),("L: Prev wheel page","",68.,-55.,72.),
                ("Minus: Hold wheel","Tap: Chat",88.,-55.,85.),("L stick: Scroll","In chat",118.,-54.,105.)];
            right=&[("ZR: Chat page down","",53.,55.,65.),("R: Next wheel page","",68.,55.,72.),
                ("Y: Send chat","",91.,46.,104.),("A: Confirm wheel","",111.,62.,104.),
                ("B: Cancel","",128.,54.,112.),("R stick: Aim","Centre: Clear",145.,54.,142.)];
        }
    }
    for &(title,sub,y,x,target_y) in left { callout(b,w,c,false,yy(y),p(x,target_y),title,sub); }
    for &(title,sub,y,x,target_y) in right { callout(b,w,c,true,yy(y),p(x,target_y),title,sub); }
    let footer=match page {
        0=>["D-pad Up: Debug    Down: Hide HUD", "Left: Screenshot    Right: Hold to zoom"],
        1=>["A selects text fields; ZL/ZR adjust supported sliders.","L/R scroll lists; controls vary in special screens."],
        _=>["Hold Minus + aim; release Minus or press A to confirm.","Player picker: D-pad, A select, X refresh, B cancel."],
    };
    for (i,text) in footer.into_iter().enumerate() {
        b.center(&fit(text,b,w-12.),c,yy(175.+i as f32*11.),MUTED);
    }
    b.center("L / R: Guide page    A: Select    B: Back",c,h-43.,WHITE);
}
