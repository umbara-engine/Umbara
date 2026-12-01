//! The lookup textures SMAA's blending-weight pass reads, computed at start-up rather than
//! shipped: the *area* texture (how much of each pixel an edge pattern covers, for the
//! orthogonal patterns of SMAA 1x) and the *search* texture (how far the last search step
//! should go). Ported from the reference generators (`AreaTex.py`, `SearchTex.py`).

/// Edge distances per pattern block: 16 pixels, compressed quadratically.
const SIZE: usize = 16;
/// Patterns longer than this aren't smoothed.
const SMOOTH_MAX_DISTANCE: f64 = 32.0;

/// Which (left, right) crossing-edge values each of the 16 patterns maps to, in blocks.
const EDGES: [(usize, usize); 16] = [
    (0, 0),
    (3, 0),
    (0, 3),
    (3, 3),
    (1, 0),
    (4, 0),
    (1, 3),
    (4, 3),
    (0, 1),
    (3, 1),
    (0, 4),
    (3, 4),
    (1, 1),
    (4, 1),
    (1, 4),
    (4, 4),
];

/// The area under the line p1→p2 within the pixel x..x+1, as (above, below).
fn area(p1: (f64, f64), p2: (f64, f64), x: f64) -> (f64, f64) {
    let d = (p2.0 - p1.0, p2.1 - p1.1);
    let x1 = x;
    let x2 = x + 1.0;
    let y1 = p1.1 + d.1 * (x1 - p1.0) / d.0;
    let y2 = p1.1 + d.1 * (x2 - p1.0) / d.0;
    let inside = (x1 >= p1.0 && x1 < p2.0) || (x2 > p1.0 && x2 <= p2.0);
    if !inside {
        return (0.0, 0.0);
    }
    let trapezoid = y1.signum() == y2.signum() || y1.abs() < 1e-4 || y2.abs() < 1e-4;
    if trapezoid {
        let a = (y1 + y2) / 2.0;
        return if a < 0.0 {
            (a.abs(), 0.0)
        } else {
            (0.0, a.abs())
        };
    }
    // Two triangles.
    let xc = -p1.1 * d.0 / d.1 + p1.0;
    let frac = xc.fract();
    let a1 = if xc > p1.0 { y1 * frac / 2.0 } else { 0.0 };
    let a2 = if xc < p2.0 {
        y2 * (1.0 - frac) / 2.0
    } else {
        0.0
    };
    let a = if a1.abs() > a2.abs() { a1 } else { -a2 };
    if a < 0.0 {
        (a1.abs(), a2.abs())
    } else {
        (a2.abs(), a1.abs())
    }
}

fn smooth(d: f64, a1: (f64, f64), a2: (f64, f64)) -> ((f64, f64), (f64, f64)) {
    let b = |a: f64| (a * 2.0).sqrt() * 0.5;
    let p = (d / SMOOTH_MAX_DISTANCE).clamp(0.0, 1.0);
    let lerp = |x: f64, y: f64| x + (y - x) * p;
    (
        (lerp(b(a1.0), a1.0), lerp(b(a1.1), a1.1)),
        (lerp(b(a2.0), a2.0), lerp(b(a2.1), a2.1)),
    )
}

fn add(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 + b.0, a.1 + b.1)
}

/// The area of pattern `pattern` for distances `left` and `right` (no sub-sample offset).
fn area_ortho(pattern: usize, left: f64, right: f64) -> (f64, f64) {
    let d = left + right + 1.0;
    let o1 = 0.5;
    let o2 = -0.5;
    match pattern {
        1 if left <= right => area((0.0, o2), (d / 2.0, 0.0), left),
        2 if left >= right => area((d / 2.0, 0.0), (d, o2), left),
        3 => {
            let (a1, a2) = smooth(
                d,
                area((0.0, o2), (d / 2.0, 0.0), left),
                area((d / 2.0, 0.0), (d, o2), left),
            );
            add(a1, a2)
        }
        4 if left <= right => area((0.0, o1), (d / 2.0, 0.0), left),
        6 => area((0.0, o1), (d, o2), left),
        7 => area((0.0, o1), (d, o2), left),
        8 if left >= right => area((d / 2.0, 0.0), (d, o1), left),
        9 => area((0.0, o2), (d, o1), left),
        11 => area((0.0, o2), (d, o1), left),
        12 => {
            let (a1, a2) = smooth(
                d,
                area((0.0, o1), (d / 2.0, 0.0), left),
                area((d / 2.0, 0.0), (d, o1), left),
            );
            add(a1, a2)
        }
        13 => area((0.0, o2), (d, o1), left),
        14 => area((0.0, o1), (d, o2), left),
        _ => (0.0, 0.0),
    }
}

