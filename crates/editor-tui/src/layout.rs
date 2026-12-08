//! The editor area's layout: a tree of splits whose leaves are editor groups.

pub type GroupId = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Children side by side.
    Horizontal,
    /// Children stacked.
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    fn axis(self) -> Axis {
        match self {
            Direction::Left | Direction::Right => Axis::Horizontal,
            Direction::Up | Direction::Down => Axis::Vertical,
        }
    }

    fn after(self) -> bool {
        matches!(self, Direction::Right | Direction::Down)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Group(GroupId),
    /// Children with their relative sizes.
    Split(Axis, Vec<(Node, f32)>),
}

/// Smallest share a group keeps when a neighbour grows.
const MIN_WEIGHT: f32 = 0.1;

#[derive(Clone, Debug)]
pub struct Layout {
    root: Node,
}

impl Layout {
    pub fn new(group: GroupId) -> Self {
        Self {
            root: Node::Group(group),
        }
    }

    /// Groups in visual order: left to right, top to bottom.
    pub fn groups(&self) -> Vec<GroupId> {
        let mut out = Vec::new();

        collect(&self.root, &mut out);

        out
    }

    /// Puts `new` next to `target` on the side `dir`, taking half of its space.
    pub fn split(&mut self, target: GroupId, new: GroupId, dir: Direction) {
        split(&mut self.root, target, new, dir);
    }

    /// Removes a group; its space goes to its siblings. The last group is never removed.
    pub fn remove(&mut self, group: GroupId) {
        if self.root != Node::Group(group) {
            remove(&mut self.root, group);
        }
    }

    pub fn swap(&mut self, a: GroupId, b: GroupId) {
        swap(&mut self.root, a, b);
    }

    /// `workbench.action.toggleEditorGroupLayout`: flips the outermost split.
    pub fn toggle_axis(&mut self) {
        if let Node::Split(axis, _) = &mut self.root {
            *axis = match axis {
                Axis::Horizontal => Axis::Vertical,
                Axis::Vertical => Axis::Horizontal,
            };
        }
    }

    /// Grows (or with a negative `delta`, shrinks) a group within its split by a share of it.
    pub fn resize(&mut self, group: GroupId, delta: f32) {
        resize(&mut self.root, group, delta);
    }

    /// The tree as JSON, for session restore: a group ID, or
    /// `{"axis": "horizontal"|"vertical", "children": [[node, weight], ...]}`.
    pub fn to_json(&self) -> serde_json::Value {
        node_json(&self.root)
    }

    /// A layout from `to_json`, or `None` when it is not one.
    pub fn from_json(value: &serde_json::Value) -> Option<Self> {
        node_from(value).map(|root| Self { root })
    }

    /// Each group's area. Side-by-side groups leave one column between them for a divider.
    pub fn rects(&self, area: Rect) -> Vec<(GroupId, Rect)> {
        let mut out = Vec::new();

        place(&self.root, area, &mut out);

        out
    }

    /// The group next to `group` in direction `dir`, judged by position on screen.
    pub fn neighbor(&self, group: GroupId, dir: Direction) -> Option<GroupId> {
        let area = Rect {
            x: 0,
            y: 0,
            width: 1000,
            height: 1000,
        };

        let rects = self.rects(area);

        let (_, from) = rects.iter().find(|(g, _)| *g == group)?;

        let overlap = |a0: u16, a1: u16, b0: u16, b1: u16| a1.min(b1).saturating_sub(a0.max(b0));

        rects
            .iter()
            .filter(|(g, _)| *g != group)
            .filter_map(|(g, r)| {
                let (gap, shared) = match dir {
                    Direction::Right if r.x >= from.x + from.width => (
                        r.x - (from.x + from.width),
                        overlap(r.y, r.y + r.height, from.y, from.y + from.height),
                    ),
                    Direction::Left if r.x + r.width <= from.x => (
                        from.x - (r.x + r.width),
                        overlap(r.y, r.y + r.height, from.y, from.y + from.height),
                    ),
                    Direction::Down if r.y >= from.y + from.height => (
                        r.y - (from.y + from.height),
                        overlap(r.x, r.x + r.width, from.x, from.x + from.width),
                    ),
                    Direction::Up if r.y + r.height <= from.y => (
                        from.y - (r.y + r.height),
                        overlap(r.x, r.x + r.width, from.x, from.x + from.width),
                    ),
                    _ => return None,
                };

                (shared > 0).then_some((gap, u16::MAX - shared, *g))
            })
            .min()
            .map(|(_, _, g)| g)
    }
}

