//! Where the sheets go in the page view: one or two across, continuous or one spread at a time, or a banner row.
//! Pure arithmetic in screen points; x is centred on 0, y starts at 0.
use crate::emu::pageset::Item;

pub const GAP_CARD_H: f32 = 30.0;
const GAP_CARD_W: f32 = 320.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opts {
    /// 1 or 2 pages across.
    pub columns: usize,
    /// false: only the spread that holds page `first`.
    pub continuous: bool,
    /// Banner layout: every sheet side by side in one row, touching.
    pub strip: bool,
    pub first: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub item: Item,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub slots: Vec<Slot>,
    pub width: f32,
    pub height: f32,
}

/// The items that take part in the layout (all of them, or just the current spread when not continuous).
pub fn shown_items(items: &[Item], o: &Opts) -> Vec<Item> {
    if o.continuous || o.strip {
        return items.to_vec();
    }
    let pages: Vec<usize> = items.iter().filter_map(|i| if let Item::Page(p) = i { Some(*p) } else { None }).collect();
    if pages.is_empty() {
        return items.to_vec();
    }
    let cols = o.columns.max(1);
    let pos = pages.iter().position(|&p| p >= o.first).unwrap_or(pages.len() - 1);
    let start = pos / cols * cols;
    pages[start..(start + cols).min(pages.len())].iter().map(|&p| Item::Page(p)).collect()
}

/// Pages grouped the way they sit side by side (used for fit-to-width).
pub fn rows(items: &[Item], o: &Opts) -> Vec<Vec<usize>> {
    let per_row = if o.strip { usize::MAX } else { o.columns.max(1) };
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut open = false;
    for it in shown_items(items, o) {
        match it {
            Item::Page(p) => {
                if !open || out.last().map_or(true, |r| r.len() >= per_row) {
                    out.push(Vec::new());
                    open = true;
                }
                out.last_mut().unwrap().push(p);
            }
            Item::Gap(..) => open = o.strip && open,
        }
    }
    out
}

pub fn arrange(items: &[Item], o: &Opts, gap: f32, size: impl Fn(usize) -> (f32, f32)) -> Layout {
    let items = shown_items(items, o);
    let mut slots: Vec<Slot> = Vec::with_capacity(items.len());
    if o.strip {
        let ref_h = items.iter().find_map(|i| if let Item::Page(p) = i { Some(size(*p).1) } else { None }).unwrap_or(GAP_CARD_H);
        let (mut x, mut height) = (0.0f32, 0.0f32);
        for it in items {
            let (w, h) = match it {
                Item::Page(p) => size(p),
                Item::Gap(..) => (GAP_CARD_W * 0.7, ref_h),
            };
            slots.push(Slot { item: it, x, y: 0.0, w, h });
            x += w;
            height = height.max(h);
        }
        for s in &mut slots {
            s.x -= x / 2.0;
        }
        return Layout { slots, width: x, height };
    }
    let cols = o.columns.max(1).min(2);
    let (mut y, mut width) = (0.0f32, 0.0f32);
    let mut row: Vec<(Item, f32, f32)> = Vec::new();
    let flush = |row: &mut Vec<(Item, f32, f32)>, y: &mut f32, width: &mut f32, slots: &mut Vec<Slot>| {
        if row.is_empty() {
            return;
        }
        let h = row.iter().map(|r| r.2).fold(0.0, f32::max);
        let n = row.len();
        for (k, (item, w, ph)) in row.drain(..).enumerate() {
            // a spread: the two pages meet at the gutter; a single page is centred
            let x = if cols == 2 {
                if k == 0 {
                    -gap / 2.0 - w
                } else {
                    gap / 2.0
                }
            } else {
                -w / 2.0
            };
            let _ = n;
            *width = width.max(2.0 * x.abs().max((x + w).abs()));
            slots.push(Slot { item, x, y: *y, w, h: ph });
        }
        *y += h + gap;
    };
    for it in items {
        match it {
            Item::Page(p) => {
                let (w, h) = size(p);
                row.push((it, w, h));
                if row.len() == cols {
                    flush(&mut row, &mut y, &mut width, &mut slots);
                }
            }
            Item::Gap(..) => {
                flush(&mut row, &mut y, &mut width, &mut slots);
                slots.push(Slot { item: it, x: -GAP_CARD_W / 2.0, y, w: GAP_CARD_W, h: GAP_CARD_H });
                width = width.max(GAP_CARD_W);
                y += GAP_CARD_H + gap;
            }
        }
    }
    flush(&mut row, &mut y, &mut width, &mut slots);
    let height = (y - gap).max(0.0);
    Layout { slots, width, height }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(n: usize) -> Vec<Item> {
        (0..n).map(Item::Page).collect()
    }

    fn opts(columns: usize, continuous: bool, strip: bool, first: usize) -> Opts {
        Opts { columns, continuous, strip, first }
    }

    #[test]
    fn one_and_two_across() {
        let l = arrange(&pages(3), &opts(1, true, false, 0), 10.0, |_| (100.0, 200.0));
        assert_eq!((l.width, l.height), (100.0, 620.0));
        let l = arrange(&pages(3), &opts(2, true, false, 0), 10.0, |_| (100.0, 200.0));
        assert_eq!((l.width, l.height), (210.0, 410.0));
        assert_eq!((l.slots[0].x, l.slots[1].x, l.slots[2].y), (-105.0, 5.0, 210.0));
    }

    #[test]
    fn single_spread_and_banner() {
        let s = shown_items(&pages(5), &opts(2, false, false, 3));
        assert_eq!(s, vec![Item::Page(2), Item::Page(3)]);
        let l = arrange(&pages(4), &opts(1, true, true, 0), 10.0, |_| (100.0, 200.0));
        assert_eq!((l.width, l.height, l.slots[0].x, l.slots[3].x), (400.0, 200.0, -200.0, 100.0));
    }

    #[test]
    fn hidden_runs_get_their_own_row() {
        let items = vec![Item::Page(0), Item::Gap(1, 2), Item::Page(3)];
        let o = opts(2, true, false, 0);
        assert_eq!(rows(&items, &o), vec![vec![0], vec![3]]);
        let l = arrange(&items, &o, 10.0, |_| (100.0, 200.0));
        assert_eq!(l.slots[1].y, 210.0);
        assert_eq!(l.slots[2].y, 210.0 + GAP_CARD_H + 10.0);
    }
}
