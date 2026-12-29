use std::cmp::Ordering;

use crate::model::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ev {
    Down(Target),
    Up(Target),
    Button { btn: MouseBtn, down: bool },
    Wheel(i32),
    MoveRel(i32, i32),
    MoveAbs(i32, i32),
}

#[derive(Clone, Copy, Debug)]
pub struct Timed {
    pub t: f64,
    pub ev: Ev,
}

const TICK: f64 = 0.008;

fn prio(e: &Ev) -> u8 {
    match e {
        Ev::Up(Target::Mouse(_)) => 3,
        Ev::Down(Target::Mouse(_)) => 4,
        Ev::Up(_) => 0,
        Ev::Down(_) => 1,
        _ => 2,
    }
}

fn steps(dur: f64) -> i64 {
    if dur <= 0.0 {
        1
    } else {
        ((dur / TICK).round() as i64).max(1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Playback {
    All,
    Only(usize),
    From(usize),
}

pub fn flatten(m: &Macro, playback: Playback) -> (Vec<Timed>, f64) {
    let (from, to) = match playback {
        Playback::All => (0, m.segments.len()),
        Playback::Only(i) => (i, i.saturating_add(1)),
        Playback::From(i) => (i, m.segments.len()),
    };
    let to = to.min(m.segments.len());
    let from = from.min(to);
    let mut out: Vec<Timed> = Vec::new();
    let mut prev_end = 0.0f64;
    let mut skip_pause = playback != Playback::All;

    for s in &m.segments[from..to] {
        let start = if skip_pause { 0.0 } else { prev_end + s.pause_before.max(0.0) };
        skip_pause = false;
        for a in &s.actions {
            push_action(&mut out, a, start);
        }
        prev_end = start + s.duration();
        if !matches!(playback, Playback::Only(_)) {
            prev_end += s.pause_after.max(0.0);
        }
    }
    for event in &mut out {
        event.t = (event.t * 1e9).round() / 1e9;
    }
    out.sort_by(|a, b| {
        a.t.partial_cmp(&b.t)
            .unwrap_or(Ordering::Equal)
            .then_with(|| prio(&a.ev).cmp(&prio(&b.ev)))
    });
    (out, prev_end)
}

fn push_action(out: &mut Vec<Timed>, a: &Action, base: f64) {
    match a {
        Action::Hold { at, dur, target } => {
            let t0 = base + at.max(0.0);
            out.push(Timed { t: t0, ev: Ev::Down(*target) });
            out.push(Timed { t: t0 + dur.max(MIN_HOLD), ev: Ev::Up(*target) });
        }
        Action::Button { at, btn, down } => {
            out.push(Timed { t: base + at.max(0.0), ev: Ev::Button { btn: *btn, down: *down } });
        }
        Action::Wheel { at, delta } => {
            out.push(Timed { t: base + at.max(0.0), ev: Ev::Wheel(*delta) });
        }
        Action::Path { at, mode, points } => {
            let mut t = base + at.max(0.0);
            match mode {
                PathMode::Rel => {
                    for p in points {
                        let d = p.dur.max(0.0);
                        let n = steps(d);
                        let (mut px, mut py) = (0i32, 0i32);
                        for k in 1..=n {
                            let tx = ((p.x as i64 * k) / n) as i32;
                            let ty = ((p.y as i64 * k) / n) as i32;
                            let (dx, dy) = (tx - px, ty - py);
                            if dx != 0 || dy != 0 {
                                out.push(Timed { t: t + d * (k as f64) / (n as f64), ev: Ev::MoveRel(dx, dy) });
                            }
                            px = tx;
                            py = ty;
                        }
                        t += d;
                    }
                }
                PathMode::Abs => {
                    let mut prev: Option<(i32, i32)> = None;
                    for p in points {
                        let d = p.dur.max(0.0);
                        match prev {
                            None => out.push(Timed { t: t + d, ev: Ev::MoveAbs(p.x, p.y) }),
                            Some((ax, ay)) => {
                                let n = steps(d);
                                for k in 1..=n {
                                    let x = ax as i64 + ((p.x as i64 - ax as i64) * k) / n;
                                    let y = ay as i64 + ((p.y as i64 - ay as i64) * k) / n;
                                    out.push(Timed {
                                        t: t + d * (k as f64) / (n as f64),
                                        ev: Ev::MoveAbs(x as i32, y as i32),
                                    });
                                }
                            }
                        }
                        t += d;
                        prev = Some((p.x, p.y));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_steps_sum_exactly() {
        let mut m = Macro::new();
        let mut s = Segment::new("t");
        s.actions.push(Action::Path {
            at: 0.0,
            mode: PathMode::Rel,
            points: vec![PathPoint { dur: 0.5, x: 37, y: -13 }, PathPoint { dur: 0.0, x: 5, y: 5 }],
        });
        m.segments.push(s);
        let (tl, _) = flatten(&m, Playback::All);
        let (mut sx, mut sy) = (0, 0);
        for e in &tl {
            if let Ev::MoveRel(dx, dy) = e.ev {
                sx += dx;
                sy += dy;
            }
        }
        assert_eq!((sx, sy), (42, -8));
    }

    #[test]
    fn zero_hold_still_presses_before_releasing() {
        let w = Target::Key { scan: 0x11, ext: false };
        let mut m = Macro::new();
        let mut s = Segment::new("t");
        s.actions.push(Action::Hold { at: 3600.0, dur: 0.0, target: w });
        m.segments.push(s);
        let (tl, _) = flatten(&m, Playback::All);
        assert_eq!(tl[0].ev, Ev::Down(w));
        assert_eq!(tl[1].ev, Ev::Up(w));
    }

    #[test]
    fn mouse_hold_follows_a_simultaneous_jump() {
        let mac = crate::format::parse("[segment]\nat 0 hold mouse_left 1\nat 0 mouse_path abs\n 0 42 21\nend").unwrap();
        let (events, _) = flatten(&mac, Playback::All);
        assert_eq!(events[0].ev, Ev::MoveAbs(42, 21));
        assert_eq!(events[1].ev, Ev::Down(Target::Mouse(MouseBtn::Left)));
    }

    #[test]
    fn up_before_down_at_same_time() {
        let w = Target::Key { scan: 0x11, ext: false };
        let mut m = Macro::new();
        let mut s = Segment::new("t");
        s.actions.push(Action::Hold { at: 0.0, dur: 1.0, target: w });
        s.actions.push(Action::Hold { at: 1.0, dur: 1.0, target: w });
        m.segments.push(s);
        let (tl, total) = flatten(&m, Playback::All);
        assert!((total - 2.0).abs() < 1e-9);
        assert_eq!(tl[1].ev, Ev::Up(w));
        assert_eq!(tl[2].ev, Ev::Down(w));
    }
}