fn node_json(node: &Node) -> serde_json::Value {
    match node {
        Node::Group(g) => serde_json::json!(g),
        Node::Split(axis, children) => serde_json::json!({
            "axis": if *axis == Axis::Horizontal { "horizontal" } else { "vertical" },
            "children": children
                .iter()
                .map(|(c, w)| serde_json::json!([node_json(c), w]))
                .collect::<Vec<_>>(),
        }),
    }
}

fn node_from(value: &serde_json::Value) -> Option<Node> {
    if let Some(g) = value.as_u64() {
        return Some(Node::Group(GroupId::try_from(g).ok()?));
    }

    let axis = match value.get("axis")?.as_str()? {
        "horizontal" => Axis::Horizontal,
        "vertical" => Axis::Vertical,
        _ => return None,
    };

    let children = value
        .get("children")?
        .as_array()?
        .iter()
        .map(|pair| {
            let node = node_from(pair.get(0)?)?;

            let weight = pair.get(1)?.as_f64()? as f32;

            (weight > 0.0).then_some((node, weight))
        })
        .collect::<Option<Vec<_>>>()?;

    (children.len() >= 2).then_some(Node::Split(axis, children))
}

fn collect(node: &Node, out: &mut Vec<GroupId>) {
    match node {
        Node::Group(g) => out.push(*g),
        Node::Split(_, children) => children.iter().for_each(|(c, _)| collect(c, out)),
    }
}

fn split(node: &mut Node, target: GroupId, new: GroupId, dir: Direction) -> bool {
    match node {
        Node::Group(g) if *g == target => {
            let pair = [(Node::Group(target), 1.0), (Node::Group(new), 1.0)];

            let children = if dir.after() {
                pair.into()
            } else {
                pair.into_iter().rev().collect()
            };

            *node = Node::Split(dir.axis(), children);

            true
        }
        Node::Group(_) => false,
        Node::Split(axis, children) => {
            // In a split along the same axis, the new group becomes a sibling.
            if *axis == dir.axis()
                && let Some(i) = children.iter().position(|(c, _)| *c == Node::Group(target))
            {
                children[i].1 /= 2.0;

                let weight = children[i].1;

                let at = if dir.after() { i + 1 } else { i };

                children.insert(at, (Node::Group(new), weight));

                return true;
            }

            children.iter_mut().any(|(c, _)| split(c, target, new, dir))
        }
    }
}

fn remove(node: &mut Node, group: GroupId) -> bool {
    let Node::Split(_, children) = node else {
        return false;
    };

    let removed = match children.iter().position(|(c, _)| *c == Node::Group(group)) {
        Some(i) => {
            children.remove(i);

            true
        }
        None => children.iter_mut().any(|(c, _)| remove(c, group)),
    };

    // A split left with one child is replaced by that child.
    for (child, _) in children.iter_mut() {
        if let Node::Split(_, inner) = child
            && inner.len() == 1
        {
            let only = inner.remove(0).0;

            *child = only;
        }
    }

    if children.len() == 1 {
        let only = children.remove(0).0;

        *node = only;
    }

    removed
}

fn swap(node: &mut Node, a: GroupId, b: GroupId) {
    match node {
        Node::Group(g) if *g == a => *g = b,
        Node::Group(g) if *g == b => *g = a,
        Node::Group(_) => {}
        Node::Split(_, children) => children.iter_mut().for_each(|(c, _)| swap(c, a, b)),
    }
}

fn resize(node: &mut Node, group: GroupId, delta: f32) -> bool {
    let Node::Split(_, children) = node else {
        return false;
    };

    let Some(i) = children.iter().position(|(c, _)| contains(c, group)) else {
        return false;
    };

    if children[i].0 != Node::Group(group) {
        return resize(&mut children[i].0, group, delta);
    }

    let total: f32 = children.iter().map(|(_, w)| w).sum();

    let old = children[i].1;

    let max = total * (1.0 - MIN_WEIGHT * (children.len() - 1) as f32);

    let new = (old + delta * total).clamp(MIN_WEIGHT * total, max.max(MIN_WEIGHT * total));

    // The siblings shrink or grow together so the total stays the same.
    let scale = (total - new) / (total - old);

    for (j, (_, w)) in children.iter_mut().enumerate() {
        *w = if j == i { new } else { *w * scale };
    }

    true
}

fn contains(node: &Node, group: GroupId) -> bool {
    match node {
        Node::Group(g) => *g == group,
        Node::Split(_, children) => children.iter().any(|(c, _)| contains(c, group)),
    }
}

