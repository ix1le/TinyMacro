use std::collections::HashSet;

use crate::config::{MOD_ALT, MOD_CTRL, MOD_SHIFT};
use crate::model::*;

#[derive(Clone, Copy, Debug)]
pub enum RecKind {
    Key { scan: u16, ext: bool, down: bool },
    Btn { btn: MouseBtn, down: bool },
    Wheel(i32),
    Move(i32, i32),
}

#[derive(Clone, Copy, Debug)]
pub struct RecEv {
    pub t: f64,
    pub kind: RecKind,
}

const MOVE_GROUP_GAP: f64 = 0.25;
const RDP_EPS: f64 = 1.5;
const MAX_SIMPLIFY_POINTS: usize = 2048;

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn elapsed_ms(from: f64, to: f64, origin: f64) -> f64 {
    (((to - origin) * 1000.0).round() - ((from - origin) * 1000.0).round()) / 1000.0
}

fn target_of(k: &RecKind) -> Option<(Target, bool)> {
    match *k {
        RecKind::Key { scan, ext, down } => Some((Target::Key { scan, ext }, down)),
        RecKind::Btn { btn, down } => Some((Target::Mouse(btn), down)),
        _ => None,
    }
}

pub fn drop_held_modifiers(events: &mut Vec<RecEv>, mods: u16) {
    const MODIFIERS: [(u16, u16, bool); 6] = [
        (MOD_CTRL, 0x1D, false),
        (MOD_CTRL, 0x1D, true),
        (MOD_SHIFT, 0x2A, false),
        (MOD_SHIFT, 0x36, false),
        (MOD_ALT, 0x38, false),
        (MOD_ALT, 0x38, true),
    ];
    for (bit, scan, ext) in MODIFIERS {
        if mods & bit == 0 {
            continue;
        }
        while let Some(i) = events.iter().rposition(|e| matches!(e.kind, RecKind::Key { scan: s, ext: x, .. } if s == scan && x == ext)) {
            if !matches!(events[i].kind, RecKind::Key { down: true, .. }) {
                break;
            }
            events.remove(i);
        }
    }
}

pub fn build_segments(
    events: &[RecEv],
    markers: &[f64],
    end_t: f64,
    mode: PathMode,
) -> Vec<Segment> {
    let mut groups: Vec<Vec<RecEv>> = Vec::new();
    let mut cur: Vec<RecEv> = Vec::new();
    let mut held: HashSet<Target> = HashSet::new();
    let mut pending = false;
    let mut mi = 0;

    for e in events {
        while mi < markers.len() && markers[mi] <= e.t {
            pending = true;
            mi += 1;
        }
        let was_empty = held.is_empty();
        if let Some((tg, down)) = target_of(&e.kind) {
            if down {
                if !held.insert(tg) {
                    continue;
                }
            } else if !held.remove(&tg) {
                continue;
            }
        }
        if was_empty && pending {
            if !cur.is_empty() {
                groups.push(std::mem::take(&mut cur));
            }
            pending = false;
        }
        cur.push(*e);
    }
    if !cur.is_empty() {
        groups.push(cur);
    }

    let mut segs: Vec<Segment> = Vec::new();
    let mut prev_end_global = 0.0f64;
    for (gi, g) in groups.iter().enumerate() {
        let t0 = g[0].t;
        let mut actions: Vec<Action> = Vec::new();
        let mut downs: Vec<(Target, f64)> = Vec::new();
        let mut moves: Vec<(f64, i32, i32)> = Vec::new();

        for e in g {
            match e.kind {
                RecKind::Key { .. } => {
                    if let Some((tg, down)) = target_of(&e.kind) {
                        if down {
                            downs.push((tg, e.t));
                        } else if let Some(pos) = downs.iter().position(|(t, _)| *t == tg) {
                            let (_, dt) = downs.remove(pos);
                            actions.push(Action::Hold { at: r3(dt - t0), dur: elapsed_ms(dt, e.t, t0), target: tg });
                        }
                    }
                }
                RecKind::Btn { btn, down } => {
                    actions.extend(paths_from_moves(&moves, t0, mode));
                    moves.clear();
                    let target = Target::Mouse(btn);
                    if down {
                        downs.push((target, e.t));
                    } else {
                        downs.retain(|(held, _)| *held != target);
                    }
                    actions.push(Action::Button { at: r3(e.t - t0), btn, down });
                }
                RecKind::Wheel(d) => {
                    actions.extend(paths_from_moves(&moves, t0, mode));
                    moves.clear();
                    actions.push(Action::Wheel { at: r3(e.t - t0), delta: d });
                }
                RecKind::Move(x, y) => moves.push((e.t, x, y)),
            }
        }
        actions.extend(paths_from_moves(&moves, t0, mode));
        for (target, dt) in downs {
            match target {
                Target::Mouse(btn) => actions.push(Action::Button { at: r3(end_t.max(dt) - t0), btn, down: false }),
                Target::Key { .. } => actions.push(Action::Hold { at: r3(dt - t0), dur: elapsed_ms(dt, end_t.max(dt), t0), target }),
            }
        }

        let mut seg = Segment::new(format!("Segment {}", gi + 1));
        seg.actions = actions;
        seg.sort();
        seg.pause_before = r3(if gi == 0 { t0 } else { (t0 - prev_end_global).max(0.0) });
        prev_end_global = t0 + seg.duration();
        segs.push(seg);
    }
    if let Some(last) = segs.last_mut() {
        last.pause_after = r3((end_t - prev_end_global).max(0.0));
    }
    segs
}

