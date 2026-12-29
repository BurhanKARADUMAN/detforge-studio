//! Minimal dependency-free raster plot and PNG encoder for run reports.
//!
//! Indexed-colour 8-bit PNG, zlib "stored" (uncompressed) blocks: no compressor needed and
//! the zip export deflates it anyway. Tick labels use a built-in 3x5 bitmap font (digits,
//! `.`, `-`, `e`); axis titles live in the Markdown caption.

/// Palette indices.
const BG: u8 = 0;
const AXIS: u8 = 1;
const GRID: u8 = 2;
const DATA: u8 = 3;
const FIT: u8 = 4;
const PALETTE: [[u8; 3]; 5] = [
    [255, 255, 255],
    [40, 40, 40],
    [225, 225, 225],
    [52, 101, 164],
    [214, 96, 33],
];

pub const WIDTH: usize = 720;
pub const HEIGHT: usize = 400;
const LEFT: usize = 70;
const RIGHT: usize = 20;
const TOP: usize = 20;
const BOTTOM: usize = 36;
const SCALE: usize = 2;

/// How the main series is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Histogram bars from y = 0 (x are bin centres).
    Bars,
    /// Points joined by a line.
    Line,
}

pub struct Series<'a> {
    pub x: &'a [f64],
    pub y: &'a [f64],
    pub style: Style,
    /// Optional overlay line (e.g. fit); points with y <= 0 are not drawn.
    pub overlay: Option<&'a [f64]>,
}

struct Canvas {
    px: Vec<u8>,
}

impl Canvas {
    fn new() -> Self {
        Canvas {
            px: vec![BG; WIDTH * HEIGHT],
        }
    }
    fn rect(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, c: u8) {
        let xa = x0.min(x1).max(0);
        let xb = x0.max(x1).min(WIDTH as i64 - 1);
        let ya = y0.min(y1).max(0);
        let yb = y0.max(y1).min(HEIGHT as i64 - 1);
        if xa > xb || ya > yb {
            return;
        }
        let (xa, xb) = (xa as usize, xb as usize);
        for y in ya as usize..=yb as usize {
            let start = y * WIDTH;
            self.px[start + xa..=start + xb].fill(c);
        }
    }
    fn line(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, c: u8) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let (mut x, mut y, mut err) = (x0, y0, dx + dy);
        // Bounded: at most dx - dy + 1 steps.
        for _ in 0..=(dx - dy) {
            self.rect(x, y, x + 1, y + 1, c);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }
    fn text(&mut self, x: i64, y: i64, s: &str, c: u8) {
        for (i, ch) in s.chars().enumerate() {
            let rows = glyph(ch);
            let ox = x + (i * 4 * SCALE) as i64;
            for (ry, bits) in rows.iter().enumerate() {
                for rx in 0..3 {
                    if bits & (0b100 >> rx) != 0 {
                        let px = ox + (rx * SCALE) as i64;
                        let py = y + (ry * SCALE) as i64;
                        self.rect(px, py, px + SCALE as i64 - 1, py + SCALE as i64 - 1, c);
                    }
                }
            }
        }
    }
}

fn text_width(s: &str) -> i64 {
    (s.chars().count() * 4 * SCALE) as i64 - SCALE as i64
}

fn glyph(c: char) -> [u8; 5] {
    match c {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '.' => [0, 0, 0, 0, 0b010],
        '-' => [0, 0, 0b111, 0, 0],
        'e' => [0, 0b111, 0b111, 0b100, 0b111],
        _ => [0; 5],
    }
}

/// "Nice" tick positions covering [lo, hi] (about 5 intervals) and the decimals to print.
fn ticks(lo: f64, hi: f64) -> (Vec<f64>, usize) {
    let span = (hi - lo).abs().max(f64::MIN_POSITIVE);
    let raw = span / 5.0;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|m| m * mag)
        .find(|s| *s >= raw)
        .unwrap_or(10.0 * mag);
    let decimals = if step >= 1.0 {
        0
    } else {
        (-step.log10()).ceil().clamp(0.0, 6.0) as usize
    };
    let mut v = Vec::new();
    let mut t = (lo / step).ceil() * step;
    while t <= hi + step * 1e-9 && v.len() < 50 {
        v.push(t);
        t += step;
    }
    (v, decimals)
}

fn label(v: f64, decimals: usize) -> String {
    if v.abs() >= 1e6 {
        return format!("{v:.1e}");
    }
    let s = format!("{v:.decimals$}");
    if s.starts_with('-') && s[1..].chars().all(|c| c == '0' || c == '.') {
        s[1..].to_string()
    } else {
        s
    }
}

