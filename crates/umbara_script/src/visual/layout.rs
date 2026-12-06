//! Where a graph's nodes go when it's made from a script: each event's flow from left to
//! right, what a branch or a loop does in the rows under it, and the nodes that make a
//! node's values to its left, stacked.

use std::collections::{HashMap, HashSet};

use super::catalog::{Builtin, Shape, catalog};
use super::{Node, ScriptGraph};

/// The height of a node's title bar.
pub const HEADER: f32 = 26.0;
/// The height of a row of pins.
pub const ROW: f32 = 22.0;
/// The height of a line of code (or of a note).
pub const LINE: f32 = 16.0;
/// How wide a character is, near enough.
pub const CHAR: f32 = 7.0;
/// The widest a node is.
const WIDEST: f32 = 560.0;
const GAP_X: f32 = 50.0;
const GAP_Y: f32 = 40.0;
const GAP_IN: f32 = 14.0;

/// The lines of code a code node shows.
pub fn code_lines(n: &Node) -> Vec<&str> {
    match catalog().get(&n.kind).map(|d| &d.shape) {
        Some(Shape::Builtin(Builtin::CodeStatement | Builtin::CodeExpression)) => {
            n.value("text").unwrap_or("").lines().collect()
        }
        _ => Vec::new(),
    }
}

/// How big a node is drawn (its note above it not counted).
pub fn size(n: &Node) -> [f32; 2] {
    let Some(p) = n.pins() else {
        return [160.0, HEADER + ROW];
    };
    let mut w = n.title().chars().count() as f32 * CHAR + 40.0;
    let rows = (usize::from(p.flow_in) + p.inputs.len()).max(p.flows.len() + p.outputs.len());
    for k in 0..rows {
        let left = if p.flow_in {
            k.checked_sub(1).and_then(|i| p.inputs.get(i))
        } else {
            p.inputs.get(k)
        };
        let right = if k < p.flows.len() {
            Some(p.flows[k].as_str())
        } else {
            p.outputs.get(k - p.flows.len()).map(|o| o.name.as_str())
        };
        let lw = left.map_or(0.0, |i| {
            let v = n.value(&i.name).map_or(0, |v| v.chars().count() + 2);
            (i.name.chars().count() + v) as f32 * CHAR
        });
        let rw = right.map_or(0.0, |o| o.chars().count() as f32 * CHAR);
        w = w.max(lw + rw + 56.0);
    }
    let code = code_lines(n);
    let longest = code.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    w = w.max(longest as f32 * CHAR + 24.0).clamp(150.0, WIDEST);
    let h = HEADER + rows.max(1) as f32 * ROW + code.len() as f32 * LINE;
    [w.round(), h.round()]
}

/// How tall a node's note is (drawn above it).
pub fn note_height(n: &Node) -> f32 {
    if n.comment.is_empty() {
        0.0
    } else {
        n.comment.lines().count() as f32 * LINE + 4.0
    }
}

struct Layout {
    size: HashMap<u32, [f32; 2]>,
    note: HashMap<u32, f32>,
    pos: HashMap<u32, [f32; 2]>,
    /// Where each flow output leads.
    flows: HashMap<(u32, String), u32>,
    /// What feeds each node's inputs, in the order of its pins.
    inputs: HashMap<u32, Vec<u32>>,
    /// Nodes that only make values.
    pure: HashSet<u32>,
    /// Each node's flow outputs, in order.
    outs: HashMap<u32, Vec<String>>,
}

