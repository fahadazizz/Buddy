//! Buddy's logo, drawn from the one file it is designed in
//! (assets/logo.svg): a pointing hand with its arm around you.

use std::sync::LazyLock;

use buddy_win::canvas::{Canvas, Color, Curves, Paint};

const SVG: &str = include_str!("../../../assets/logo.svg");
/// The side of the picture the file is drawn in.
pub const SIDE: f32 = 64.0;

struct Logo {
    hand: Curves,
    hand_paint: Paint,
    heart_paint: Paint,
    /// The middle and radius of the circle.
    heart: (f32, f32, f32),
}

static LOGO: LazyLock<Logo> = LazyLock::new(|| read(SVG).expect("a test reads the logo"));

/// How the heart is drawn: the logo's own colors, or Buddy's mood.
#[derive(Debug, Clone, Copy)]
pub struct Heart {
    pub color: Option<Color>,
    /// Its size, 1 being the logo's own.
    pub size: f32,
}

impl Default for Heart {
    fn default() -> Self {
        Self {
            color: None,
            size: 1.0,
        }
    }
}

/// Where the heart is when the logo is `side` big with its corner at `x`, `y`:
/// its middle and radius.
pub fn heart(x: f32, y: f32, side: f32) -> (f32, f32, f32) {
    let (k, (cx, cy, r)) = (side / SIDE, LOGO.heart);
    (x + cx * k, y + cy * k, r * k)
}

/// Draws the logo `side` big with its corner at `x`, `y`.
pub fn draw(c: &Canvas, x: f32, y: f32, side: f32, h: Heart, opacity: f32) {
    let k = side / SIDE;
    let l = &*LOGO;
    c.shape(&l.hand, (x, y), k, &l.hand_paint, opacity);
    let (cx, cy, r) = l.heart;
    let circle = Curves::circle(cx, cy, r * h.size);
    match h.color {
        None => c.shape(&circle, (x, y), k, &l.heart_paint, opacity),
        Some(m) => {
            let p = Paint {
                stops: vec![(0.0, m.mix(Color::rgb(0xffffff), 0.35)), (1.0, m)],
                ..l.heart_paint.clone()
            };
            c.shape(&circle, (x, y), k, &p, opacity);
        }
    }
}

/// The value of `name` in a tag's text.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let from = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    tag[from..].split('"').next()
}

fn number(tag: &str, name: &str) -> Option<f32> {
    attr(tag, name)?.parse().ok()
}

/// The text of the tag that starts with `start`, up to where it closes.
fn tag<'a>(svg: &'a str, start: &str, end: &str) -> Option<&'a str> {
    svg[svg.find(start)?..].split(end).next()
}

fn color(hex: &str) -> Option<Color> {
    u32::from_str_radix(hex.strip_prefix('#')?, 16)
        .ok()
        .map(Color::rgb)
}

fn paint(svg: &str, id: &str) -> Option<Paint> {
    let g = tag(
        svg,
        &format!("<linearGradient id=\"{id}\""),
        "</linearGradient>",
    )?;
    Some(Paint {
        from: (number(g, "x1")?, number(g, "y1")?),
        to: (number(g, "x2")?, number(g, "y2")?),
        stops: g
            .split("<stop")
            .skip(1)
            .map(|s| Some((number(s, "offset")?, color(attr(s, "stop-color")?)?)))
            .collect::<Option<_>>()?,
    })
}

/// "M x y C x y x y x y … Z", absolute.
fn curves(d: &str) -> Option<Curves> {
    let d = d.strip_prefix('M')?.strip_suffix('Z')?;
    let mut parts = d.split('C').map(|p| {
        p.split_whitespace()
            .map(|n| n.parse().ok())
            .collect::<Option<Vec<f32>>>()
    });
    let start = parts.next()??;
    Some(Curves {
        start: (*start.first()?, *start.get(1)?),
        to: parts
            .map(|p| match p?[..] {
                [a, b, c, d, e, f] => Some([(a, b), (c, d), (e, f)]),
                _ => None,
            })
            .collect::<Option<_>>()?,
    })
}

fn read(svg: &str) -> Option<Logo> {
    let circle = tag(svg, "<circle", "/>")?;
    Some(Logo {
        hand: curves(attr(tag(svg, "<path", "/>")?, "d")?)?,
        hand_paint: paint(svg, "hand")?,
        heart_paint: paint(svg, "heart")?,
        heart: (
            number(circle, "cx")?,
            number(circle, "cy")?,
            number(circle, "r")?,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_is_read_whole() {
        let l = read(SVG).expect("readable");
        assert!(l.hand.to.len() >= 6 && l.hand_paint.stops.len() == 3);
        assert_eq!(l.heart_paint.stops.len(), 2);
        assert!(l.heart.2 > 5.0);
    }

    /// Writes the logo as Windows' icon file, and pictures to look at:
    /// LOGO=<folder> cargo test -p buddy-ui --lib -- --ignored logo
    #[test]
    #[ignore = "writes files"]
    fn write_the_icon() {
        let dir = std::path::PathBuf::from(std::env::var("LOGO").expect("LOGO names a folder"));
        let picture = |side: u32| {
            let mut c = Canvas::new(side as f32, side as f32, 1.0).unwrap();
            c.draw(|c| draw(c, 0.0, 0.0, side as f32, Heart::default(), 1.0))
                .unwrap();
            // Colors as they are, not multiplied by the opacity.
            let (w, h, mut p) = c.pixels();
            assert_eq!((w, h), (side, side));
            for x in p.as_chunks_mut::<4>().0.iter_mut().filter(|x| x[3] > 0) {
                for i in 0..3 {
                    x[i] = (u32::from(x[i]) * 255 / u32::from(x[3])).min(255) as u8;
                }
            }
            p
        };
        let png = |side: u32, p: &[u8]| {
            let mut rgba = p.to_vec();
            for x in rgba.as_chunks_mut::<4>().0 {
                x.swap(0, 2);
            }
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_raw(side, side, rgba)
                .unwrap()
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            out.into_inner()
        };
        // Small ones as plain pictures, which every program can read.
        let bitmap = |side: u32, p: &[u8]| {
            let mut b = Vec::new();
            for n in [40, side, side * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0u32] {
                b.extend(n.to_le_bytes());
            }
            for row in p.chunks_exact(side as usize * 4).rev() {
                b.extend(row);
            }
            b.extend(vec![0; (side.div_ceil(32) * 4 * side) as usize]);
            b
        };
        let all: Vec<(u32, Vec<u8>)> = [16, 20, 24, 32, 40, 48, 64, 256]
            .into_iter()
            .map(|side| {
                let p = picture(side);
                let data = if side == 256 {
                    png(side, &p)
                } else {
                    bitmap(side, &p)
                };
                (side, data)
            })
            .collect();
        let mut ico: Vec<u8> = [0u16, 1, all.len() as u16]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        let mut at = 6 + 16 * all.len() as u32;
        for (side, data) in &all {
            ico.extend([*side as u8, *side as u8, 0, 0, 1, 0, 32, 0]);
            ico.extend((data.len() as u32).to_le_bytes());
            ico.extend(at.to_le_bytes());
            at += data.len() as u32;
        }
        for (_, data) in &all {
            ico.extend(data);
        }
        std::fs::write(dir.join("buddy.ico"), ico).unwrap();
        for side in [512, 48, 16] {
            std::fs::write(
                dir.join(format!("logo-{side}.png")),
                png(side, &picture(side)),
            )
            .unwrap();
        }
    }
}
