use crate::keys;
use crate::model::*;

pub fn fmt_num(v: f64) -> String {
    let v = if v.abs() < 0.0005 { 0.0 } else { v };
    let mut s = format!("{:.3}", v);
    while s.ends_with('0') {
        let dot = match s.find('.') {
            Some(d) => d,
            None => break,
        };
        if s.len() - dot - 1 <= 2 {
            break;
        }
        s.pop();
    }
    s
}

pub fn write(m: &Macro) -> String {
    let mut o = String::new();
    o.push_str("# TinyMacro.\n");
    o.push_str("# at <seconds from segment start> hold <key> <how long to hold>\n");
    o.push_str("# at <seconds> down|up <mouse button>\n");
    o.push_str("# at <seconds> mouse_path rel|abs ... end   |   at <seconds> wheel <steps>\n");
    o.push_str("# Time inside a segment is local: re-recording a segment does not shift the others.\n\n");
    o.push_str(&format!("repeat {}\n", m.repeat));
    o.push_str(&format!("interval {}\n", fmt_num(m.interval_min)));
    o.push_str(&format!(
        "interval_from_start {}\n\n",
        if m.interval_from_start { "yes" } else { "no" }
    ));
    for s in &m.segments {
        o.push_str(&format!(
            "[segment \"{}\"]  pause_before {}\n",
            s.name.replace('"', "'"),
            fmt_num(s.pause_before)
        ));
        for a in &s.actions {
            match a {
                Action::Hold { at, dur, target } => o.push_str(&format!(
                    "at {:>7} hold {} {}\n",
                    fmt_num(*at),
                    keys::target_name(target),
                    fmt_num(*dur)
                )),
                Action::Button { at, btn, down } => o.push_str(&format!(
                    "at {:>7} {} {}\n",
                    fmt_num(*at),
                    if *down { "down" } else { "up" },
                    keys::target_name(&Target::Mouse(*btn))
                )),
                Action::Wheel { at, delta } => {
                    o.push_str(&format!("at {:>7} wheel {}\n", fmt_num(*at), delta))
                }
                Action::Path { at, mode, points } => {
                    o.push_str(&format!("at {:>7} mouse_path {}\n", fmt_num(*at), mode.name()));
                    for p in points {
                        match mode {
                            PathMode::Rel => o.push_str(&format!(
                                "    {:>6} {:+} {:+}\n",
                                fmt_num(p.dur),
                                p.x,
                                p.y
                            )),
                            PathMode::Abs => o.push_str(&format!(
                                "    {:>6} {} {}\n",
                                fmt_num(p.dur),
                                p.x,
                                p.y
                            )),
                        }
                    }
                    o.push_str("end\n");
                }
            }
        }
        o.push('\n');
    }
    o
}

fn strip_comment(s: &str) -> &str {
    let mut in_q = false;
    for (i, c) in s.char_indices() {
        if c == '"' {
            in_q = !in_q;
        } else if c == '#' && !in_q {
            return &s[..i];
        }
    }
    s
}

const MAX_NUMBER: f64 = 1e9;
const MAX_POINT_SECS: f64 = 3600.0;

fn pf(s: &str, ln: usize) -> Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|v| v.abs() <= MAX_NUMBER)
        .ok_or_else(|| format!("line {}: '{}' is not a valid number", ln, s))
}

fn pi(s: &str, ln: usize) -> Result<i32, String> {
    s.parse::<i32>().map_err(|_| format!("line {}: '{}' is not an integer", ln, s))
}

