//! Qt's antialiased fill rasteriser, `qgrayraster.c` (FreeType's `ftgrays`):
//! exact signed area per pixel cell, in integers.

/// A device point in 26.6 fixed point.
pub(super) type Point = (i64, i64);

/// A segment of an outline; every contour starts with `Move`.
#[derive(Clone, Copy)]
pub(super) enum Segment {
    Move(Point),
    Line(Point),
}

/// `PIXEL_BITS` is 8.
const ONE: i64 = 256;

/// `QOutlineMapper`'s `qreal_to_fixed_26_6`.
pub(super) fn to_26_6((x, y): (f64, f64)) -> Point {
    ((x * 64.0).round() as i64, (y * 64.0).round() as i64)
}

/// The coverage of every pixel of a `width` x `height` target, row by row.
/// Open contours are closed by a line.
pub(super) fn coverage(
    outline: &[Segment],
    width: usize,
    height: usize,
    even_odd: bool,
) -> Vec<u8> {
    let mut cells = Cells {
        // One column left of the target collects the cover entering it.
        cells: vec![(0, 0); (width + 1) * height],
        width: width as i64,
        height: height as i64,
        current: None,
        x: 0,
        y: 0,
    };
    let upscale = |(x, y): Point| (x * 4, y * 4);
    let mut start = None;
    for &segment in outline {
        match segment {
            Segment::Move(to) => {
                if let Some(start) = start {
                    cells.line(start);
                }
                let to = upscale(to);
                cells.set_cell(to.0 >> 8, to.1 >> 8);
                (cells.x, cells.y) = to;
                start = Some(to);
            }
            Segment::Line(to) => cells.line(upscale(to)),
        }
    }
    if let Some(start) = start {
        cells.line(start);
    }
    cells.sweep(even_odd)
}

struct Cells {
    /// `(area, cover)` per cell.
    cells: Vec<(i64, i64)>,
    width: i64,
    height: i64,
    /// `None` outside the target.
    current: Option<usize>,
    x: i64,
    y: i64,
}

/// `QT_FT_DIV_MOD`: the remainder is never negative.
fn div_mod(dividend: i64, divisor: i64) -> (i64, i64) {
    (dividend.div_euclid(divisor), dividend.rem_euclid(divisor))
}

impl Cells {
    fn set_cell(&mut self, ex: i64, ey: i64) {
        self.current = ((0..self.height).contains(&ey) && ex < self.width)
            .then(|| (ey * (self.width + 1) + ex.max(-1) + 1) as usize);
    }

    fn add(&mut self, area: i64, cover: i64) {
        if let Some(i) = self.current {
            self.cells[i].0 += area;
            self.cells[i].1 += cover;
        }
    }

    /// `gray_render_scanline`: the part of a line within row `ey`, from
    /// `(x1, y1)` to `(x2, y2)` with `y` relative to the row.
    fn scanline(&mut self, ey: i64, x1: i64, mut y1: i64, x2: i64, y2: i64) {
        let (mut ex1, ex2) = (x1 >> 8, x2 >> 8);
        if y1 == y2 {
            self.set_cell(ex2, ey);
            return;
        }
        let (mut fx1, fx2) = (x1 & (ONE - 1), x2 & (ONE - 1));
        if ex1 != ex2 {
            let (mut dx, dy) = (x2 - x1, y2 - y1);
            let (p, first, step) = if dx > 0 {
                ((ONE - fx1) * dy, ONE, 1)
            } else {
                dx = -dx;
                (fx1 * dy, 0, -1)
            };
            let (delta, mut rest) = div_mod(p, dx);
            self.add((fx1 + first) * delta, delta);
            y1 += delta;
            ex1 += step;
            self.set_cell(ex1, ey);
            if ex1 != ex2 {
                let (lift, rem) = div_mod(ONE * dy, dx);
                while ex1 != ex2 {
                    let mut delta = lift;
                    rest += rem;
                    if rest >= dx {
                        rest -= dx;
                        delta += 1;
                    }
                    self.add(ONE * delta, delta);
                    y1 += delta;
                    ex1 += step;
                    self.set_cell(ex1, ey);
                }
            }
            fx1 = ONE - first;
        }
        self.add((fx1 + fx2) * (y2 - y1), y2 - y1);
    }

