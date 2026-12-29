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

const HEADER: &str = "# TinyMacro.
# at <seconds from segment start> hold <key> <how long to hold>
# at <seconds> down|up <mouse button>
# at <seconds> mouse_path rel|abs ... end   |   at <seconds> wheel <delta> (120 per notch)
# Time inside a segment is local: re-recording a segment does not shift the others.

";

fn insert_notes(out: &mut String, start: usize, notes: &[Note]) {
    if notes.is_empty() {
        return;
    }
    let body = out.split_off(start);
    let mut notes = notes.iter().peekable();
    for (row, line) in body.lines().enumerate() {
        while let Some(note) = notes.next_if(|n| n.row == row && !n.inline) {
            out.push_str(&note.text);
            out.push('\n');
        }
        out.push_str(line);
        if let Some(note) = notes.next_if(|n| n.row == row && n.inline) {
            out.push_str("  ");
            out.push_str(&note.text);
        }
        out.push('\n');
    }
    for note in notes {
        out.push_str(&note.text);
        out.push('\n');
    }
}

pub fn write(m: &Macro) -> String {
    let mut o = String::from(HEADER);
    o.push_str(&format!("repeat {}\n", m.repeat));
    o.push_str(&format!("interval {}\n", fmt_num(m.interval_min)));
    o.push_str(&format!(
        "interval_from_start {}\n\n",
        if m.interval_from_start { "yes" } else { "no" }
    ));
    insert_notes(&mut o, HEADER.len(), &m.notes);
    for s in &m.segments {
        let start = o.len();
        o.push_str(&format!("[segment \"{}\"]", s.name.replace('"', "'")));
        if s.pause_before > 0.0 {
            o.push_str(&format!("  pause_before {}", fmt_num(s.pause_before)));
        }
        if s.pause_after > 0.0 {
            o.push_str(&format!(" pause_after {}", fmt_num(s.pause_after)));
        }
        o.push('\n');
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
        insert_notes(&mut o, start, &s.notes);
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

fn parse_time(s: &str, ln: usize, field: &str) -> Result<f64, String> {
    let value = s.parse::<f64>()
        .ok()
        .filter(|v| v.abs() <= MAX_NUMBER)
        .ok_or_else(|| format!("line {}: '{}' is not a valid number", ln, s))?;
    if value < 0.0 {
        return Err(format!("line {ln}: {field} must be 0 or greater"));
    }
    Ok(value)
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
    let mut row = 0;

    for (i, raw) in text.lines().enumerate() {
        let ln = i + 1;
        let content = strip_comment(raw);
        let line = content.trim();
        let comment = &raw[content.len()..];
        let header = line.starts_with("[segment");
        if header {
            row = 0;
        } else if !comment.is_empty() {
            if let Some(s) = cur.as_mut() {
                s.notes.push(Note { row, inline: !line.is_empty(), text: comment.into() });
            } else if !HEADER.lines().any(|h| h == comment)
                && comment != "# at <seconds> mouse_path rel|abs ... end   |   at <seconds> wheel <steps>"
            {
                let setting = match line.split_whitespace().next() {
                    Some("repeat") => 0,
                    Some("interval") => 1,
                    Some("interval_from_start") => 2,
                    _ => row.min(3),
                };
                m.notes.push(Note { row: setting, inline: !line.is_empty(), text: comment.into() });
            }
        }
        if line.is_empty() {
            continue;
        }

        row += 1;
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
            let dur = parse_time(t[0], ln, "path point duration")?;
            if dur > MAX_POINT_SECS {
                return Err(format!("line {}: a path point is limited to {} seconds", ln, MAX_POINT_SECS));
            }
            let x = pi(t[1], ln)?;
            let y = pi(t[2], ln)?;
            path_buf.push(PathPoint { dur, x, y });
            continue;
        }

        if header {
            if let Some(s) = cur.take() {
                m.segments.push(s);
            }
            let close = match line.rfind(']') {
                Some(c) => c,
                None => return Err(format!("line {}: missing closing ']'", ln)),
            };
            let name = line["[segment".len()..close].trim().trim_matches('"').to_string();
            let rest: Vec<&str> = line[close + 1..].split_whitespace().collect();
            let mut segment = Segment::new(name);
            if !comment.is_empty() {
                segment.notes.push(Note { row: 0, inline: true, text: comment.into() });
            }
            for pair in rest.chunks(2) {
                let key = pair[0];
                let value = pair.get(1).ok_or_else(|| format!("line {ln}: missing value for {key}"))?;
                match key {
                    "pause_before" => segment.pause_before = parse_time(value, ln, key)?,
                    "pause_after" => segment.pause_after = parse_time(value, ln, key)?,
                    _ => return Err(format!("line {ln}: unknown segment option '{key}'")),
                }
            }
            cur = Some(segment);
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
            let at = parse_time(t[1], ln, "action time")?;
            match t[2] {
                "hold" => {
                    if t.len() < 5 {
                        return Err(format!("line {}: hold <key> <seconds>", ln));
                    }
                    let target = match keys::parse_target(t[3]) {
                        Some(x) => x,
                        None => return Err(format!("line {}: unknown key '{}'", ln, t[3])),
                    };
                    let dur = parse_time(t[4], ln, "hold duration")?;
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
                        return Err(format!("line {}: wheel <delta> (120 per notch)", ln));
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
                    Some(s) => parse_time(s, ln, "interval")?,
                    None => return Err(format!("line {}: interval <minutes>", ln)),
                };
            }
            "interval_from_start" => {
                m.interval_from_start = match t.get(1).map(|v| v.to_ascii_lowercase()).as_deref() {
                    Some("yes" | "true" | "1") => true,
                    Some("no" | "false" | "0") => false,
                    _ => return Err(format!("line {ln}: expected interval_from_start yes or no")),
                };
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
    m.notes.sort_by_key(|n| (n.row, n.inline));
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
    fn accepts_case_variants_and_rejects_misspelled_options() {
        assert!(parse("interval_from_start Yes").unwrap().interval_from_start);
        assert!(parse("interval_from_start ye").is_err());
        assert!(parse("[segment \"A\"] pause_befor 5").is_err());
        assert!(parse("[segment \"A\"] pause_before").is_err());
    }

    #[test]
    fn saving_twice_keeps_notes_and_updates_the_old_header() {
        let text = "# at <seconds> mouse_path rel|abs ... end   |   at <seconds> wheel <steps>\n# route\ninterval 5 # wait\n[segment \"A#1\"] # start\nat 1 wheel 120 # scroll\nat 0 mouse_path abs\n# point\n0 10 20 # here\nend\n# finish";
        let mut mac = parse(text).unwrap();
        let saved = write(&mac);
        assert_eq!(saved, write(&parse(&saved).unwrap()));
        assert!(saved.contains("interval 5.00  # wait"));
        assert!(saved.contains("wheel 120  # scroll"));
        assert!(saved.contains("10 20  # here"));
        assert!(saved.contains("120 per notch"));
        assert!(!saved.contains("<steps>"));
        mac.replace_segment(0, vec![Segment::new("new")]);
        let redo = write(&mac);
        for note in ["# route", "# wait", "# start", "# scroll", "# point", "# here", "# finish"] {
            assert_eq!(redo.matches(note).count(), 1);
        }
    }

    #[test]
    fn rejects_negative_times_but_accepts_negative_mouse_values() {
        for (text, line, field) in [
            ("[segment]\nat -1 hold w 2", 2, "action time"),
            ("[segment]\nat 0 hold w -2", 2, "hold duration"),
            ("[segment]\nat 0 mouse_path abs\n-1 0 0\nend", 3, "path point duration"),
            ("[segment] pause_before -1", 1, "pause_before"),
            ("[segment] pause_after -1", 1, "pause_after"),
            ("interval -1", 1, "interval"),
        ] {
            assert_eq!(parse(text).unwrap_err(), format!("line {line}: {field} must be 0 or greater"));
        }
        assert!(parse("[segment]\nat 0 mouse_path abs\n0 -30 -40\nend\nat 0 wheel -120").is_ok());
        assert!(parse("[segment]\nat 0 mouse_path rel\n0 -30 -40\nend").is_ok());
    }

    #[test]
    fn errors_have_line_numbers() {
        let e = parse("[segment]\nat 1 hold nosuchkey 1\n").unwrap_err();
        assert!(e.contains("line 2"));
    }
}