/// Returns `true` iff [`render`] would produce a PNG (i.e. at least one finite `(x, y)` pair).
pub fn has_plottable_points(x: &[f64], y: &[f64]) -> bool {
    x.iter().zip(y).any(|(a, b)| a.is_finite() && b.is_finite())
}

/// Renders the series; `None` if there are no finite points to draw.
pub fn render(s: &Series) -> Option<Vec<u8>> {
    let pts: Vec<(f64, f64)> =
        s.x.iter()
            .zip(s.y)
            .map(|(x, y)| (*x, *y))
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .collect();
    if pts.is_empty() {
        return None;
    }
    let overlay: Vec<(f64, f64)> = s
        .overlay
        .map(|o| {
            s.x.iter()
                .zip(o)
                .map(|(x, y)| (*x, *y))
                .filter(|(x, y)| x.is_finite() && y.is_finite() && *y > 0.0)
                .collect()
        })
        .unwrap_or_default();

    // Bars: half the smallest bin spacing on each side.
    let half = if s.style == Style::Bars && pts.len() > 1 {
        pts.windows(2)
            .map(|w| (w[1].0 - w[0].0).abs())
            .filter(|d| *d > 0.0)
            .fold(f64::INFINITY, f64::min)
            / 2.0
    } else {
        0.0
    };
    let half = if half.is_finite() { half } else { 0.0 };
    let mut xlo = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min) - half;
    let mut xhi = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max) + half;
    let ys = pts.iter().chain(&overlay).map(|p| p.1);
    let mut ylo = ys.clone().fold(f64::INFINITY, f64::min);
    let mut yhi = ys.fold(f64::NEG_INFINITY, f64::max);
    if s.style == Style::Bars {
        ylo = ylo.min(0.0);
    }
    if xhi - xlo <= 0.0 {
        xlo -= 1.0;
        xhi += 1.0;
    }
    if yhi - ylo <= 0.0 {
        ylo -= 1.0;
        yhi += 1.0;
    }
    if s.style == Style::Line {
        let pad = (yhi - ylo) * 0.05;
        ylo -= pad;
        yhi += pad;
    } else {
        yhi += (yhi - ylo) * 0.05;
    }

    let (pw, ph) = (
        (WIDTH - LEFT - RIGHT) as f64,
        (HEIGHT - TOP - BOTTOM) as f64,
    );
    let fx = |x: f64| (LEFT as f64 + (x - xlo) / (xhi - xlo) * pw).round() as i64;
    let fy = |y: f64| (TOP as f64 + (yhi - y) / (yhi - ylo) * ph).round() as i64;
    let (x0, x1) = (LEFT as i64, (WIDTH - RIGHT) as i64);
    let (y0, y1) = (TOP as i64, (HEIGHT - BOTTOM) as i64);

    let mut c = Canvas::new();
    let (xt, xd) = ticks(xlo, xhi);
    let (yt, yd) = ticks(ylo, yhi);
    for t in &yt {
        let y = fy(*t);
        c.line(x0, y, x1, y, GRID);
        let l = label(*t, yd);
        c.text(x0 - 8 - text_width(&l), y - 5, &l, AXIS);
    }
    for t in &xt {
        let x = fx(*t);
        c.line(x, y1, x, y1 + 5, AXIS);
        let l = label(*t, xd);
        c.text(x - text_width(&l) / 2, y1 + 10, &l, AXIS);
    }

    match s.style {
        Style::Bars => {
            let base = fy(0.0f64.max(ylo));
            for (x, y) in &pts {
                c.rect(fx(x - half), fy(*y), fx(x + half), base, DATA);
            }
        }
        Style::Line => {
            for w in pts.windows(2) {
                c.line(fx(w[0].0), fy(w[0].1), fx(w[1].0), fy(w[1].1), DATA);
            }
            for (x, y) in &pts {
                let (px, py) = (fx(*x), fy(*y));
                c.rect(px - 3, py - 3, px + 3, py + 3, DATA);
            }
        }
    }
    for w in overlay.windows(2) {
        c.line(fx(w[0].0), fy(w[0].1), fx(w[1].0), fy(w[1].1), FIT);
    }
    c.line(x0, y0, x0, y1, AXIS);
    c.line(x0, y1, x1, y1, AXIS);
    Some(encode_png(&c.px, WIDTH, HEIGHT))
}

// ------------------------------------------------------------------ PNG

const fn make_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0usize;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = make_crc32_table();