    /// `gray_render_line`.
    fn line(&mut self, (to_x, to_y): Point) {
        let (mut ey1, ey2) = (self.y >> 8, to_y >> 8);
        let (fy1, fy2) = (self.y & (ONE - 1), to_y & (ONE - 1));
        let (dx, mut dy) = (to_x - self.x, to_y - self.y);
        let outside = (ey1 >= self.height && ey2 >= self.height) || (ey1 < 0 && ey2 < 0);
        if outside {
        } else if ey1 == ey2 {
            self.scanline(ey1, self.x, fy1, to_x, fy2);
        } else if dx == 0 {
            let ex = self.x >> 8;
            let two_fx = (self.x & (ONE - 1)) * 2;
            let (first, step) = if dy > 0 { (ONE, 1) } else { (0, -1) };
            let delta = first - fy1;
            self.add(two_fx * delta, delta);
            let delta = first + first - ONE;
            ey1 += step;
            self.set_cell(ex, ey1);
            while ey1 != ey2 {
                self.add(two_fx * delta, delta);
                ey1 += step;
                self.set_cell(ex, ey1);
            }
            let delta = fy2 - ONE + first;
            self.add(two_fx * delta, delta);
        } else {
            let (p, first, step) = if dy > 0 {
                ((ONE - fy1) * dx, ONE, 1)
            } else {
                dy = -dy;
                (fy1 * dx, 0, -1)
            };
            let (delta, mut rest) = div_mod(p, dy);
            let mut x = self.x + delta;
            self.scanline(ey1, self.x, fy1, x, first);
            ey1 += step;
            self.set_cell(x >> 8, ey1);
            if ey1 != ey2 {
                let (lift, rem) = div_mod(ONE * dx, dy);
                while ey1 != ey2 {
                    let mut delta = lift;
                    rest += rem;
                    if rest >= dy {
                        rest -= dy;
                        delta += 1;
                    }
                    let x2 = x + delta;
                    self.scanline(ey1, x, ONE - first, x2, first);
                    x = x2;
                    ey1 += step;
                    self.set_cell(x >> 8, ey1);
                }
            }
            self.scanline(ey1, x, ONE - first, to_x, fy2);
        }
        (self.x, self.y) = (to_x, to_y);
    }

    /// `gray_sweep` and `gray_hline`.
    fn sweep(&self, even_odd: bool) -> Vec<u8> {
        let width = self.width as usize;
        let mut out = Vec::with_capacity(width * self.height as usize);
        for row in self.cells.chunks_exact(width + 1) {
            let mut cover = row[0].1;
            for &(area, delta) in &row[1..] {
                cover += delta;
                let value = ((cover * ONE * 2 - area) >> 9).abs();
                out.push(if even_odd {
                    let value = value & 511;
                    match value {
                        257.. => (512 - value) as u8,
                        256 => 255,
                        _ => value as u8,
                    }
                } else {
                    value.min(255) as u8
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> [Segment; 4] {
        let p = |x, y| to_26_6((x, y));
        [
            Segment::Move(p(x0, y0)),
            Segment::Line(p(x1, y0)),
            Segment::Line(p(x1, y1)),
            Segment::Line(p(x0, y1)),
        ]
    }

    #[test]
    fn coverage_is_the_exact_area_of_the_cell() {
        assert_eq!(
            coverage(&rect(0.25, 0.0, 2.0, 1.0), 3, 1, false),
            [192, 255, 0]
        );
        // 44/64 of a pixel, which a quarter grid would round to 3/4.
        assert_eq!(coverage(&rect(0.0, 0.3125, 1.0, 1.0), 1, 1, false), [176]);
    }

    #[test]
    fn cover_enters_from_left_of_the_target() {
        assert_eq!(
            coverage(&rect(-3.0, 0.0, 1.5, 1.0), 2, 1, false),
            [255, 128]
        );
    }

    #[test]
    fn fill_rules_differ_where_contours_overlap() {
        let outline: Vec<Segment> = rect(0.0, 0.0, 2.0, 1.0)
            .into_iter()
            .chain(rect(1.0, 0.0, 3.0, 1.0))
            .collect();
        assert_eq!(coverage(&outline, 3, 1, false), [255, 255, 255]);
        assert_eq!(coverage(&outline, 3, 1, true), [255, 0, 255]);
    }
}