/// Puts a graph's nodes where they read well.
pub fn arrange(g: &mut ScriptGraph) {
    let mut l = Layout {
        size: HashMap::new(),
        note: HashMap::new(),
        pos: HashMap::new(),
        flows: HashMap::new(),
        inputs: HashMap::new(),
        pure: HashSet::new(),
        outs: HashMap::new(),
    };
    let mut order: HashMap<u32, HashMap<String, usize>> = HashMap::new();
    for n in &g.nodes {
        l.size.insert(n.id, size(n));
        l.note.insert(n.id, note_height(n));
        if let Some(p) = n.pins() {
            if !p.flow_in && p.flows.is_empty() {
                l.pure.insert(n.id);
            }
            order.insert(
                n.id,
                p.inputs
                    .iter()
                    .enumerate()
                    .map(|(k, i)| (i.name.clone(), k))
                    .collect(),
            );
            l.outs.insert(n.id, p.flows);
        }
    }
    let mut feeding: HashMap<u32, Vec<(usize, u32)>> = HashMap::new();
    for link in &g.links {
        let is_flow = l
            .outs
            .get(&link.from)
            .is_some_and(|f| f.contains(&link.out));
        if is_flow {
            l.flows.insert((link.from, link.out.clone()), link.to);
        } else {
            let k = order
                .get(&link.to)
                .and_then(|o| o.get(&link.input))
                .copied()
                .unwrap_or(usize::MAX);
            feeding.entry(link.to).or_default().push((k, link.from));
        }
    }
    for (to, mut v) in feeding {
        v.sort_unstable();
        l.inputs.insert(to, v.into_iter().map(|(_, f)| f).collect());
    }
    // Events and functions, one under another, in the order they were written.
    let entries: Vec<u32> = g
        .nodes
        .iter()
        .filter(|n| {
            matches!(
                catalog().get(&n.kind).map(|d| &d.shape),
                Some(Shape::Event { .. } | Shape::Builtin(Builtin::Function))
            )
        })
        .map(|n| n.id)
        .collect();
    let mut y = 0.0;
    for e in entries {
        let (_, bottom) = l.chain(e, 0.0, y);
        y = bottom + GAP_Y * 2.0;
    }
    // What no flow reaches: in rows under the rest.
    let mut x = 0.0;
    let mut row_bottom = y;
    for n in &g.nodes {
        if l.pos.contains_key(&n.id) {
            continue;
        }
        let tw = l.tree_width(n.id, &mut HashSet::new());
        let nx = x + tw;
        let top = y + l.note[&n.id];
        l.pos.insert(n.id, [nx, top]);
        let b = l.place_inputs(n.id, nx, top);
        let [w, h] = l.size[&n.id];
        row_bottom = f32::max(row_bottom, b.max(top + h));
        x = nx + w + GAP_X;
        if x > 2400.0 {
            x = 0.0;
            y = row_bottom + GAP_Y;
        }
    }
    for n in &mut g.nodes {
        if let Some(p) = l.pos.get(&n.id) {
            n.pos = [p[0].round(), p[1].round()];
        }
    }
}

impl Layout {
    /// How wide the nodes making `id`'s values (not placed yet) are, side by side.
    fn tree_width(&self, id: u32, seen: &mut HashSet<u32>) -> f32 {
        let mut widest: f32 = 0.0;
        for &src in self.inputs.get(&id).map_or(&[][..], Vec::as_slice) {
            if !self.pure.contains(&src) || self.pos.contains_key(&src) || !seen.insert(src) {
                continue;
            }
            let w = self.size[&src][0] + GAP_X + self.tree_width(src, seen);
            widest = widest.max(w);
        }
        widest
    }

    /// Places the nodes making `id`'s values to the left of `right`, stacked down from
    /// `top`: how far down they go.
    fn place_inputs(&mut self, id: u32, right: f32, top: f32) -> f32 {
        let mut y = top;
        let mut bottom = top;
        let srcs = self.inputs.get(&id).cloned().unwrap_or_default();
        for src in srcs {
            if !self.pure.contains(&src) || self.pos.contains_key(&src) {
                continue;
            }
            let [w, h] = self.size[&src];
            let sy = y + self.note[&src];
            let sx = right - GAP_X - w;
            self.pos.insert(src, [sx, sy]);
            let b = self.place_inputs(src, sx, sy).max(sy + h);
            bottom = bottom.max(b);
            y = b + GAP_IN;
        }
        bottom
    }

    /// Places a flow from `start` on, from (`x`, `y`): how far right and down it goes.
    fn chain(&mut self, start: u32, x: f32, y: f32) -> (f32, f32) {
        let mut x = x;
        let mut right = x;
        let mut bottom = y;
        let mut cur = Some(start);
        while let Some(id) = cur {
            if self.pos.contains_key(&id) {
                break;
            }
            let tw = self.tree_width(id, &mut HashSet::new());
            let nx = x + tw;
            let top = y + self.note[&id];
            self.pos.insert(id, [nx, top]);
            let [w, h] = self.size[&id];
            bottom = bottom.max(self.place_inputs(id, nx, top)).max(top + h);
            right = right.max(nx + w);
            let flows = self.outs.get(&id).cloned().unwrap_or_default();
            let main = ["out", "done"]
                .into_iter()
                .find(|m| flows.iter().any(|f| f == m));
            // What a branch or a loop does: in rows under it, one after another.
            let mut sub_right = nx + w;
            for f in flows.iter().filter(|f| Some(f.as_str()) != main) {
                let Some(&to) = self.flows.get(&(id, f.clone())) else {
                    continue;
                };
                if self.pos.contains_key(&to) {
                    continue;
                }
                let (r, b) = self.chain(to, nx + w + GAP_X, bottom + GAP_Y);
                sub_right = sub_right.max(r);
                bottom = bottom.max(b);
            }
            right = right.max(sub_right);
            x = sub_right + GAP_X;
            cur = main.and_then(|m| self.flows.get(&(id, m.to_owned())).copied());
        }
        (right, bottom)
    }
}