fn crc32(chunks: &[&[u8]]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for d in chunks {
        for b in d.iter() {
            c = CRC32_TABLE[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xFFFF_FFFF
}

struct Adler32 {
    a: u32,
    b: u32,
}

impl Adler32 {
    fn new() -> Self {
        Self { a: 1, b: 0 }
    }

    fn update(&mut self, data: &[u8]) {
        for chunk in data.chunks(5552) {
            for &x in chunk {
                self.a += x as u32;
                self.b += self.a;
            }
            self.a %= 65521;
            self.b %= 65521;
        }
    }

    fn finish(self) -> u32 {
        (self.b << 16) | self.a
    }
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
}

/// 8-bit indexed PNG of `px` (row-major palette indices).
///
/// Streams scanlines directly into the final PNG buffer as stored zlib blocks with an
/// incremental Adler-32 checksum, avoiding intermediate `raw` and `z` allocations while
/// producing byte-identical output.
pub fn encode_png(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    const MAX_BLOCK: usize = 65_535;
    let raw_len = (w + 1) * h;
    let n_blocks = if raw_len == 0 {
        0
    } else {
        raw_len.div_ceil(MAX_BLOCK)
    };
    let z_len = 2 + raw_len + n_blocks * 5 + 4;
    let plte_len = PALETTE.len() * 3;
    let out_cap = 8 + (12 + 13) + (12 + plte_len) + (12 + z_len) + 12;
    let mut out = Vec::with_capacity(out_cap);

    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&(w as u32).to_be_bytes());
    ihdr[4..8].copy_from_slice(&(h as u32).to_be_bytes());
    ihdr[8..13].copy_from_slice(&[8, 3, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    let mut plte = [0u8; PALETTE.len() * 3];
    for (i, rgb) in PALETTE.iter().enumerate() {
        plte[i * 3..i * 3 + 3].copy_from_slice(rgb);
    }
    chunk(&mut out, b"PLTE", &plte);

    out.extend_from_slice(&(z_len as u32).to_be_bytes());
    let idat_kind_pos = out.len();
    out.extend_from_slice(b"IDAT");
    let idat_data_pos = out.len();
    out.extend_from_slice(&[0x78, 0x01]);

    let mut adler = Adler32::new();
    let mut remaining = raw_len;
    let mut block_rem = 0usize;
    let mut write_raw = |out: &mut Vec<u8>, bytes: &[u8]| {
        adler.update(bytes);
        let mut off = 0;
        while off < bytes.len() {
            if block_rem == 0 {
                let take = remaining.min(MAX_BLOCK);
                let is_last = remaining <= MAX_BLOCK;
                out.push(u8::from(is_last));
                let len = take as u16;
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&(!len).to_le_bytes());
                block_rem = take;
            }
            let n = (bytes.len() - off).min(block_rem);
            out.extend_from_slice(&bytes[off..off + n]);
            off += n;
            block_rem -= n;
            remaining -= n;
        }
    };

    let pad_buf = [BG; 256];
    for row in 0..h {
        write_raw(&mut out, &[0u8]); // filter: none
        let start = (row * w).min(px.len());
        let end = (start + w).min(px.len());
        if end > start {
            write_raw(&mut out, &px[start..end]);
        }
        let mut pad = w - (end - start);
        while pad > 0 {
            let n = pad.min(pad_buf.len());
            write_raw(&mut out, &pad_buf[..n]);
            pad -= n;
        }
    }
    out.extend_from_slice(&adler.finish().to_be_bytes());
    debug_assert_eq!(out.len() - idat_data_pos, z_len);
    let crc = crc32(&[&out[idat_kind_pos..idat_data_pos], &out[idat_data_pos..]]);
    out.extend_from_slice(&crc.to_be_bytes());

    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn adler32(d: &[u8]) -> u32 {
        let mut a = Adler32::new();
        a.update(d);
        a.finish()
    }

    fn encode_png_reference(px: &[u8], w: usize, h: usize) -> Vec<u8> {
        let raw_len = (w + 1) * h;
        let mut raw = Vec::with_capacity(raw_len);
        for row in 0..h {
            raw.push(0);
            let start = (row * w).min(px.len());
            let end = (start + w).min(px.len());
            raw.extend_from_slice(&px[start..end]);
            raw.resize(raw.len() + (w - (end - start)), BG);
        }
        let n_blocks = raw.len().div_ceil(65_535);
        let mut z = Vec::with_capacity(2 + raw.len() + n_blocks * 5 + 4);
        z.extend_from_slice(&[0x78, 0x01]);
        let mut chunks = raw.chunks(65_535).peekable();
        while let Some(b) = chunks.next() {
            z.push(u8::from(chunks.peek().is_none()));
            let len = b.len() as u16;
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(b);
        }
        z.extend_from_slice(&adler32(&raw).to_be_bytes());
        let mut out = Vec::new();
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&(w as u32).to_be_bytes());
        ihdr[4..8].copy_from_slice(&(h as u32).to_be_bytes());
        ihdr[8..13].copy_from_slice(&[8, 3, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        let mut plte = [0u8; PALETTE.len() * 3];
        for (i, rgb) in PALETTE.iter().enumerate() {
            plte[i * 3..i * 3 + 3].copy_from_slice(rgb);
        }
        chunk(&mut out, b"PLTE", &plte);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn streaming_encode_png_is_byte_identical_to_reference() {
        let mut px = vec![BG; WIDTH * HEIGHT];
        for (i, slot) in px.iter_mut().enumerate() {
            *slot = (i % PALETTE.len()) as u8;
        }
        assert_eq!(
            encode_png(&px, WIDTH, HEIGHT),
            encode_png_reference(&px, WIDTH, HEIGHT)
        );
        // Also test truncated pixel input requiring padding
        assert_eq!(
            encode_png(&px[..1000], WIDTH, HEIGHT),
            encode_png_reference(&px[..1000], WIDTH, HEIGHT)
        );
    }

    /// Decodes our own stored-block PNG back to palette indices (validates CRCs/Adler).
    pub(crate) fn decode(png: &[u8]) -> (usize, usize, Vec<u8>) {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let mut i = 8;
        let (mut w, mut h, mut z) = (0, 0, Vec::new());
        while i < png.len() {
            let len = u32::from_be_bytes(png[i..i + 4].try_into().unwrap()) as usize;
            let kind = &png[i + 4..i + 8];
            let data = &png[i + 8..i + 8 + len];
            let crc = u32::from_be_bytes(png[i + 8 + len..i + 12 + len].try_into().unwrap());
            assert_eq!(crc, crc32(&[kind, data]));
            match kind {
                b"IHDR" => {
                    w = u32::from_be_bytes(data[0..4].try_into().unwrap()) as usize;
                    h = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
                    assert_eq!(&data[8..], &[8, 3, 0, 0, 0]);
                }
                b"IDAT" => z.extend_from_slice(data),
                _ => {}
            }
            i += 12 + len;
        }
        let mut raw = Vec::new();
        let mut p = 2;
        loop {
            let last = z[p] & 1;
            let len = u16::from_le_bytes([z[p + 1], z[p + 2]]) as usize;
            assert_eq!(!(len as u16), u16::from_le_bytes([z[p + 3], z[p + 4]]));
            raw.extend_from_slice(&z[p + 5..p + 5 + len]);
            p += 5 + len;
            if last == 1 {
                break;
            }
        }
        assert_eq!(
            u32::from_be_bytes(z[p..p + 4].try_into().unwrap()),
            adler32(&raw)
        );
        assert_eq!(raw.len(), (w + 1) * h);
        let px = raw
            .chunks(w + 1)
            .flat_map(|r| {
                assert_eq!(r[0], 0);
                r[1..].to_vec()
            })
            .collect();
        (w, h, px)
    }

    #[test]
    fn crc_and_adler_match_reference_values() {
        assert_eq!(crc32(&[b"123456789"]), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn png_round_trips_and_draws_data_and_fit() {
        let x: Vec<f64> = (0..50).map(|i| i as f64 * 10.0).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|v| 100.0 * (-(v - 250.0).powi(2) / 5000.0).exp())
            .collect();
        let png = render(&Series {
            x: &x,
            y: &y,
            style: Style::Bars,
            overlay: Some(&y),
        })
        .unwrap();
        let (w, h, px) = decode(&png);
        assert_eq!((w, h), (WIDTH, HEIGHT));
        assert!(px.contains(&DATA) && px.contains(&FIT) && px.contains(&AXIS));
    }

    #[test]
    fn degenerate_inputs_do_not_panic() {
        assert!(render(&Series {
            x: &[],
            y: &[],
            style: Style::Line,
            overlay: None
        })
        .is_none());
        for (x, y) in [
            (vec![1.0], vec![5.0]),
            (vec![1.0, 1.0], vec![0.0, 0.0]),
            (vec![f64::NAN, 2.0], vec![1.0, f64::INFINITY]),
            (vec![-1e12, 1e12], vec![-3.0, 1e9]),
        ] {
            for style in [Style::Bars, Style::Line] {
                let _ = render(&Series {
                    x: &x,
                    y: &y,
                    style,
                    overlay: Some(&y),
                });
            }
        }
    }

    #[test]
    fn ticks_are_nice() {
        let (t, d) = ticks(0.0, 1000.0);
        assert_eq!(t, vec![0.0, 200.0, 400.0, 600.0, 800.0, 1000.0]);
        assert_eq!(d, 0);
        let (t, d) = ticks(0.1, 0.35);
        assert_eq!(d, 2);
        assert_eq!(label(t[0], d), "0.10");
        assert_eq!(label(-0.0, 1), "0.0");
    }
}
