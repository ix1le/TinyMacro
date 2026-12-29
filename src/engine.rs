use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::{mod_bit, vk_name, Config, HkSlot};
use crate::input_win::{self, RawEv};
use crate::model::*;
use crate::player;
use crate::rec::{build_segments, drop_held_modifiers, RecEv, RecKind};
use crate::timeline::{flatten, Playback, Timed};

const ARM_SECONDS: u64 = 3;
const VK_ESC: u16 = 0x1B;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RecTarget {
    New,
    Segment(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Armed,
    Recording,
    Playing,
}

pub struct RecResult {
    pub target: RecTarget,
    pub segments: Vec<Segment>,
}

pub struct Status {
    pub file_dialog: bool,
    pub pending_open: Option<PathBuf>,
    pub review_recording: bool,
    pub phase: Phase,
    pub text: String,
    pub rec_started: Option<Instant>,
    pub rec_cuts: usize,
    pub next_run: Option<Instant>,
    pub inbox: Option<RecResult>,
    pub capturing: Option<HkSlot>,
    pub cfg_dirty: bool,
}

impl Status {
    pub fn new() -> Self {
        Status {
            file_dialog: false,
            pending_open: None,
            review_recording: false,
            phase: Phase::Idle,
            text: "Ready".to_string(),
            rec_started: None,
            rec_cuts: 0,
            next_run: None,
            inbox: None,
            capturing: None,
            cfg_dirty: false,
        }
    }
}

pub struct Shared {
    pub status: Mutex<Status>,
    pub mac: Mutex<Macro>,
    pub cfg: Mutex<Config>,
}

pub enum Cmd {
    Arm { target: RecTarget },
    FinishRec,
    Play { playback: Playback, countdown: u32 },
    Stop,
    Capture(HkSlot),
    CancelCapture,
}

pub enum Msg {
    Raw(RawEv),
    Cmd(Cmd),
    PlayDone,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

pub fn start(shared: Arc<Shared>, wake: Wake) -> Sender<Msg> {
    let (tx, rx) = channel::<Msg>();

    let sink_tx = tx.clone();
    let input = input_win::spawn_listener(move |ev| {
        let _ = sink_tx.send(Msg::Raw(ev));
    }).map(Some);
    if let Err(e) = &input {
        update(&shared, &wake, |s| s.text = format!("Could not start Raw Input: {e}"));
    }

    let core_tx = tx.clone();
    std::thread::spawn(move || {
        let mut core = Core::new(shared, wake, core_tx, input);
        run(&mut core, rx);
    });
    tx
}

impl Core {
    fn new(
        shared: Arc<Shared>,
        wake: Wake,
        tx: Sender<Msg>,
        input: std::io::Result<Option<input_win::RawInputListener>>,
    ) -> Self {
        Self {
            shared,
            wake,
            tx,
            input,
            phase: Phase::Idle,
            cfg_target: RecTarget::New,
            arm_deadline: None,
            arm_shown: 0,
            capture: None,
            mods: 0,
            swallowed: HashSet::new(),
            rec: None,
            stop: None,
        }
    }
}

fn run(core: &mut Core, rx: Receiver<Msg>) {
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Msg::Raw(ev)) => core.on_raw(ev),
            Ok(Msg::Cmd(c)) => core.on_cmd(c),
            Ok(Msg::PlayDone) => core.on_play_done(),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        core.tick();
    }
}

struct Recording {
    start: Instant,
    events: Vec<RecEv>,
    markers: Vec<f64>,
    target: RecTarget,
    mode: PathMode,
}

struct Core {
    shared: Arc<Shared>,
    wake: Wake,
    tx: Sender<Msg>,
    input: std::io::Result<Option<input_win::RawInputListener>>,
    phase: Phase,
    cfg_target: RecTarget,
    arm_deadline: Option<Instant>,
    arm_shown: u64,
    capture: Option<HkSlot>,
    mods: u16,
    swallowed: HashSet<u16>,
    rec: Option<Recording>,
    stop: Option<Arc<AtomicBool>>,
}

