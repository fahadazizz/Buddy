//! Drawing for Buddy's own windows, with Windows' drawing engines (Direct2D
//! and DirectWrite) into a picture with transparency. Lengths are in
//! logical pixels; `scale` turns them into real ones, so text and edges stay
//! sharp on any monitor.

use std::collections::HashMap;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_HIT_TEST_METRICS, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::core::{BOOL, HSTRING, Result, w};
use windows_numerics::Vector2;

/// A color with its opacity, 0 to 1 each.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    /// From "0xRRGGBB".
    pub const fn rgb(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as f32 / 255.0,
            g: ((hex >> 8) & 0xff) as f32 / 255.0,
            b: (hex & 0xff) as f32 / 255.0,
            a: 1.0,
        }
    }
    /// This color, `a` times as opaque.
    pub const fn fade(self, a: f32) -> Self {
        Self {
            a: self.a * a,
            ..self
        }
    }
    /// Between this color (0) and `other` (1).
    pub fn mix(self, other: Self, t: f32) -> Self {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Self {
            r: m(self.r, other.r),
            g: m(self.g, other.g),
            b: m(self.b, other.b),
            a: m(self.a, other.a),
        }
    }
}

/// A box in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
    pub fn holds(self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    /// Smaller by `dx` and `dy` on each side.
    pub fn inset(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            w: (self.w - 2.0 * dx).max(0.0),
            h: (self.h - 2.0 * dy).max(0.0),
        }
    }
    pub fn overlap(self, o: Self) -> Self {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Self {
            x,
            y,
            w: (self.right().min(o.right()) - x).max(0.0),
            h: (self.bottom().min(o.bottom()) - y).max(0.0),
        }
    }
}

/// A closed outline of curves: where it starts, and each curve's two handles
/// and end.
#[derive(Debug, Clone, PartialEq)]
pub struct Curves {
    pub start: (f32, f32),
    pub to: Vec<[(f32, f32); 3]>,
}

impl Curves {
    pub fn circle(x: f32, y: f32, r: f32) -> Self {
        // How long the handles are for a quarter of a circle.
        let k = r * 0.552_285;
        Self {
            start: (x + r, y),
            to: vec![
                [(x + r, y + k), (x + k, y + r), (x, y + r)],
                [(x - k, y + r), (x - r, y + k), (x - r, y)],
                [(x - r, y - k), (x - k, y - r), (x, y - r)],
                [(x + k, y - r), (x + r, y - k), (x + r, y)],
            ],
        }
    }
}

/// Colors running from one point to another.
#[derive(Debug, Clone, PartialEq)]
pub struct Paint {
    pub from: (f32, f32),
    pub to: (f32, f32),
    /// Each color and where it is, 0 to 1.
    pub stops: Vec<(f32, Color)>,
}

/// The typeface a text is set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Text,
    /// Windows' own symbols.
    Icons,
    /// Fixed width.
    Code,
}

/// How a text is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    pub face: Face,
    pub size: f32,
    /// 400 regular, 600 semibold, 700 bold.
    pub weight: u16,
    /// Breaks into lines; otherwise one line, cut with "…".
    pub wrap: bool,
}

