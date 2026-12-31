//! Zeichnet die Dreiecke von egui auf der CPU, ganz ohne Grafiktreiber.
use std::collections::HashMap;

use egui::{ClippedPrimitive, Color32, ImageData, TextureId, TexturesDelta, epaint::{ImageDelta, Mesh, Primitive, Vertex}};

struct Texture {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

#[derive(Default)]
pub struct Raster {
    textures: HashMap<TextureId, Texture>,
}

/// Bildspeicher im Format 0x00RRGGBB.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

/// Waagerechter Streifen des Bildes, den ein Thread allein bemalt.
struct Band<'a> {
    pixels: &'a mut [u32],
    width: usize,
    top: usize,
}

/// Sichtbarer Ausschnitt in Pixeln, Ende exklusiv.
#[derive(Clone, Copy)]
struct Clip {
    x: [i64; 2],
    y: [i64; 2],
}

impl Raster {
    pub fn paint(&mut self, canvas: &mut Canvas<'_>, background: Color32, scale: f32, mut textures: TexturesDelta, primitives: &[ClippedPrimitive]) {
        for (id, deltas) in std::mem::take(&mut textures.set) {
            for delta in deltas {
                self.upload(id, &delta);
            }
        }
        let background = pack([background.r(), background.g(), background.b(), 255].map(u32::from));
        let (width, rows) = (canvas.width, canvas.height.div_ceil(BANDS).max(1));
        std::thread::scope(|scope| {
            for (i, pixels) in canvas.pixels.chunks_mut((width * rows).max(1)).enumerate() {
                let raster = &*self;
                scope.spawn(move || raster.paint_band(Band { pixels, width, top: i * rows }, background, scale, primitives));
            }
        });
        for id in std::mem::take(&mut textures.free) {
            self.textures.remove(&id);
        }
    }

    fn paint_band(&self, mut band: Band<'_>, background: u32, scale: f32, primitives: &[ClippedPrimitive]) {
        band.pixels.fill(background);
        let (top, bottom) = (band.top as i64, (band.top + band.pixels.len() / band.width.max(1)) as i64);
        for ClippedPrimitive { clip_rect, primitive } in primitives {
            let Primitive::Mesh(mesh) = primitive else { continue };
            let Some(texture) = self.textures.get(&mesh.texture_id) else { continue };
            let pixel = |v: f32| (v * scale).round() as i64;
            let clip = Clip {
                x: [clip_rect.min.x, clip_rect.max.x].map(|x| pixel(x).clamp(0, band.width as i64)),
                y: [clip_rect.min.y, clip_rect.max.y].map(|y| pixel(y).clamp(top, bottom)),
            };
            if clip.y[0] < clip.y[1] {
                draw(&mut band, clip, scale, texture, mesh);
            }
        }
    }

    fn upload(&mut self, id: TextureId, delta: &ImageDelta) {
        let ImageData::Color(image) = &delta.image;
        let Some([x, y]) = delta.pos else {
            self.textures.insert(id, Texture { size: image.resolution(), pixels: image.pixels().to_vec() });
            return;
        };
        let Some(texture) = self.textures.get_mut(&id) else { return };
        for (row, source) in image.pixels().chunks_exact(image.resolution()[0].max(1)).enumerate() {
            let start = (y + row) * texture.size[0] + x;
            if let Some(target) = texture.pixels.get_mut(start..start + source.len()) {
                target.copy_from_slice(source);
            }
        }
    }
}

fn draw(band: &mut Band<'_>, clip: Clip, scale: f32, texture: &Texture, mesh: &Mesh) {
    for triangle in mesh.indices.chunks_exact(3) {
        if let [Some(a), Some(b), Some(c)] = [0, 1, 2].map(|i| mesh.vertices.get(triangle[i] as usize)) {
            fill(band, clip, scale, texture, [a, b, c]);
        }
    }
}

const BANDS: usize = 4;
/// Unterteilung eines Pixels. Ganze Zahlen, damit sich Nachbardreiecke nie überlappen oder Lücken lassen.
const SUB: i64 = 256;

