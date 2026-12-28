use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::{mod_bit, vk_name, Config, HkSlot};
use crate::input_win::{self, RawEv};
use crate::model::*;
use crate::player;
use crate::rec::{build_segments, drop_held_modifiers, RecEv, RecKind};
use crate::timeline::flatten;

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
    Play { from: usize, to: usize, countdown: u32 },
    Stop,
    Capture(HkSlot),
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
    input_win::spawn_listener(move |ev| {
        let _ = sink_tx.send(Msg::Raw(ev));
    });

    let core_tx = tx.clone();
    std::thread::spawn(move || {
        let mut core = Core {
            shared,
            wake,
            tx: core_tx,
            phase: Phase::Idle,
            cfg_target: RecTarget::New,
            arm_deadline: None,
            arm_shown: 0,
            capture: None,
            mods: 0,
            swallowed: HashSet::new(),
            rec: None,
            stop: None,
        };
        run(&mut core, rx);
    });
    tx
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
            Cmd::Play { from, to, countdown } => {
                if self.phase == Phase::Idle || self.phase == Phase::Armed {
                    self.arm_deadline = None;
                    self.start_play(from, to, countdown);
                }
            }
            Cmd::Stop => self.stop_all(),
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
                if let Some(slot) = self.capture {
                    if mb == 0 && down {
                        let code = vk | self.mods;
                        self.finish_capture(slot, code);
                    }
                    return;
                }
                if !down && self.swallowed.remove(&vk) {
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
                let mode = self.rec.as_ref().map(|r| r.mode);
                if let Some(mode) = mode {
                    if mode == PathMode::Abs {
                        self.push_rec(t, RecKind::Move(x, y));
                    }
                    self.push_rec(t, RecKind::Btn { btn, down });
                }
            }
            RawEv::Wheel { t, delta } => self.push_rec(t, RecKind::Wheel(delta)),
        }
    }

    fn push_rec(&mut self, t: Instant, kind: RecKind) {
        if let Some(r) = self.rec.as_mut() {
            let secs = t.saturating_duration_since(r.start).as_secs_f64();
            r.events.push(RecEv { t: secs, kind });
        }
    }

    fn hotkey(&mut self, slot: HkSlot, t: Instant) {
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
                Phase::Idle | Phase::Armed => {
                    self.arm_deadline = None;
                    self.start_play(0, usize::MAX, 0);
                }
                Phase::Recording => {}
            },
        }
    }

    fn begin_recording(&mut self, t: Instant) {
        let mode = self.cfg().mouse_mode;
        self.arm_deadline = None;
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
            });
        }
    }

    fn start_play(&mut self, from: usize, to: usize, countdown: u32) {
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
            play_loop(&mac, from, to, countdown, speed, &stop, &shared, &wake);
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
                self.rec = None;
                self.phase = Phase::Idle;
                self.cfg_target = RecTarget::New;
                self.set_status(|s| {
                    s.phase = Phase::Idle;
                    s.rec_started = None;
                    s.text = "Recording cancelled".to_string();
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

#[allow(clippy::too_many_arguments)]
fn play_loop(
    mac: &Macro,
    from: usize,
    to: usize,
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

    let (mut tl, _total) = flatten(mac, from, to);
    if tl.is_empty() {
        update(shared, wake, |s| s.text = "The macro has no actions".to_string());
        return;
    }
    if (speed - 1.0).abs() > 1e-9 {
        for e in tl.iter_mut() {
            e.t /= speed;
        }
    }

    let mut cycle: u32 = 1;
    loop {
        update(shared, wake, |s| {
            s.text = format!("Running pass #{}", cycle);
            s.next_run = None;
        });
        let t0 = Instant::now();
        if !player::play(&tl, stop, &mut timer) {
            return;
        }
        let run_secs = t0.elapsed().as_secs_f64();
        if mac.repeat != 0 && cycle >= mac.repeat {
            return;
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