impl Style {
    pub const fn new(size: f32) -> Self {
        Self {
            face: Face::Text,
            size,
            weight: 400,
            wrap: false,
        }
    }
    pub const fn icon(size: f32) -> Self {
        Self {
            face: Face::Icons,
            ..Self::new(size)
        }
    }
    pub const fn weight(self, weight: u16) -> Self {
        Self { weight, ..self }
    }
    pub const fn code(self) -> Self {
        Self {
            face: Face::Code,
            ..self
        }
    }
    pub const fn wrapped(self) -> Self {
        Self { wrap: true, ..self }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("can't draw: {0}")]
pub struct CanvasError(#[from] windows::core::Error);

/// A memory picture Direct2D draws into and a layered window shows.
struct Bitmap {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Bitmap {
    fn new(w: i32, h: i32) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negative: the first row is the top one.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: `info` describes a 32-bit picture and outlives the call;
        // `bits` receives memory that lives as long as the bitmap, which is
        // deleted in Drop, after being taken out of the device context.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e);
                }
            };
            let old = SelectObject(dc, HGDIOBJ(bitmap.0));
            Ok(Self {
                dc,
                bitmap,
                old,
                bits: bits.cast(),
                w,
                h,
            })
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: these are this value's own; the old object goes back first.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

type FormatKey = (Face, u32, u16, bool);

/// A picture being drawn. Belongs to one thread.
pub struct Canvas {
    target: ID2D1DCRenderTarget,
    write: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    bitmap: Bitmap,
    scale: f32,
    text_face: &'static str,
    icon_face: &'static str,
    clips: u32,
}

impl std::fmt::Debug for Canvas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Canvas")
            .field("w", &self.bitmap.w)
            .field("h", &self.bitmap.h)
            .field("scale", &self.scale)
            .finish()
    }
}

impl Canvas {
    /// A picture of `w` by `h` logical pixels.
    pub fn new(w: f32, h: f32, scale: f32) -> std::result::Result<Self, CanvasError> {
        // SAFETY: plain factory and object creation; every pointer is to a
        // local that outlives its call.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let target = factory.CreateDCRenderTarget(&props)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            let mut c = Self {
                text_face: first_font(&write, &["Segoe UI Variable Text", "Segoe UI"]),
                icon_face: first_font(&write, &["Segoe Fluent Icons", "Segoe MDL2 Assets"]),
                target,
                write,
                brush,
                formats: HashMap::new(),
                bitmap: Bitmap::new(px(w, scale), px(h, scale))?,
                scale,
                clips: 0,
            };
            c.resize(w, h, scale)?;
            Ok(c)
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Makes room for `w` by `h` logical pixels at `scale`.
    pub fn resize(&mut self, w: f32, h: f32, scale: f32) -> std::result::Result<(), CanvasError> {
        let (pw, ph) = (px(w, scale), px(h, scale));
        if (pw, ph) != (self.bitmap.w, self.bitmap.h) {
            self.bitmap = Bitmap::new(pw, ph)?;
        }
        self.scale = scale;
        // SAFETY: the target is this value's own.
        unsafe { self.target.SetDpi(96.0 * scale, 96.0 * scale) };
        Ok(())
    }

    /// Draws one picture: everything transparent, then what `f` draws.
    pub fn draw(&mut self, f: impl FnOnce(&mut Self)) -> std::result::Result<(), CanvasError> {
        let all = RECT {
            left: 0,
            top: 0,
            right: self.bitmap.w,
            bottom: self.bitmap.h,
        };
        // SAFETY: the target draws into this value's own bitmap, which stays
        // selected in its device context until EndDraw.
        unsafe {
            self.target.BindDC(self.bitmap.dc, &all)?;
            self.target.BeginDraw();
            self.target
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.target.Clear(Some(&D2D1_COLOR_F::default()));
        }
        f(self);
        while self.clips > 0 {
            self.unclip();
        }
        // SAFETY: ends the BeginDraw above.
        unsafe {
            self.target.EndDraw(None, None)?;
            let _ = GdiFlush();
        }
        Ok(())
    }

    /// The picture so far: width, height and pixels (blue, green, red,
    /// opacity; colors already multiplied by the opacity).
    pub fn pixels(&self) -> (u32, u32, Vec<u8>) {
        let n = self.bitmap.w as usize * self.bitmap.h as usize * 4;
        // SAFETY: the bitmap's memory holds exactly `w * h` 32-bit pixels,
        // lives as long as `self.bitmap`, and nothing draws meanwhile.
        let bytes = unsafe { std::slice::from_raw_parts(self.bitmap.bits, n) }.to_vec();
        (self.bitmap.w as u32, self.bitmap.h as u32, bytes)
    }

    pub(crate) fn dc(&self) -> HDC {
        self.bitmap.dc
    }

