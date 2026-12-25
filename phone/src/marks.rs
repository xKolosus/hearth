//! The providers' own logos, and the small pictures of the app.

#[path = "../../crates/hearth-desktop/src/svg_path.rs"]
#[allow(dead_code)]
mod svg_path;

use hyperpane::canvas::{Canvas, Color, Fill, Path, Rect};
use std::sync::OnceLock;
use svg_path::{build_path_from_segs, parse_svg_segments, SvgSeg};

/// As in the PC's `logos.rs`: the official files of claude.ai and antigravity.google.
const CLAUDE: &str = "m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z";
const ANTIGRAVITY: &str = "M89.6992 93.695C94.3659 97.195 101.366 94.8617 94.9492 88.445C75.6992 69.7783 79.7825 18.445 55.8659 18.445C31.9492 18.445 36.0325 69.7783 16.7825 88.445C9.78251 95.445 17.3658 97.195 22.0325 93.695C40.1159 81.445 38.9492 59.8617 55.8659 59.8617C72.7825 59.8617 71.6159 81.445 89.6992 93.695Z";

/// A provider's logo in the middle of `r`, or false when there is none here.
pub fn provider(c: &mut dyn Canvas, r: Rect, id: &str) -> bool {
    static CLAUDE_SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    static ANTIGRAVITY_SEGS: OnceLock<Vec<SvgSeg>> = OnceLock::new();
    match id {
        "anthropic" => {
            let segs = CLAUDE_SEGS.get_or_init(|| parse_svg_segments(CLAUDE));
            c.fill_path(&build_path_from_segs(segs, (0.0, 0.0, 24.0, 24.0), r), Color::hex(0xD97757));
        }
        "google" => {
            let segs = ANTIGRAVITY_SEGS.get_or_init(|| parse_svg_segments(ANTIGRAVITY));
            let path = build_path_from_segs(segs, (11.0, 12.0, 89.0, 89.0), r);
            let at = |x: f32, y: f32| (r.x + r.w * x, r.y + r.h * y);
            let warm = [(0.25, 0x4FBF86), (0.33, 0x9CCB52), (0.39, 0xD3B430), (0.49, 0xE98A34), (0.59, 0xF5613A), (0.68, 0xF2464A), (0.76, 0xD9507A)];
            c.fill_path_with(&path, &Fill::Linear { from: at(0.039, 0.5), to: at(0.966, 0.5), stops: warm.map(|(t, ink)| (t, Color::hex(ink))).to_vec() });
            let blue = [(0.02, 0), (0.17, 51), (0.23, 92), (0.30, 135), (0.37, 184), (0.44, 219), (0.54, 255)];
            let stops = blue.map(|(t, alpha)| (t, Color::hex(0x3D90FB).alpha(alpha))).to_vec();
            c.fill_path_with(&path, &Fill::Linear { from: at(0.5, 0.072), to: at(0.5, 0.934), stops });
        }
        "opencode" => {
            let s = r.w / 384.0;
            let bar = |x: f32, y: f32, w: f32, h: f32| Rect::new(r.x + (x - 64.0) * s, r.y + (y - 64.0) * s, w * s, h * s);
            c.fill_rect(bar(192.0, 224.0, 128.0, 128.0), Color::hex(0x5A5858));
            for (x, y, w, h) in [(128.0, 96.0, 256.0, 64.0), (128.0, 352.0, 256.0, 64.0), (128.0, 160.0, 64.0, 192.0), (320.0, 160.0, 64.0, 192.0)] {
                c.fill_rect(bar(x, y, w, h), Color::WHITE);
            }
        }
        _ => return false,
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Now,
    Sessions,
    Queue,
    Usage,
    Back,
    Find,
    Send,
    Stop,
}

/// Drawn on a square of 24.
pub fn sign(c: &mut dyn Canvas, r: Rect, sign: Sign, ink: Color) {
    let d = match sign {
        Sign::Now => "M4 11.2 12 4.5l8 6.7V19a1 1 0 0 1-1 1h-4.5v-5h-5v5H5a1 1 0 0 1-1-1z",
        Sign::Sessions => "M5 5h14a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-7.5L7 20v-4H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM8 9h8M8 12h5",
        Sign::Queue => "M4 5.5h16v4H4zM4 13h10M4 18.5h10M18 13v5.5M15.8 16.4 18 18.6l2.2-2.2",
        Sign::Usage => "M5.6 18.4a9 9 0 1 1 12.8 0M12 12l4-4",
        Sign::Back => "m14.5 5.5-6.5 6.5 6.5 6.5",
        Sign::Send => "M12 19V5.5M6 11.5l6-6 6 6",
        Sign::Stop => "M7 7h10v10H7z",
        Sign::Find => "M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM15.8 15.8 20 20",
    };
    let path = build_path_from_segs(&parse_svg_segments(d), (0.0, 0.0, 24.0, 24.0), r);
    c.stroke_path(&path, ink, 1.75 * r.w / 24.0);
}

/// A ring that is `part` full from the top, clockwise.
pub fn ring(c: &mut dyn Canvas, r: Rect, part: f32, track: Color, ink: Color) {
    let (x, y, radius) = (r.x + r.w / 2.0, r.y + r.h / 2.0, r.w / 2.0 - 3.0);
    let mut arc = |part: f32, ink: Color| {
        let steps = (part * 72.0).ceil().max(1.0) as usize;
        let mut path = Path::new();
        for i in 0..=steps {
            let a = part * std::f32::consts::TAU * i as f32 / steps as f32;
            let (px, py) = (x + radius * a.sin(), y - radius * a.cos());
            if i == 0 { path.move_to(px, py) } else { path.line_to(px, py) };
        }
        c.stroke_path(&path, ink, 5.0);
    };
    arc(1.0, track);
    arc(part.clamp(0.02, 1.0), ink);
}