fn ceil_div(a: i64, b: i64) -> i64 {
    a.div_euclid(b) + i64::from(a.rem_euclid(b) != 0)
}

fn fill(band: &mut Band<'_>, clip: Clip, scale: f32, texture: &Texture, mut v: [&Vertex; 3]) {
    let fixed = |v: &Vertex| [v.pos.x, v.pos.y].map(|p| ((p * scale).clamp(-1e6, 1e6) * SUB as f32).round() as i64);
    let mut p = v.map(fixed);
    let area = |p: [[i64; 2]; 3]| (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
    if area(p) < 0 {
        p.swap(1, 2);
        v.swap(1, 2);
    }
    let area = area(p);
    if area == 0 {
        return;
    }
    let row = |y: i64| ceil_div(y - SUB / 2, SUB);
    let [y0, y1, y2] = p.map(|p| p[1]);
    let top = row(y0.min(y1).min(y2)).max(clip.y[0]);
    let bottom = row(y0.max(y1).max(y2)).min(clip.y[1]);
    if top >= bottom {
        return;
    }

    // Verlauf eines Werts über das Dreieck: [am Punkt p0, pro Pixel in x, pro Pixel in y].
    let edge = |i: usize| [(p[i][0] - p[0][0]) as f32 / SUB as f32, (p[i][1] - p[0][1]) as f32 / SUB as f32];
    let (e1, e2) = (edge(1), edge(2));
    let inverse = (SUB * SUB) as f32 / area as f32;
    let slope = |a: f32, b: f32, c: f32| [a, ((b - a) * e2[1] - (c - a) * e1[1]) * inverse, ((c - a) * e1[0] - (b - a) * e2[0]) * inverse];

    let sample = |u: f32, w: f32| {
        let x = ((u * texture.size[0] as f32) as usize).min(texture.size[0] - 1);
        let y = ((w * texture.size[1] as f32) as usize).min(texture.size[1] - 1);
        texture.pixels[y * texture.size[0] + x].to_array().map(u32::from)
    };
    let flat_uv = v[0].uv == v[1].uv && v[0].uv == v[2].uv;
    let flat_color = v[0].color == v[1].color && v[0].color == v[2].color;
    let texel = sample(v[0].uv.x, v[0].uv.y);
    let tint = v[0].color.to_array().map(u32::from);
    let colors = v.map(|v| v.color.to_array().map(f32::from));
    let color = [0, 1, 2, 3].map(|c| slope(colors[0][c], colors[1][c], colors[2][c]));
    let uv = [slope(v[0].uv.x, v[1].uv.x, v[2].uv.x), slope(v[0].uv.y, v[1].uv.y, v[2].uv.y)];

    for y in top..bottom {
        let center = y * SUB + SUB / 2;
        let [mut left, mut right] = clip.x;
        for i in 0..3 {
            let ([px, py], [qx, qy]) = (p[i], p[(i + 1) % 3]);
            let (dx, dy) = (qx - px, qy - py);
            let k = dx * (center - py) + (px - SUB / 2) * dy;
            // Linke Kanten gehören zum Dreieck, rechte zum Nachbarn: jeder Pixel wird genau einmal gemalt.
            if dy > 0 {
                right = right.min(ceil_div(k, SUB * dy));
            } else if dy < 0 {
                left = left.max(ceil_div(-k, SUB * -dy));
            }
        }
        if left >= right {
            continue;
        }
        let start = (y as usize - band.top) * band.width;
        let line = &mut band.pixels[start + left as usize..start + right as usize];
        if flat_uv && flat_color {
            let source = multiply(texel, tint);
            if source[3] == 255 {
                line.fill(pack(source));
            } else if source != [0; 4] {
                line.iter_mut().for_each(|pixel| *pixel = blend(*pixel, source));
            }
            continue;
        }
        let from = [left as f32 + 0.5 - p[0][0] as f32 / SUB as f32, y as f32 + 0.5 - p[0][1] as f32 / SUB as f32];
        let at = |s: [f32; 3], i: usize| s[0] + s[1] * (from[0] + i as f32) + s[2] * from[1];
        for (i, pixel) in line.iter_mut().enumerate() {
            let texel = if flat_uv { texel } else { sample(at(uv[0], i), at(uv[1], i)) };
            if texel == [0; 4] {
                continue;
            }
            // `as u8` begrenzt auf 0..=255.
            let tint = if flat_color { tint } else { color.map(|c| u32::from((at(c, i) + 0.5) as u8)) };
            *pixel = blend(*pixel, multiply(texel, tint));
        }
    }
}

fn multiply(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [0, 1, 2, 3].map(|i| (a[i] * b[i] + 127) / 255)
}

/// Farben sind bei egui bereits mit Alpha multipliziert. Rot und Blau werden zusammen in einer Zahl gerechnet.
fn blend(below: u32, source: [u32; 4]) -> u32 {
    let rest = 255 - source[3];
    if source[0].max(source[1]).max(source[2]) > source[3] {
        // Additive Farbe: hier kann die Summe über 255 steigen.
        let mix = |shift: u32, s: u32| (s + ((below >> shift & 255) * rest + 127) / 255).min(255);
        return pack([mix(16, source[0]), mix(8, source[1]), mix(0, source[2]), 255]);
    }
    let scaled = |lanes: u32| {
        let t = lanes * rest + 0x80_00_80;
        ((t + (t >> 8 & 0xff_00_ff)) >> 8) & 0xff_00_ff
    };
    pack(source) + scaled(below & 0xff_00_ff) + (scaled(below >> 8 & 0xff) << 8)
}

fn pack([r, g, b, _]: [u32; 4]) -> u32 {
    r << 16 | g << 8 | b
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    fn render(mesh: Mesh, clip: Rect) -> Vec<u32> {
        let mut raster = Raster::default();
        raster.textures.insert(TextureId::default(), Texture { size: [2, 1], pixels: vec![Color32::WHITE, Color32::TRANSPARENT] });
        let mut pixels = vec![0; 32 * 32];
        let mut canvas = Canvas { pixels: &mut pixels, width: 32, height: 32 };
        raster.paint(&mut canvas, Color32::BLACK, 1.0, TexturesDelta::default(), &[ClippedPrimitive { clip_rect: clip, primitive: Primitive::Mesh(mesh) }]);
        pixels
    }

    #[test]
    fn neighbouring_triangles_never_overlap_or_leave_gaps() {
        // Halbtransparenter Fächer: doppelt gemalte Pixel wären heller, Lücken schwarz.
        let mut mesh = Mesh::default();
        let color = Color32::from_white_alpha(100);
        mesh.colored_vertex(pos2(15.3, 16.7), color);
        for i in 0..=11 {
            mesh.colored_vertex(pos2(15.3, 16.7) + egui::Vec2::angled(i as f32 / 11.0 * std::f32::consts::TAU) * 60.0, color);
        }
        (1..=11).for_each(|i| mesh.add_triangle(0, i, i + 1));
        let pixels = render(mesh, Rect::EVERYTHING);
        assert!(pixels.iter().all(|&p| p == 0x64_64_64), "{:x?}", &pixels[..8]);
    }

    #[test]
    fn clip_texture_and_gradient() {
        let mut mesh = Mesh::default();
        mesh.add_rect_with_uv(Rect::from_min_size(pos2(0.0, 0.0), vec2(32.0, 32.0)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::RED);
        let pixels = render(mesh, Rect::from_min_max(pos2(4.0, 4.0), pos2(99.0, 99.0)));
        assert_eq!([pixels[0], pixels[4 * 32 + 4], pixels[4 * 32 + 15], pixels[4 * 32 + 16]], [0, 0xff_00_00, 0xff_00_00, 0]);

        let mut mesh = Mesh::default();
        for (x, y, color) in [(0.0, 0.0, Color32::BLACK), (32.0, 0.0, Color32::WHITE), (0.0, 32.0, Color32::BLACK), (32.0, 32.0, Color32::WHITE)] {
            mesh.colored_vertex(pos2(x, y), color);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(2, 1, 3);
        let pixels = render(mesh, Rect::EVERYTHING);
        assert!((0..32).all(|y| (pixels[y * 32 + 16] & 255).abs_diff(131) <= 1));
    }
}