/// The area texture: 80×80, RG8 (two bytes per texel).
pub(crate) fn area_texture() -> Vec<u8> {
    let w = SIZE * 5;
    let mut out = vec![0u8; w * w * 2];
    for (pattern, &(ex, ey)) in EDGES.iter().enumerate() {
        for left in 0..SIZE {
            for right in 0..SIZE {
                let a = area_ortho(pattern, (left * left) as f64, (right * right) as f64);
                let x = SIZE * ex + left;
                let y = SIZE * ey + right;
                let i = (y * w + x) * 2;
                out[i] = (a.0.clamp(0.0, 1.0) * 255.0).round() as u8;
                out[i + 1] = (a.1.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    out
}

/// The bilinear fetch of four edges at (-0.25, -0.125) from the last, as SMAA's search
/// reads them.
fn bilinear(e: [u8; 4]) -> usize {
    // e0·1 + e1·3 + e2·7 + e3·21, over 32.
    usize::from(e[0]) + 3 * usize::from(e[1]) + 7 * usize::from(e[2]) + 21 * usize::from(e[3])
}

fn delta_left(left: [u8; 4], top: [u8; 4]) -> u8 {
    let mut d = 0;
    if top[3] == 1 {
        d += 1;
    }
    if d == 1 && top[2] == 1 && left[1] != 1 && left[3] != 1 {
        d += 1;
    }
    d
}

fn delta_right(left: [u8; 4], top: [u8; 4]) -> u8 {
    let mut d = 0;
    if top[3] == 1 && left[1] != 1 && left[3] != 1 {
        d += 1;
    }
    if d == 1 && top[2] == 1 && left[0] != 1 && left[2] != 1 {
        d += 1;
    }
    d
}

/// The search texture: 64×16, R8 (the reference's 66×33, cropped and flipped).
pub(crate) fn search_texture() -> Vec<u8> {
    let (w, h) = (64usize, 16usize);
    let mut out = vec![0u8; w * h];
    let combos: Vec<[u8; 4]> = (0..16u8)
        .map(|b| [b & 1, (b >> 1) & 1, (b >> 2) & 1, (b >> 3) & 1])
        .collect();
    for &left in &combos {
        for &top in &combos {
            let x = bilinear(left);
            let yu = bilinear(top);
            if !(17..=32).contains(&yu) {
                continue;
            }
            let y = 32 - yu;
            if x < w {
                out[y * w + x] = 127 * delta_left(left, top);
            }
            if x + 33 < w {
                out[y * w + x + 33] = 127 * delta_right(left, top);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_textures_have_their_shapes_and_sense() {
        let a = area_texture();
        assert_eq!(a.len(), 80 * 80 * 2);
        // No crossing edges: no area anywhere in the first block.
        assert!(
            (0..16)
                .all(|y| (0..16).all(|x| a[(y * 80 + x) * 2] == 0 && a[(y * 80 + x) * 2 + 1] == 0))
        );
        // A step down at the left (pattern 1, block (3, 0)): at distance 0 from a short
        // edge, about half a pixel is covered.
        let i = 48 * 2; // row 0, column 48
        assert!(a[i] > 0 || a[i + 1] > 0, "{} {}", a[i], a[i + 1]);
        let s = search_texture();
        assert_eq!(s.len(), 64 * 16);
        assert!(s.iter().all(|&v| v == 0 || v == 127 || v == 254));
        assert!(s.contains(&254));
    }
}