fn update(shared: &Shared, wake: &Wake, f: impl FnOnce(&mut Status)) {
    {
        let mut s = shared.status.lock().unwrap();
        f(&mut s);
    }
    (wake)();
}

impl Core {
    fn set_status(&self, f: impl FnOnce(&mut Status)) {
        update(&self.shared, &self.wake, f);
    }

    fn cfg(&self) -> Config {
        self.shared.cfg.lock().unwrap().clone()
    }

    fn tick(&mut self) {
        if self.phase != Phase::Armed {
            return;
        }
        if let Some(dl) = self.arm_deadline {
            let now = Instant::now();
            if now >= dl {
                self.begin_recording(now);
            } else {
                let left = (dl - now).as_secs() + 1;
                if left != self.arm_shown {
                    self.arm_shown = left;
                    self.set_status(|s| {
                        s.text = format!("Recording starts in {} s — switch to the game", left)
                    });
                }
            }
        }
    }

    fn on_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Arm { target } => {
                if self.phase == Phase::Idle || self.phase == Phase::Armed {
                    self.cancel_capture();
                    self.cfg_target = target;
                    self.arm_deadline = Some(Instant::now() + Duration::from_secs(ARM_SECONDS));
                    self.arm_shown = 0;
                    self.phase = Phase::Armed;
                    self.set_status(|s| {
                        s.phase = Phase::Armed;
                        s.text = "Getting ready to record…".to_string();
                    });
                }
            }
            Cmd::FinishRec => match self.phase {
                Phase::Recording => self.finish_recording(Instant::now()),
                Phase::Armed => self.stop_all(),
                _ => {}
            },
            Cmd::Play { playback, countdown } => self.start_play(playback, countdown),
            Cmd::Stop => self.stop_all(),
            Cmd::CancelCapture => self.cancel_capture(),
            Cmd::Capture(slot) => {
                if self.phase == Phase::Idle {
                    self.capture = Some(slot);
                    self.set_status(move |s| {
                        s.capturing = Some(slot);
                        s.text = "Press a key or combo (Esc to cancel)".to_string();
                    });
                }
            }
        }
    }

    fn cancel_capture(&mut self) {
        if self.capture.take().is_some() {
            self.set_status(|s| {
                s.capturing = None;
                s.text = "Ready".into();
            });
        }
    }

    fn finish_capture(&mut self, slot: HkSlot, vk: u16) {
        self.capture = None;
        self.swallowed.insert(vk & 0xFF);
        if vk == VK_ESC {
            self.set_status(|s| {
                s.capturing = None;
                s.text = "Cancelled".to_string();
            });
            return;
        }
        let busy = match self.cfg().slot_of(vk) {
            Some(other) => other != slot,
            None => false,
        };
        if busy {
            self.set_status(|s| {
                s.capturing = None;
                s.text = "This key is already used by another action".to_string();
            });
            return;
        }
        self.shared.cfg.lock().unwrap().set(slot, vk);
        let name = vk_name(vk);
        self.set_status(move |s| {
            s.capturing = None;
            s.cfg_dirty = true;
            s.text = format!("Hotkey set: {}", name);
        });
    }

    fn on_raw(&mut self, ev: RawEv) {
        match ev {
            RawEv::Key { t, scan, ext, vk, down } => {
                let mb = mod_bit(vk);
                if mb != 0 {
                    if down {
                        self.mods |= mb;
                    } else {
                        self.mods &= !mb;
                    }
                }
                if !down && self.swallowed.remove(&vk) {
                    return;
                }
                if let Some(slot) = self.capture {
                    if mb == 0 && down {
                        if vk == 0x09 && self.mods & crate::config::MOD_ALT != 0 {
                            self.cancel_capture();
                        } else {
                            self.finish_capture(slot, vk | self.mods);
                        }
                    }
                    return;
                }
                if down && self.swallowed.contains(&vk) {
                    return;
                }
                let cfg = self.cfg();
                let combo = cfg.slot_of(vk | self.mods);
                if let Some(slot) = combo.or_else(|| cfg.slot_of(vk)) {
                    if down {
                        if let (Some(_), Some(r)) = (combo, self.rec.as_mut()) {
                            drop_held_modifiers(&mut r.events, self.mods);
                        }
                        self.swallowed.insert(vk);
                        self.hotkey(slot, t);
                    }
                    return;
                }
                self.push_rec(t, RecKind::Key { scan, ext, down });
            }
            RawEv::Move { t, dx, dy, x, y } => {
                let mode = self.rec.as_ref().map(|r| r.mode);
                if let Some(mode) = mode {
                    let kind = match mode {
                        PathMode::Rel => RecKind::Move(dx, dy),
                        PathMode::Abs => RecKind::Move(x, y),
                    };
                    self.push_rec(t, kind);
                }
            }
            RawEv::Btn { t, btn, down, x, y } => {
                self.push_mouse_action(t, x, y, RecKind::Btn { btn, down });
            }
            RawEv::Wheel { t, delta, x, y } => self.push_mouse_action(t, x, y, RecKind::Wheel(delta)),
        }
    }

    fn push_mouse_action(&mut self, t: Instant, x: i32, y: i32, kind: RecKind) {
        if self.rec.as_ref().is_some_and(|r| r.mode == PathMode::Abs) {
            self.push_rec(t, RecKind::Move(x, y));
        }
        self.push_rec(t, kind);
    }

    fn push_rec(&mut self, t: Instant, kind: RecKind) {
        if let Some(r) = self.rec.as_mut() {
            let secs = t.saturating_duration_since(r.start).as_secs_f64();
            r.events.push(RecEv { t: secs, kind });
        }
    }

    fn hotkey(&mut self, slot: HkSlot, t: Instant) {
        {
            let status = self.shared.status.lock().unwrap();
            if status.file_dialog || status.pending_open.is_some() || status.review_recording || status.inbox.is_some() {
                return;
            }
        }
        match slot {
            HkSlot::Rec => match self.phase {
                Phase::Recording => self.finish_recording(t),
                Phase::Idle | Phase::Armed => self.begin_recording(t),
                Phase::Playing => {}
            },
            HkSlot::Cut => {
                if self.phase == Phase::Recording {
                    let mut n = 0;
                    if let Some(r) = self.rec.as_mut() {
                        r.markers.push(t.saturating_duration_since(r.start).as_secs_f64());
                        n = r.markers.len();
                    }
                    self.set_status(|s| {
                        s.rec_cuts = n;
                        s.text = format!("Mark #{}: the segment closes once you release all keys", n);
                    });
                }
            }
            HkSlot::Play => match self.phase {
                Phase::Playing => self.stop_all(),
                Phase::Idle => self.start_play(Playback::All, 0),
                Phase::Armed | Phase::Recording => {}
            },
        }
    }

    fn begin_recording(&mut self, t: Instant) {
        self.cancel_capture();
        self.arm_deadline = None;
        let subscription = match &self.input {
            Ok(Some(input)) => input.subscribe_mouse().map_err(|e| e.to_string()),
            Ok(None) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = subscription {
            self.phase = Phase::Idle;
            self.cfg_target = RecTarget::New;
            self.set_status(|s| {
                s.phase = Phase::Idle;
                s.text = format!("Could not start mouse capture: {e}");
            });
            return;
        }
        let mode = self.cfg().mouse_mode;
        self.rec = Some(Recording {
            start: t,
            events: Vec::new(),
            markers: Vec::new(),
            target: self.cfg_target,
            mode,
        });
        self.phase = Phase::Recording;
        self.set_status(|s| {
            s.phase = Phase::Recording;
            s.rec_started = Some(t);
            s.rec_cuts = 0;
            s.text = "RECORDING".to_string();
        });
    }

    fn finish_recording(&mut self, t: Instant) {
        if let Some(r) = self.rec.take() {
            let mouse_error = self.unsubscribe_mouse();
            let end_t = t.saturating_duration_since(r.start).as_secs_f64();
            let segs = build_segments(&r.events, &r.markers, end_t, r.mode);
            let target = r.target;
            self.phase = Phase::Idle;
            self.cfg_target = RecTarget::New;
            let n = segs.len();
            self.set_status(move |s| {
                s.phase = Phase::Idle;
                s.rec_started = None;
                if n == 0 {
                    s.text = "Empty recording — nothing was captured".to_string();
                } else {
                    s.text = "Recording ready. Press Save.".to_string();
                    s.inbox = Some(RecResult { target, segments: segs });
                }
                if let Some(error) = mouse_error {
                    s.text = format!("{} — {error}", s.text);
                }
            });
        }
    }

    fn unsubscribe_mouse(&self) -> Option<String> {
        let input = self.input.as_ref().ok()?.as_ref()?;
        input.unsubscribe_mouse().err().map(|e| format!("Could not stop mouse capture: {e}"))
    }

    fn start_play(&mut self, playback: Playback, countdown: u32) {
        if self.phase != Phase::Idle {
            return;
        }
        self.cancel_capture();
        let mac = self.shared.mac.lock().unwrap().clone();
        if mac.segments.is_empty() {
            self.set_status(|s| s.text = "Nothing to play: the macro is empty".to_string());
            return;
        }
        let speed = self.cfg().speed.max(0.1);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        self.phase = Phase::Playing;
        self.set_status(|s| {
            s.phase = Phase::Playing;
            s.next_run = None;
        });

        let shared = self.shared.clone();
        let wake = self.wake.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            play_loop(&mac, playback, countdown, speed, &stop, &shared, &wake);
            let _ = tx.send(Msg::PlayDone);
        });
    }

    fn stop_all(&mut self) {
        match self.phase {
            Phase::Playing => {
                if let Some(s) = &self.stop {
                    s.store(true, Ordering::Relaxed);
                }
                self.set_status(|s| s.text = "Stopping…".to_string());
            }
            Phase::Recording => {
                let mouse_error = self.unsubscribe_mouse();
                self.rec = None;
                self.phase = Phase::Idle;
                self.cfg_target = RecTarget::New;
                self.set_status(|s| {
                    s.phase = Phase::Idle;
                    s.rec_started = None;
                    s.text = mouse_error.unwrap_or_else(|| "Recording cancelled".to_string());
                });
            }
            Phase::Armed => {
                self.arm_deadline = None;
                self.phase = Phase::Idle;
                self.cfg_target = RecTarget::New;
                self.set_status(|s| {
                    s.phase = Phase::Idle;
                    s.text = "Cancelled".to_string();
                });
            }
            Phase::Idle => {}
        }
    }

    fn on_play_done(&mut self) {
        let stopped = self.stop.as_ref().map(|s| s.load(Ordering::Relaxed)).unwrap_or(false);
        self.stop = None;
        self.phase = Phase::Idle;
        self.set_status(move |s| {
            s.phase = Phase::Idle;
            s.next_run = None;
            s.text = if stopped { "Stopped".to_string() } else { "Done".to_string() };
        });
    }
}