    pub(crate) fn size_px(&self) -> (i32, i32) {
        (self.bitmap.w, self.bitmap.h)
    }

    fn paint(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: sets the color of this value's own brush.
        unsafe {
            self.brush.SetColor(&D2D1_COLOR_F {
                r: c.r,
                g: c.g,
                b: c.b,
                a: c.a.clamp(0.0, 1.0),
            });
        }
        &self.brush
    }

    pub fn fill(&self, a: Area, radius: f32, c: Color) {
        if c.a <= 0.0 || a.w <= 0.0 || a.h <= 0.0 {
            return;
        }
        let r = rounded(a, radius);
        // SAFETY: draws into this value's own target; `r` outlives the call.
        unsafe { self.target.FillRoundedRectangle(&r, self.paint(c)) };
    }

    /// Fills an outline drawn elsewhere, `k` times as big and moved by `at`,
    /// with its colors. One that can't be made is left out.
    pub fn shape(&self, o: &Curves, at: (f32, f32), k: f32, p: &Paint, opacity: f32) {
        let v = |(x, y): (f32, f32)| Vector2 {
            x: at.0 + x * k,
            y: at.1 + y * k,
        };
        let stops: Vec<D2D1_GRADIENT_STOP> = p
            .stops
            .iter()
            .map(|(position, c)| D2D1_GRADIENT_STOP {
                position: *position,
                color: D2D1_COLOR_F {
                    r: c.r,
                    g: c.g,
                    b: c.b,
                    a: c.a * opacity.clamp(0.0, 1.0),
                },
            })
            .collect();
        // SAFETY: everything is made by this value's own target and factory,
        // used on this thread, and dropped here; every pointer is to a local
        // that outlives its call.
        let drawn = unsafe {
            (|| -> Result<()> {
                let path = self.target.GetFactory()?.CreatePathGeometry()?;
                let sink = path.Open()?;
                sink.BeginFigure(v(o.start), D2D1_FIGURE_BEGIN_FILLED);
                for [a, b, c] in &o.to {
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: v(*a),
                        point2: v(*b),
                        point3: v(*c),
                    });
                }
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                sink.Close()?;
                let colors = self.target.CreateGradientStopCollection(
                    &stops,
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                )?;
                let brush = self.target.CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: v(p.from),
                        endPoint: v(p.to),
                    },
                    None,
                    &colors,
                )?;
                self.target.FillGeometry(&path, &brush, None);
                Ok(())
            })()
        };
        if let Err(e) = drawn {
            tracing::debug!("a shape wasn't drawn: {e}");
        }
    }

    /// A line around `a`, inside it.
    pub fn outline(&self, a: Area, radius: f32, width: f32, c: Color) {
        if c.a <= 0.0 || a.w <= width || a.h <= width {
            return;
        }
        let r = rounded(a.inset(width / 2.0, width / 2.0), radius - width / 2.0);
        // SAFETY: as in `fill`.
        unsafe {
            self.target
                .DrawRoundedRectangle(&r, self.paint(c), width, None::<&ID2D1StrokeStyle>);
        }
    }

    pub fn dot(&self, x: f32, y: f32, radius: f32, c: Color) {
        let e = D2D1_ELLIPSE {
            point: Vector2 { x, y },
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: as in `fill`.
        unsafe { self.target.FillEllipse(&e, self.paint(c)) };
    }

    pub fn ring(&self, x: f32, y: f32, radius: f32, width: f32, c: Color) {
        let e = D2D1_ELLIPSE {
            point: Vector2 { x, y },
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: as in `fill`.
        unsafe {
            self.target
                .DrawEllipse(&e, self.paint(c), width, None::<&ID2D1StrokeStyle>);
        }
    }

    pub fn line(&self, from: (f32, f32), to: (f32, f32), width: f32, c: Color) {
        // SAFETY: as in `fill`.
        unsafe {
            self.target.DrawLine(
                Vector2 {
                    x: from.0,
                    y: from.1,
                },
                Vector2 { x: to.0, y: to.1 },
                self.paint(c),
                width,
                None::<&ID2D1StrokeStyle>,
            );
        }
    }

    /// A soft shadow under a box: thin layers, each larger and fainter.
    pub fn shadow(&self, a: Area, radius: f32, reach: f32, strength: f32) {
        let layers = (reach as i32).clamp(1, 24);
        for i in 0..layers {
            let out = reach * (i + 1) as f32 / layers as f32;
            let near = 1.0 - i as f32 / layers as f32;
            let c = Color::rgb(0).fade(strength * near * near / layers as f32 * 2.4);
            self.fill(
                Area::new(
                    a.x - out,
                    a.y - out * 0.55,
                    a.w + 2.0 * out,
                    a.h + 1.7 * out,
                ),
                radius + out,
                c,
            );
        }
    }

    /// Nothing drawn until [`unclip`](Self::unclip) shows outside `a`.
    pub fn clip(&mut self, a: Area) {
        let r = D2D_RECT_F {
            left: a.x,
            top: a.y,
            right: a.right(),
            bottom: a.bottom(),
        };
        // SAFETY: paired with PopAxisAlignedClip through `clips`.
        unsafe {
            self.target
                .PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        self.clips += 1;
    }

    pub fn unclip(&mut self) {
        if self.clips > 0 {
            self.clips -= 1;
            // SAFETY: undoes one PushAxisAlignedClip.
            unsafe {
                self.target.PopAxisAlignedClip();
            }
        }
    }

    fn format(&mut self, s: Style) -> Result<IDWriteTextFormat> {
        let key = (s.face, s.size.to_bits(), s.weight, s.wrap);
        if let Some(f) = self.formats.get(&key) {
            return Ok(f.clone());
        }
        let face = HSTRING::from(match s.face {
            Face::Text => self.text_face,
            Face::Icons => self.icon_face,
            Face::Code => "Consolas",
        });
        // SAFETY: strings and structs outlive their calls.
        let f = unsafe {
            let f = self.write.CreateTextFormat(
                &face,
                None,
                DWRITE_FONT_WEIGHT(i32::from(s.weight)),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                s.size,
                w!("en-us"),
            )?;
            if s.wrap {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            } else {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            }
            let sign = self.write.CreateEllipsisTrimmingSign(&f)?;
            f.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                },
                &sign,
            )?;
            f
        };
        self.formats.insert(key, f.clone());
        Ok(f)
    }

    fn layout(&mut self, text: &str, s: Style, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let f = self.format(s)?;
        let t: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: the text outlives the call.
        unsafe { self.write.CreateTextLayout(&t, &f, w.max(0.0), h.max(0.0)) }
    }

    /// The width and height of `text`, at most `within` wide.
    pub fn measure(&mut self, text: &str, s: Style, within: f32) -> (f32, f32) {
        let Ok(l) = self.layout(text, s, within, 1.0e5) else {
            return (0.0, s.size * 1.3);
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `m` outlives the call.
        let _ = unsafe { l.GetMetrics(&mut m) };
        (m.widthIncludingTrailingWhitespace, m.height)
    }

    /// `text` in `a`, from its top left; what doesn't fit is cut.
    pub fn text(&mut self, text: &str, a: Area, s: Style, c: Color) {
        if text.is_empty() || c.a <= 0.0 || a.w <= 0.0 {
            return;
        }
        let Ok(l) = self.layout(text, s, a.w, a.h) else {
            return;
        };
        // SAFETY: draws into this value's own target.
        unsafe {
            self.target.DrawTextLayout(
                Vector2 { x: a.x, y: a.y },
                &l,
                self.paint(c),
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    /// One line of `text`, up and down in the middle of `a`. `align`: 0
    /// left, 0.5 middle, 1 right.
    pub fn label(&mut self, text: &str, a: Area, align: f32, s: Style, c: Color) {
        let (w, h) = self.measure(text, s, 1.0e5);
        let x = if w >= a.w {
            a.x
        } else {
            a.x + (a.w - w) * align
        };
        self.text(
            text,
            Area::new(x, a.y + (a.h - h) / 2.0, a.right() - x, h + 1.0),
            s,
            c,
        );
    }

    /// Where the character at UTF-16 position `at` of a one-line text
    /// begins, from the text's left edge.
    pub fn x_of(&mut self, text: &str, s: Style, at: usize) -> f32 {
        let Ok(l) = self.layout(text, s, 1.0e5, 1.0e3) else {
            return 0.0;
        };
        let (mut x, mut y) = (0.0, 0.0);
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: the out values outlive the call.
        let _ = unsafe { l.HitTestTextPosition(at as u32, false, &mut x, &mut y, &mut m) };
        x
    }

    /// The UTF-16 position in a one-line text nearest to `x`.
    pub fn position_at(&mut self, text: &str, s: Style, x: f32) -> usize {
        let Ok(l) = self.layout(text, s, 1.0e5, 1.0e3) else {
            return 0;
        };
        let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        // SAFETY: the out values outlive the call.
        let _ = unsafe { l.HitTestPoint(x, 1.0, &mut trailing, &mut inside, &mut m) };
        (m.textPosition + if trailing.as_bool() { m.length } else { 0 }) as usize
    }
}

fn px(v: f32, scale: f32) -> i32 {
    ((v * scale).ceil() as i32).max(1)
}

fn rounded(a: Area, radius: f32) -> D2D1_ROUNDED_RECT {
    let r = radius.min(a.w / 2.0).min(a.h / 2.0).max(0.0);
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: a.x,
            top: a.y,
            right: a.right(),
            bottom: a.bottom(),
        },
        radiusX: r,
        radiusY: r,
    }
}

/// The first of these fonts this PC has (the last one, if none).
fn first_font(write: &IDWriteFactory, names: &[&'static str]) -> &'static str {
    let mut fonts = None;
    // SAFETY: the out values outlive their calls.
    unsafe {
        if write.GetSystemFontCollection(&mut fonts, false).is_ok()
            && let Some(fonts) = fonts
        {
            for n in names {
                let (mut i, mut there) = (0, BOOL(0));
                if fonts
                    .FindFamilyName(&HSTRING::from(*n), &mut i, &mut there)
                    .is_ok()
                    && there.as_bool()
                {
                    return n;
                }
            }
        }
    }
    names.last().copied().unwrap_or("Segoe UI")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_with_transparency_and_sets_text() {
        let mut c = Canvas::new(120.0, 40.0, 1.5).unwrap();
        c.draw(|c| {
            c.fill(Area::new(10.0, 10.0, 40.0, 20.0), 4.0, Color::rgb(0x3366ff));
            c.label(
                "Buddy",
                Area::new(60.0, 0.0, 60.0, 40.0),
                0.0,
                Style::new(14.0),
                Color::rgb(0xffffff),
            );
        })
        .unwrap();
        let (w, h, p) = c.pixels();
        assert_eq!((w, h), (180, 60));
        let at = |x: usize, y: usize| &p[(y * w as usize + x) * 4..][..4];
        assert_eq!(at(1, 1), [0, 0, 0, 0], "transparent outside");
        assert_eq!(at(45, 30), [255, 102, 51, 255], "blue, green, red, opacity");
        let ink = (90..180).any(|x| (0..60).any(|y| at(x, y)[3] > 200));
        assert!(ink, "the text was drawn");
        let s = Style::new(14.0);
        let wide = c.measure("Buddy", s, 1000.0).0;
        assert!((20.0..60.0).contains(&wide), "{wide}");
        assert_eq!(c.position_at("Buddy", s, 0.0), 0);
        assert_eq!(c.position_at("Buddy", s, 500.0), 5);
        let x = c.x_of("Buddy", s, 2);
        assert_eq!(c.position_at("Buddy", s, x + 0.5), 2);
    }
}