fn paths_from_moves(moves: &[(f64, i32, i32)], t0: f64, mode: PathMode) -> Vec<Action> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < moves.len() {
        let mut j = i + 1;
        while j < moves.len() && moves[j].0 - moves[j - 1].0 <= MOVE_GROUP_GAP {
            j += 1;
        }
        let grp = &moves[i..j];
        i = j;
        let t_first = grp[0].0;

        let mut pts: Vec<(f64, f64, f64)> = Vec::new();
        match mode {
            PathMode::Rel => {
                pts.push((t_first, 0.0, 0.0));
                let (mut cx, mut cy) = (0i64, 0i64);
                for &(t, dx, dy) in grp {
                    cx += dx as i64;
                    cy += dy as i64;
                    pts.push((t, cx as f64, cy as f64));
                }
            }
            PathMode::Abs => {
                for &(t, x, y) in grp {
                    pts.push((t, x as f64, y as f64));
                }
            }
        }
        let kept = simplify_path(&pts, RDP_EPS);

        let mut points: Vec<PathPoint> = Vec::new();
        match mode {
            PathMode::Rel => {
                for w in kept.windows(2) {
                    let (ta, xa, ya) = w[0];
                    let (tb, xb, yb) = w[1];
                    let dx = (xb - xa) as i32;
                    let dy = (yb - ya) as i32;
                    let dur = elapsed_ms(ta, tb, t0);
                    if dx == 0 && dy == 0 && dur == 0.0 {
                        continue;
                    }
                    points.push(PathPoint { dur, x: dx, y: dy });
                }
                if points.iter().all(|p| p.x == 0 && p.y == 0) {
                    continue;
                }
            }
            PathMode::Abs => {
                for (k, &(t, x, y)) in kept.iter().enumerate() {
                    let dur = if k == 0 { 0.0 } else { elapsed_ms(kept[k - 1].0, t, t0) };
                    points.push(PathPoint { dur, x: x as i32, y: y as i32 });
                }
            }
        }
        if points.is_empty() {
            continue;
        }
        out.push(Action::Path { at: r3(t_first - t0), mode, points });
    }
    out
}