fn prepare_pass(mac: &Macro, playback: Playback, speed: f64) -> (Vec<Timed>, f64) {
    let (mut events, duration) = flatten(mac, playback);
    for event in &mut events {
        event.t /= speed;
    }
    (events, duration / speed)
}

fn next_pass(playback: Playback, cycle: u32, repeat: u32) -> Option<Playback> {
    if matches!(playback, Playback::Only(_)) || (repeat != 0 && cycle >= repeat) {
        None
    } else {
        Some(Playback::All)
    }
}

fn play_loop(
    mac: &Macro,
    mut playback: Playback,
    countdown: u32,
    speed: f64,
    stop: &AtomicBool,
    shared: &Shared,
    wake: &Wake,
) {
    let mut timer = player::PlaybackTimer::new();
    for sec in (1..=countdown).rev() {
        update(shared, wake, |s| s.text = format!("Starting in {} s — switch to the game", sec));
        if !timer.wait_until(Instant::now(), 1.0, stop) {
            return;
        }
    }

    let (mut tl, mut duration) = prepare_pass(mac, playback, speed);
    if tl.is_empty() {
        update(shared, wake, |s| s.text = "The macro has no actions".to_string());
        return;
    }


    let mut cycle: u32 = 1;
    loop {
        update(shared, wake, |s| {
            s.text = format!("Running pass #{}", cycle);
            s.next_run = None;
        });
        let t0 = Instant::now();
        if !player::play(&tl, duration, stop, &mut timer) {
            return;
        }
        let run_secs = t0.elapsed().as_secs_f64();
        let Some(next) = next_pass(playback, cycle, mac.repeat) else { return };
        if playback != next {
            playback = next;
            (tl, duration) = prepare_pass(mac, playback, speed);
        }

        let interval = mac.interval_min * 60.0;
        let wait = if interval <= 0.0 {
            0.0
        } else if mac.interval_from_start {
            (interval - run_secs).max(0.0)
        } else {
            interval
        };
        if wait > 0.0 {
            let until = Instant::now() + Duration::from_secs_f64(wait);
            update(shared, wake, |s| {
                s.next_run = Some(until);
                s.text = format!("Pass #{} finished, waiting for the next one", cycle);
            });
            if !timer.wait_until(Instant::now(), wait, stop) {
                return;
            }
        }
        cycle += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn core() -> Core {
        let shared = Arc::new(Shared {
            status: Mutex::new(Status::new()),
            mac: Mutex::new(Macro::new()),
            cfg: Mutex::new(Config::new()),
        });
        Core::new(shared, Arc::new(|| {}), channel().0, Ok(None))
    }

    #[test]
    fn wheel_uses_the_cursor_position_only_in_screen_mode() {
        use crate::timeline::Ev;
        for mode in [PathMode::Abs, PathMode::Rel] {
            let mut core = core();
            core.shared.cfg.lock().unwrap().mouse_mode = mode;
            let t = Instant::now();
            core.begin_recording(t);
            core.on_raw(RawEv::Wheel { t, delta: 120, x: 42, y: 21 });
            core.finish_recording(t);
            let mut mac = Macro::new();
            mac.segments = core.shared.status.lock().unwrap().inbox.take().unwrap().segments;
            let events: Vec<_> = flatten(&mac, Playback::All).0.into_iter().map(|e| e.ev).collect();
            match mode {
                PathMode::Abs => assert_eq!(events, [Ev::MoveAbs(42, 21), Ev::Wheel(120)]),
                PathMode::Rel => assert_eq!(events, [Ev::Wheel(120)]),
            }
        }
    }

    #[test]
    fn only_runs_once_and_from_counts_as_the_first_pass() {
        assert_eq!(next_pass(Playback::Only(1), 1, 0), None);
        assert_eq!(next_pass(Playback::Only(1), 1, 3), None);
        assert_eq!(next_pass(Playback::From(1), 1, 0), Some(Playback::All));
        assert_eq!(next_pass(Playback::From(1), 1, 2), Some(Playback::All));
        assert_eq!(next_pass(Playback::All, 2, 2), None);
    }

    #[test]
    fn recording_roundtrip_preserves_both_edge_pauses() {
        let events = [
            RecEv { t: 1.0, kind: RecKind::Wheel(120) },
            RecEv { t: 4.0, kind: RecKind::Wheel(-120) },
        ];
        let mut mac = Macro::new();
        mac.segments = build_segments(&events, &[2.0], 6.0, PathMode::Rel);
        let mac = crate::format::parse(&crate::format::write(&mac)).unwrap();
        assert_eq!(mac.duration(), 6.0);
        let (tl, duration) = prepare_pass(&mac, Playback::All, 2.0);
        assert_eq!((tl[0].t, tl[1].t, duration), (0.5, 2.0, 3.0));
        assert_eq!(flatten(&mac, Playback::Only(1)).1, 0.0);
        assert_eq!(flatten(&mac, Playback::From(1)).1, 2.0);
    }

    #[test]
    fn new_recording_only_replaces_the_macro_after_capturing_actions() {
        let mut core = core();
        let now = Instant::now();
        core.shared.mac.lock().unwrap().segments.push(Segment::new("Previous"));
        core.on_cmd(Cmd::Arm { target: RecTarget::New });
        assert_eq!(core.phase, Phase::Armed);
        core.on_cmd(Cmd::FinishRec);
        assert_eq!(core.phase, Phase::Idle);
        assert!(core.shared.status.lock().unwrap().inbox.is_none());
        core.hotkey(HkSlot::Rec, now);
        assert_eq!(core.phase, Phase::Recording);
        core.hotkey(HkSlot::Rec, now);
        assert!(core.shared.status.lock().unwrap().inbox.is_none());
        assert_eq!(core.shared.mac.lock().unwrap().segments[0].name, "Previous");
        core.hotkey(HkSlot::Rec, now);
        core.on_raw(RawEv::Wheel { t: now, delta: 120, x: 42, y: 21 });
        core.hotkey(HkSlot::Rec, now);
        let status = core.shared.status.lock().unwrap();
        let result = status.inbox.as_ref().unwrap();
        assert_eq!(result.target, RecTarget::New);
        assert!(!result.segments[0].actions.is_empty());
    }

    #[test]
    fn recording_hotkey_does_not_bypass_file_confirmation() {
        let mut core = core();
        core.shared.status.lock().unwrap().pending_open = Some(PathBuf::from("other.macro"));
        core.hotkey(HkSlot::Rec, Instant::now());
        assert_eq!(core.phase, Phase::Idle);
        assert!(core.shared.status.lock().unwrap().pending_open.is_some());
    }

    #[test]
    fn playback_leaves_recording_countdowns_and_targets_untouched() {
        let mut core = core();
        for target in [RecTarget::New, RecTarget::Segment(1)] {
            if target == RecTarget::Segment(1) {
                core.shared.mac.lock().unwrap().segments.push(Segment::new("Previous"));
            }
            core.on_cmd(Cmd::Arm { target });
            let deadline = core.arm_deadline.unwrap();
            core.hotkey(HkSlot::Play, Instant::now());
            core.on_cmd(Cmd::Play { playback: Playback::All, countdown: 0 });
            assert_eq!(core.phase, Phase::Armed);
            assert_eq!(core.shared.status.lock().unwrap().phase, Phase::Armed);
            assert_eq!(core.arm_deadline, Some(deadline));
            core.hotkey(HkSlot::Rec, Instant::now());
            assert_eq!(core.rec.as_ref().unwrap().target, target);
            core.stop_all();
        }
    }

    #[test]
    fn capture_ends_on_exit_record_play_or_alt_tab() {
        let mut core = core();
        for cmd in [Cmd::CancelCapture, Cmd::Play { playback: Playback::All, countdown: 0 },
                    Cmd::Arm { target: RecTarget::New }] {
            core.on_cmd(Cmd::Capture(HkSlot::Cut));
            core.on_cmd(cmd);
            assert!(core.capture.is_none());
            assert!(core.shared.status.lock().unwrap().capturing.is_none());
            core.stop_all();
        }
        core.on_cmd(Cmd::Capture(HkSlot::Cut));
        core.mods = crate::config::MOD_ALT;
        core.on_raw(RawEv::Key { t: Instant::now(), scan: 15, ext: false, vk: 9, down: true });
        assert!(core.capture.is_none());
        assert_eq!(core.cfg().hk_cut, Config::new().hk_cut);
    }
}
