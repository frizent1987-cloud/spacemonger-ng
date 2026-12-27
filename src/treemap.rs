//! Squarified treemap: раскладка детей узла по прямоугольнику.

use egui::{pos2, vec2, Rect};

pub struct Cell {
    pub rect: Rect,
    pub node: usize,
}

/// `sizes` — (индекс узла, размер в байтах), уже отсортированные по убыванию.
/// Возвращает прямоугольники; суммарная площадь пропорциональна размерам.
pub fn squarify(sizes: &[(usize, u64)], rect: Rect) -> Vec<Cell> {
    let total: f64 = sizes.iter().map(|(_, s)| *s as f64).sum();
    if total <= 0.0 || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return Vec::new();
    }
    let scale = (rect.width() as f64 * rect.height() as f64) / total;
    let areas: Vec<f32> = sizes.iter().map(|(_, s)| (*s as f64 * scale) as f32).collect();

    let mut out = Vec::with_capacity(sizes.len());
    let mut free = rect;
    let mut row: Vec<usize> = Vec::new();
    let mut i = 0usize;

    while i < areas.len() {
        let side = free.width().min(free.height()).max(1e-3);
        let improved = if row.is_empty() {
            true
        } else {
            let mut trial = row.clone();
            trial.push(i);
            worst(&trial, &areas, side) <= worst(&row, &areas, side)
        };
        if improved {
            row.push(i);
            i += 1;
            if i == areas.len() {
                place_row(&mut free, &row, &areas, sizes, &mut out);
            }
        } else {
            place_row(&mut free, &row, &areas, sizes, &mut out);
            row.clear();
        }
    }
    out
}

fn worst(row: &[usize], areas: &[f32], side: f32) -> f32 {
    let mut sum = 0.0f32;
    let mut rmax = f32::MIN;
    let mut rmin = f32::MAX;
    for &k in row {
        let a = areas[k];
        sum += a;
        rmax = rmax.max(a);
        rmin = rmin.min(a);
    }
    if sum <= 0.0 || rmin <= 0.0 {
        return f32::MAX;
    }
    let s2 = side * side;
    (s2 * rmax / (sum * sum)).max(sum * sum / (s2 * rmin))
}

fn place_row(
    free: &mut Rect,
    row: &[usize],
    areas: &[f32],
    sizes: &[(usize, u64)],
    out: &mut Vec<Cell>,
) {
    if row.is_empty() {
        return;
    }
    let total: f32 = row.iter().map(|&k| areas[k]).sum();
    if total <= 0.0 {
        return;
    }
    if free.width() >= free.height() {
        // вертикальная полоса слева
        let w = (total / free.height().max(1e-3)).min(free.width());
        let mut y = free.top();
        for &k in row {
            let h = (areas[k] / w.max(1e-3)).min(free.bottom() - y);
            if h > 0.0 {
                out.push(Cell {
                    rect: Rect::from_min_size(pos2(free.left(), y), vec2(w, h)),
                    node: sizes[k].0,
                });
            }
            y += h;
        }
        *free = Rect::from_min_max(pos2((free.left() + w).min(free.right()), free.top()), free.max);
    } else {
        // горизонтальная полоса сверху
        let h = (total / free.width().max(1e-3)).min(free.height());
        let mut x = free.left();
        for &k in row {
            let w = (areas[k] / h.max(1e-3)).min(free.right() - x);
            if w > 0.0 {
                out.push(Cell {
                    rect: Rect::from_min_size(pos2(x, free.top()), vec2(w, h)),
                    node: sizes[k].0,
                });
            }
            x += w;
        }
        *free = Rect::from_min_max(pos2(free.left(), (free.top() + h).min(free.bottom())), free.max);
    }
}
