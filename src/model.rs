pub const MIN_HOLD: f64 = 0.000_001;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseBtn {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Key { scan: u16, ext: bool },
    Mouse(MouseBtn),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathMode {
    Rel,
    Abs,
}

impl PathMode {
    pub fn name(&self) -> &'static str {
        match self {
            PathMode::Rel => "rel",
            PathMode::Abs => "abs",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathPoint {
    pub dur: f64,
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Hold { at: f64, dur: f64, target: Target },
    Button { at: f64, btn: MouseBtn, down: bool },
    Path { at: f64, mode: PathMode, points: Vec<PathPoint> },
    Wheel { at: f64, delta: i32 },
}

impl Action {
    pub fn at(&self) -> f64 {
        match self {
            Action::Hold { at, .. } | Action::Button { at, .. } | Action::Path { at, .. } | Action::Wheel { at, .. } => *at,
        }
    }

    pub fn end(&self) -> f64 {
        match self {
            Action::Hold { at, dur, .. } => *at + dur.max(MIN_HOLD),
            Action::Path { at, points, .. } => *at + points.iter().map(|p| p.dur.max(0.0)).sum::<f64>(),
            Action::Button { at, .. } | Action::Wheel { at, .. } => *at,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub row: usize,
    pub inline: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub notes: Vec<Note>,
    pub name: String,
    pub pause_before: f64,
    pub pause_after: f64,
    pub actions: Vec<Action>,
}

impl Segment {
    pub fn new(name: impl Into<String>) -> Self {
        Segment { name: name.into(), pause_before: 0.0, pause_after: 0.0, actions: Vec::new(), notes: Vec::new() }
    }

    pub fn duration(&self) -> f64 {
        self.actions.iter().map(|a| a.end()).fold(0.0, f64::max)
    }

    pub fn sort(&mut self) {
        self.actions
            .sort_by(|a, b| a.at().partial_cmp(&b.at()).unwrap_or(std::cmp::Ordering::Equal));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Macro {
    pub notes: Vec<Note>,
    pub repeat: u32,
    pub interval_min: f64,
    pub interval_from_start: bool,
    pub segments: Vec<Segment>,
}

impl Macro {
    pub fn new() -> Self {
        Macro { repeat: 1, interval_min: 30.0, interval_from_start: false, segments: Vec::new(), notes: Vec::new() }
    }

    pub fn duration(&self) -> f64 {
        self.segments.iter().fold(0.0, |elapsed, segment| {
            elapsed + segment.pause_before.max(0.0) + segment.duration() + segment.pause_after.max(0.0)
        })
    }

    pub fn replace_segment(&mut self, index: usize, mut parts: Vec<Segment>) {
        let Some(old) = self.segments.get(index) else { return };
        let Some(first) = parts.first_mut() else { return };
        first.name.clone_from(&old.name);
        first.notes.clone_from(&old.notes);
        for note in &mut first.notes {
            if note.row > 0 {
                note.row = 1;
                note.inline = false;
            }
        }
        first.pause_before = old.pause_before;
        if let Some(last) = parts.last_mut() {
            last.pause_after = old.pause_after;
        }
        let mut suffix = 2;
        for part in parts.iter_mut().skip(1) {
            loop {
                let candidate = format!("{}.{suffix}", old.name);
                suffix += 1;
                if !self.segments.iter().any(|s| s.name == candidate) {
                    part.name = candidate;
                    break;
                }
            }
        }
        self.segments.splice(index..=index, parts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redo_keeps_pauses_and_skips_taken_names() {
        let mut mac = Macro::new();
        mac.segments = vec![Segment::new("Route"), Segment::new("Route.2")];
        mac.segments[0].pause_before = 1.0;
        mac.segments[0].pause_after = 2.0;
        mac.replace_segment(0, vec![Segment::new("Segment 1"), Segment::new("Segment 2")]);
        let names: Vec<_> = mac.segments.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Route", "Route.3", "Route.2"]);
        assert_eq!(mac.segments[0].pause_before, 1.0);
        assert_eq!(mac.segments[1].pause_after, 2.0);
    }
}
