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
pub struct Segment {
    pub name: String,
    pub pause_before: f64,
    pub actions: Vec<Action>,
}

impl Segment {
    #[cfg(test)]
    pub fn new(name: impl Into<String>) -> Self {
        Segment { name: name.into(), pause_before: 0.0, actions: Vec::new() }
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
    pub repeat: u32,
    pub interval_min: f64,
    pub interval_from_start: bool,
    pub segments: Vec<Segment>,
}

impl Macro {
    pub fn new() -> Self {
        Macro { repeat: 1, interval_min: 30.0, interval_from_start: false, segments: Vec::new() }
    }

    pub fn duration(&self) -> f64 {
        let Some((first, rest)) = self.segments.split_first() else {
            return 0.0;
        };
        rest.iter().fold(first.duration(), |elapsed, segment| {
            elapsed + segment.pause_before.max(0.0) + segment.duration()
        })
    }
}