pub fn parse(text: &str) -> Result<Macro, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut m = Macro::new();
    let mut cur: Option<Segment> = None;
    let mut path_head: Option<(f64, PathMode)> = None;
    let mut path_buf: Vec<PathPoint> = Vec::new();

    for (i, raw) in text.lines().enumerate() {
        let ln = i + 1;
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }

        if path_head.is_some() {
            if line == "end" {
                let (at, mode) = path_head.take().unwrap();
                let points = std::mem::take(&mut path_buf);
                match cur.as_mut() {
                    Some(s) => s.actions.push(Action::Path { at, mode, points }),
                    None => return Err(format!("line {}: mouse_path outside a segment", ln)),
                }
                continue;
            }
            let t: Vec<&str> = line.split_whitespace().collect();
            if t.len() != 3 {
                return Err(format!("line {}: a path point is <seconds> <x> <y>", ln));
            }
            let dur = pf(t[0], ln)?;
            if dur > MAX_POINT_SECS {
                return Err(format!("line {}: a path point is limited to {} seconds", ln, MAX_POINT_SECS));
            }
            let x = pi(t[1], ln)?;
            let y = pi(t[2], ln)?;
            path_buf.push(PathPoint { dur, x, y });
            continue;
        }

        if line.starts_with("[segment") {
            if let Some(s) = cur.take() {
                m.segments.push(s);
            }
            let close = match line.rfind(']') {
                Some(c) => c,
                None => return Err(format!("line {}: missing closing ']'", ln)),
            };
            let name = line["[segment".len()..close].trim().trim_matches('"').to_string();
            let rest: Vec<&str> = line[close + 1..].split_whitespace().collect();
            let mut pause = 0.0;
            let mut j = 0;
            while j < rest.len() {
                if rest[j] == "pause_before" && j + 1 < rest.len() {
                    pause = pf(rest[j + 1], ln)?;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            cur = Some(Segment { name, pause_before: pause, actions: Vec::new() });
            continue;
        }

        let t: Vec<&str> = line.split_whitespace().collect();

        if t[0] == "at" {
            let seg = match cur.as_mut() {
                Some(s) => s,
                None => return Err(format!("line {}: action before the first [segment]", ln)),
            };
            if t.len() < 3 {
                return Err(format!("line {}: expected at <seconds> <action> ...", ln));
            }
            let at = pf(t[1], ln)?;
            match t[2] {
                "hold" => {
                    if t.len() < 5 {
                        return Err(format!("line {}: hold <key> <seconds>", ln));
                    }
                    let target = match keys::parse_target(t[3]) {
                        Some(x) => x,
                        None => return Err(format!("line {}: unknown key '{}'", ln, t[3])),
                    };
                    let dur = pf(t[4], ln)?;
                    seg.actions.push(Action::Hold { at, dur, target });
                }
                "down" | "up" => {
                    let Some(Target::Mouse(btn)) = t.get(3).and_then(|name| keys::parse_target(name)) else {
                        return Err(format!("line {}: expected {} <mouse button>", ln, t[2]));
                    };
                    seg.actions.push(Action::Button { at, btn, down: t[2] == "down" });
                }
                "wheel" => {
                    if t.len() < 4 {
                        return Err(format!("line {}: wheel <steps>", ln));
                    }
                    seg.actions.push(Action::Wheel { at, delta: pi(t[3], ln)? });
                }
                "mouse_path" => {
                    let mode = match t.get(3).copied() {
                        None | Some("rel") => PathMode::Rel,
                        Some("abs") => PathMode::Abs,
                        Some(o) => return Err(format!("line {}: path mode '{}' (expected rel or abs)", ln, o)),
                    };
                    path_head = Some((at, mode));
                    path_buf.clear();
                }
                other => return Err(format!("line {}: unknown action '{}'", ln, other)),
            }
            continue;
        }

        if cur.is_some() {
            return Err(format!("line {}: unrecognized command '{}'", ln, t[0]));
        }
        match t[0] {
            "repeat" => {
                m.repeat = match t.get(1).and_then(|s| s.parse::<u32>().ok()) {
                    Some(v) => v,
                    None => return Err(format!("line {}: repeat <number>", ln)),
                };
            }
            "interval" => {
                m.interval_min = match t.get(1) {
                    Some(s) => pf(s, ln)?,
                    None => return Err(format!("line {}: interval <minutes>", ln)),
                };
            }
            "interval_from_start" => {
                m.interval_from_start =
                    matches!(t.get(1).copied(), Some("yes") | Some("true") | Some("1"));
            }
            other => return Err(format!("line {}: unknown setting '{}'", ln, other)),
        }
    }

    if path_head.is_some() {
        return Err("mouse_path is not closed (missing end line)".to_string());
    }
    if let Some(s) = cur.take() {
        m.segments.push(s);
    }
    for s in m.segments.iter_mut() {
        s.sort();
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "repeat 0\ninterval 30\n\n[segment \"A\"] pause_before 1.5\nat 0.5 hold w 2\nat 1 mouse_path rel\n 0.5 +10 -3\n 0.25 0 5\nend\nat 4 wheel -120\n";

    #[test]
    fn parse_sample() {
        let m = parse(SAMPLE).unwrap();
        assert_eq!(m.repeat, 0);
        assert_eq!(m.segments.len(), 1);
        assert_eq!(m.segments[0].name, "A");
        assert_eq!(m.segments[0].actions.len(), 3);
    }

    #[test]
    fn roundtrip() {
        let m = parse(SAMPLE).unwrap();
        let again = parse(&write(&m)).unwrap();
        assert_eq!(m, again);
    }

    #[test]
    fn errors_have_line_numbers() {
        let e = parse("[segment]\nat 1 hold nosuchkey 1\n").unwrap_err();
        assert!(e.contains("line 2"));
    }
}