fn place(node: &Node, area: Rect, out: &mut Vec<(GroupId, Rect)>) {
    let Node::Split(axis, children) = node else {
        if let Node::Group(g) = node {
            out.push((*g, area));
        }

        return;
    };

    let (size, gaps) = match axis {
        Axis::Horizontal => (area.width, children.len().saturating_sub(1) as u16),
        Axis::Vertical => (area.height, 0),
    };

    let space = size.saturating_sub(gaps);

    let total: f32 = children.iter().map(|(_, w)| w).sum();

    let mut offset = 0u16;

    let mut used = 0u16;

    for (i, (child, weight)) in children.iter().enumerate() {
        let share = if i + 1 == children.len() {
            space - used.min(space)
        } else {
            ((f32::from(space) * weight / total) as u16).min(space - used.min(space))
        };

        let rect = match axis {
            Axis::Horizontal => Rect {
                x: area.x + offset,
                width: share,
                ..area
            },
            Axis::Vertical => Rect {
                y: area.y + offset,
                height: share,
                ..area
            },
        };

        place(child, rect, out);

        used += share;

        offset += share + u16::from(*axis == Axis::Horizontal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip() {
        let mut layout = Layout::new(1);

        layout.split(1, 2, Direction::Right);

        layout.split(2, 3, Direction::Down);

        layout.resize(1, 0.2);

        let back = Layout::from_json(&layout.to_json()).unwrap();

        assert_eq!(back.rects(AREA), layout.rects(AREA));

        assert!(Layout::from_json(&serde_json::json!({"axis": "x"})).is_none());

        assert!(
            Layout::from_json(&serde_json::json!({"axis": "vertical", "children": [[1, 1.0]]}))
                .is_none()
        );
    }

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 81,
        height: 40,
    };

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn split_right_then_down() {
        let mut layout = Layout::new(1);

        layout.split(1, 2, Direction::Right);

        assert_eq!(
            layout.rects(AREA),
            [(1, rect(0, 0, 40, 40)), (2, rect(41, 0, 40, 40))]
        );

        layout.split(2, 3, Direction::Down);

        assert_eq!(
            layout.rects(AREA),
            [
                (1, rect(0, 0, 40, 40)),
                (2, rect(41, 0, 40, 20)),
                (3, rect(41, 20, 40, 20))
            ]
        );

        assert_eq!(layout.groups(), [1, 2, 3]);

        // Splitting along the same axis adds a sibling sharing the target's space.
        layout.split(1, 4, Direction::Left);

        assert_eq!(layout.groups(), [4, 1, 2, 3]);

        assert_eq!(layout.rects(AREA)[0], (4, rect(0, 0, 19, 40)));
    }

    #[test]
    fn neighbors_follow_the_screen() {
        let mut layout = Layout::new(1);

        layout.split(1, 2, Direction::Right);

        layout.split(2, 3, Direction::Down);

        assert_eq!(layout.neighbor(1, Direction::Right), Some(2));

        assert_eq!(layout.neighbor(3, Direction::Left), Some(1));

        assert_eq!(layout.neighbor(2, Direction::Down), Some(3));

        assert_eq!(layout.neighbor(3, Direction::Up), Some(2));

        assert_eq!(layout.neighbor(1, Direction::Left), None);

        assert_eq!(layout.neighbor(1, Direction::Down), None);
    }

    #[test]
    fn remove_collapses_single_child_splits() {
        let mut layout = Layout::new(1);

        layout.split(1, 2, Direction::Right);

        layout.split(2, 3, Direction::Down);

        layout.remove(3);

        assert_eq!(
            layout.rects(AREA),
            [(1, rect(0, 0, 40, 40)), (2, rect(41, 0, 40, 40))]
        );

        layout.remove(1);

        assert_eq!(layout.rects(AREA), [(2, AREA)]);

        // The last group stays.
        layout.remove(2);

        assert_eq!(layout.groups(), [2]);
    }

    #[test]
    fn swap_resize_and_toggle() {
        let mut layout = Layout::new(1);

        layout.split(1, 2, Direction::Right);

        layout.swap(1, 2);

        assert_eq!(layout.groups(), [2, 1]);

        layout.resize(2, 0.25);

        assert_eq!(layout.rects(AREA)[0].1.width, 60);

        layout.resize(2, 1.0);

        // Capped so the other group keeps its minimum share.
        assert_eq!(layout.rects(AREA)[0].1.width, 72);

        layout.toggle_axis();

        assert_eq!(layout.rects(AREA)[1].1.y, 36);
    }
}