fn simplify_path(pts: &[(f64, f64, f64)], eps: f64) -> Vec<(f64, f64, f64)> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let mut keep = vec![false; n];
    let mut stack = Vec::new();
    for start in (0..n - 1).step_by(MAX_SIMPLIFY_POINTS - 1) {
        let end = (start + MAX_SIMPLIFY_POINTS - 1).min(n - 1);
        keep[start] = true;
        keep[end] = true;
        stack.push((start, end));
    }
    let max_error_squared = eps * eps;
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (t0, x0, y0) = pts[a];
        let (t1, x1, y1) = pts[b];
        if t0 == t1 {
            keep[a + 1..b].fill(true);
            continue;
        }
        let dx = x1 - x0;
        let dy = y1 - y0;
        let inverse_duration = 1.0 / (t1 - t0);
        let mut worst_error = max_error_squared;
        let mut idx = a;
        for (offset, &(t, x, y)) in pts[a + 1..b].iter().enumerate() {
            let fraction = (t - t0) * inverse_duration;
            let error_x = (x - x0) - dx * fraction;
            let error_y = (y - y0) - dy * fraction;
            let error = error_x * error_x + error_y * error_y;
            if error > worst_error {
                worst_error = error;
                idx = a + 1 + offset;
            }
        }
        if idx != a {
            keep[idx] = true;
            stack.push((a, idx));
            stack.push((idx, b));
        }
    }
    pts.iter().zip(keep.iter()).filter(|(_, k)| **k).map(|(p, _)| *p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(t: f64, scan: u16, down: bool) -> RecEv {
        RecEv { t, kind: RecKind::Key { scan, ext: false, down } }
    }

    #[test]
    fn cut_waits_for_release() {
        let evs = vec![key(1.0, 0x11, true), key(2.0, 0x11, false), key(3.0, 0x1E, true), key(3.5, 0x1E, false)];
        let segs = build_segments(&evs, &[1.5], 4.0, PathMode::Rel);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].actions.len(), 1);
        assert_eq!(segs[1].actions.len(), 1);
        assert!((segs[0].pause_before - 1.0).abs() < 1e-9);
        assert!((segs[1].pause_before - 1.0).abs() < 1e-9);
    }

    #[test]
    fn combo_modifier_is_not_recorded() {
        let mut evs = vec![key(0.0, 0x1D, true), key(0.2, 0x1D, false), key(1.0, 0x11, true), key(1.5, 0x11, false), key(2.0, 0x1D, true), key(2.1, 0x1D, true)];
        drop_held_modifiers(&mut evs, MOD_CTRL);
        assert_eq!(evs.len(), 4);
    }

    #[test]
    fn autorepeat_is_ignored() {
        let evs = vec![key(0.0, 0x11, true), key(0.1, 0x11, true), key(0.2, 0x11, true), key(0.5, 0x11, false)];
        let segs = build_segments(&evs, &[], 1.0, PathMode::Rel);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].actions.len(), 1);
    }

    #[test]
    fn rel_path_keeps_total_delta() {
        let mut evs = Vec::new();
        for i in 0..50 {
            evs.push(RecEv { t: i as f64 * 0.01, kind: RecKind::Move(2, 1) });
        }
        let segs = build_segments(&evs, &[], 1.0, PathMode::Rel);
        assert_eq!(segs.len(), 1);
        if let Action::Path { points, .. } = &segs[0].actions[0] {
            let sx: i32 = points.iter().map(|p| p.x).sum();
            let sy: i32 = points.iter().map(|p| p.y).sum();
            assert_eq!((sx, sy), (100, 50));
        } else {
            panic!("expected a mouse path");
        }
    }

    #[test]
    fn simplification_preserves_speed_and_reversals_on_a_straight_line() {
        let start = (0.0, 0.0, 0.0);
        let end = (2.0, 100.0, 0.0);
        for middle in [(1.0, 20.0, 0.0), (1.0, 500.0, 0.0)] {
            let points = [start, middle, end];
            assert_eq!(simplify_path(&points, RDP_EPS), points);
        }
        assert_eq!(simplify_path(&[start, (1.0, 50.0, 0.0), end], RDP_EPS), [start, end]);
    }

    #[test]
    fn simplification_keeps_one_shared_point_between_blocks() {
        let points: Vec<_> = (0..MAX_SIMPLIFY_POINTS + 1)
            .map(|i| (i as f64, i as f64, 0.0))
            .collect();
        assert_eq!(simplify_path(&points, RDP_EPS), [points[0], points[MAX_SIMPLIFY_POINTS - 1], points[MAX_SIMPLIFY_POINTS]]);
    }

    #[test]
    fn mouse_order_survives_saving_events_in_the_same_millisecond() {
        use crate::{format, timeline};
        use timeline::Ev;

        let btn = MouseBtn::Left;
        let original = [
            RecKind::Move(10, 0),
            RecKind::Btn { btn, down: true },
            RecKind::Move(20, 0),
            RecKind::Btn { btn, down: false },
            RecKind::Move(-5, 0),
        ];
        for mode in [PathMode::Rel, PathMode::Abs] {
            let events: Vec<_> = original.iter().enumerate()
                .map(|(i, &kind)| RecEv { t: 1.0 + i as f64 * 0.0001, kind })
                .collect();
            let mut mac = Macro::new();
            mac.segments = build_segments(&events, &[], 2.0, mode);
            let loaded = format::parse(&format::write(&mac)).unwrap();
            let (events, _) = timeline::flatten(&loaded, timeline::Playback::Only(0));
            let expected = [
                (10, None), (0, Some(true)), (20, None), (0, Some(false)), (-5, None),
            ].map(|(x, down)| match down {
                Some(down) => Ev::Button { btn, down },
                None if mode == PathMode::Rel => Ev::MoveRel(x, 0),
                None => Ev::MoveAbs(x, 0),
            });
            assert!(events.iter().all(|event| event.t == 0.0));
            assert_eq!(events.iter().map(|event| event.ev).collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn path_rounding_uses_elapsed_time_from_segment_start() {
        let moves: Vec<_> = (0..10)
            .map(|i| (i as f64 * 0.0014, if i % 2 == 0 { 0 } else { 100 }, 0))
            .collect();
        let paths = paths_from_moves(&moves, 0.0, PathMode::Abs);
        assert_eq!(paths.len(), 1);
        assert!((paths[0].end() - 0.013).abs() < 1e-9);
    }
}
