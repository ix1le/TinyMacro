use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub use crate::config::HkSlot as Slot;
use crate::config::{vk_name, Config};
pub use crate::engine::Phase;
use crate::engine::{Cmd, Msg, RecTarget, Shared};
use crate::model::*;
pub use crate::model::PathMode as Mouse;
use crate::{engine, store, timeline};

pub struct Doc {
    mac: Macro,
    path: Option<PathBuf>,
    dirty: bool,
    mtime: Option<SystemTime>,
    last_poll: Instant,
    total_secs: f64,
    toast: String,
}

impl Doc {
    fn new() -> Self {
        Doc {
            mac: Macro::new(),
            path: None,
            dirty: false,
            mtime: None,
            last_poll: Instant::now(),
            total_secs: 0.0,
            toast: String::new(),
        }
    }

    fn sync(&mut self, shared: &Shared) {
        self.total_secs = timeline::flatten(&self.mac, 0, usize::MAX).1;
        *shared.mac.lock().unwrap() = self.mac.clone();
        if self.dirty && !self.mac.segments.is_empty() {
            store::backup_last(&self.mac);
        } else {
            store::remove_backup();
        }
    }

    fn restore(&mut self, shared: &Shared) {
        if let Some(m) = store::load_backup() {
            self.mac = m;
            self.dirty = true;
            self.sync(shared);
        } else if let Some(p) = store::last_file() {
            self.load_path(p, shared);
        }
    }

    fn file_name(&self) -> String {
        match &self.path {
            Some(p) => p.file_name().and_then(|n| n.to_str()).unwrap_or("macro").to_string(),
            None => String::new(),
        }
    }

    fn load_path(&mut self, p: PathBuf, shared: &Shared) {
        match store::load_macro(&p) {
            Ok(m) => {
                self.mac = m;
                self.mtime = store::mtime(&p);
                store::remember_file(&p);
                self.path = Some(p);
                self.dirty = false;
                self.sync(shared);
                self.toast.clear();
            }
            Err(e) => self.toast = format!("Could not open: {}", e),
        }
    }

    fn save_to(&mut self, p: PathBuf) {
        match store::save_macro(&p, &self.mac) {
            Ok(()) => {
                self.mtime = store::mtime(&p);
                store::remember_file(&p);
                self.path = Some(p);
                self.dirty = false;
                store::remove_backup();
                self.toast.clear();
            }
            Err(e) => self.toast = format!("Save failed: {}", e),
        }
    }

    fn poll_inbox(&mut self, shared: &Shared) {
        let res = shared.status.lock().unwrap().inbox.take();
        let r = match res {
            Some(r) => r,
            None => return,
        };
        match r.target {
            RecTarget::New => {
                let mut m = Macro::new();
                m.repeat = self.mac.repeat;
                m.interval_min = self.mac.interval_min;
                m.interval_from_start = self.mac.interval_from_start;
                m.segments = r.segments;
                self.mac = m;
                self.path = None;
                self.mtime = None;
                self.dirty = true;
                self.sync(shared);
                self.toast.clear();
            }
            RecTarget::Segment(i) => {
                if i < self.mac.segments.len() {
                    let old = self.mac.segments[i].clone();
                    let mut segs = r.segments;
                    if let Some(f) = segs.first_mut() {
                        f.name = old.name.clone();
                        f.pause_before = old.pause_before;
                    }
                    self.mac.segments.splice(i..=i, segs);
                    self.dirty = true;
                    self.sync(shared);
                    self.toast.clear();
                }
            }
        }
    }

    fn check_external(&mut self, shared: &Shared) {
        if self.last_poll.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.last_poll = Instant::now();
        if self.dirty {
            return;
        }
        if let Some(p) = self.path.clone() {
            let m = store::mtime(&p);
            if m.is_some() && m != self.mtime {
                self.mtime = m;
                match store::load_macro(&p) {
                    Ok(mac) => {
                        self.mac = mac;
                        self.sync(shared);
                        self.toast.clear();
                    }
                    Err(e) => self.toast = format!("File error: {}", e),
                }
            }
        }
    }
}

#[derive(PartialEq)]
pub struct SegView {
    pub name: String,
    pub dur: f64,
}

#[derive(PartialEq)]
pub struct CfgView {
    pub rec: String,
    pub play: String,
    pub cut: String,
    pub speed: f64,
    pub mouse: Mouse,
    pub always_on_top: bool,
}

#[derive(PartialEq)]
pub struct State {
    pub phase: Phase,
    pub text: String,
    pub rec_elapsed: f64,
    pub rec_cuts: usize,
    pub next_run: Option<u64>,
    pub capturing: Option<Slot>,
    pub file_name: Option<String>,
    pub has_path: bool,
    pub dirty: bool,
    pub total_secs: f64,
    pub toast: String,
    pub cfg: CfgView,
    pub repeat: u32,
    pub interval_min: f64,
    pub interval_from_start: bool,
    pub segments: Vec<SegView>,
}

#[derive(Clone, Copy)]
pub enum SegKind {
    Rerecord,
    Only,
    From,
}

pub enum Command {
    OpenFile,
    SaveFile,
    EditFile,
    OpenMacrosDir,
    RecordClick,
    PlayClick,
    CaptureHotkey(Slot),
    SegmentAction { index: usize, kind: SegKind },
    Speed(f64),
    Repeat(u32),
    IntervalMin(f64),
    FromStart(bool),
    MouseMode(Mouse),
    AlwaysOnTop(bool),
}

pub struct Backend {
    shared: Arc<Shared>,
    tx: Sender<Msg>,
    doc: Mutex<Doc>,
    dialog: AtomicBool,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Backend {
    pub fn start() -> (Arc<Backend>, async_channel::Receiver<()>) {
        let shared = Arc::new(Shared {
            status: Mutex::new(engine::Status::new()),
            mac: Mutex::new(Macro::new()),
            cfg: Mutex::new(store::load_config()),
        });
        let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
        let wake_tx = Mutex::new(wake_tx);
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = wake_tx.lock().unwrap().send(());
        });
        let tx = engine::start(shared.clone(), wake.clone());
        let mut doc = Doc::new();
        doc.restore(&shared);
        let backend = Arc::new(Backend {
            shared,
            tx,
            doc: Mutex::new(doc),
            dialog: AtomicBool::new(false),
            wake,
        });

        let (ui_tx, ui_rx) = async_channel::bounded(1);
        let pump = backend.clone();
        std::thread::spawn(move || {
            let mut last = None;
            loop {
                pump.tick();
                let view = pump.view();
                if last.as_ref() != Some(&view) {
                    last = Some(view);
                    let _ = ui_tx.try_send(());
                }
                let _ = wake_rx.recv_timeout(Duration::from_millis(150));
                while wake_rx.try_recv().is_ok() {}
            }
        });
        (backend, ui_rx)
    }

    pub fn shutdown(&self) {
        self.send(Cmd::Stop);
        let deadline = Instant::now() + Duration::from_millis(500);
        while self.phase() == Phase::Playing && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.send(Msg::Cmd(c));
    }

    fn phase(&self) -> Phase {
        self.shared.status.lock().unwrap().phase
    }

    fn tick(&self) {
        let cfg_dirty = std::mem::take(&mut self.shared.status.lock().unwrap().cfg_dirty);
        if cfg_dirty {
            let cfg = self.shared.cfg.lock().unwrap().clone();
            store::save_config(&cfg);
        }
        let mut d = self.doc.lock().unwrap();
        d.poll_inbox(&self.shared);
        d.check_external(&self.shared);
    }

    pub fn view(&self) -> State {
        let (phase, text, rec_elapsed, rec_cuts, next_run, capturing) = {
            let s = self.shared.status.lock().unwrap();
            (
                s.phase,
                s.text.clone(),
                s.rec_started.map_or(0.0, |t| t.elapsed().as_secs_f64()),
                s.rec_cuts,
                s.next_run.map(|n| n.saturating_duration_since(Instant::now()).as_secs()),
                s.capturing,
            )
        };
        let cfg = self.shared.cfg.lock().unwrap().clone();
        let d = self.doc.lock().unwrap();
        State {
            phase,
            text,
            rec_elapsed,
            rec_cuts,
            next_run,
            capturing,
            file_name: d.path.as_ref().map(|_| d.file_name()),
            has_path: d.path.is_some(),
            dirty: d.dirty,
            total_secs: d.total_secs,
            toast: d.toast.clone(),
            cfg: CfgView {
                rec: vk_name(cfg.hk_rec),
                play: vk_name(cfg.hk_play),
                cut: vk_name(cfg.hk_cut),
                speed: cfg.speed,
                mouse: cfg.mouse_mode,
                always_on_top: cfg.always_on_top,
            },
            repeat: d.mac.repeat,
            interval_min: d.mac.interval_min,
            interval_from_start: d.mac.interval_from_start,
            segments: d.mac.segments.iter().map(|s| SegView { name: s.name.clone(), dur: s.duration() }).collect(),
        }
    }

    fn dialog(self: &Arc<Self>, f: impl FnOnce(&Backend) + Send + 'static) {
        if self.dialog.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            f(&this);
            this.dialog.store(false, Ordering::SeqCst);
            (this.wake)();
        });
    }

    pub fn handle(self: &Arc<Self>, command: Command) {
        match command {
            Command::RecordClick => match self.phase() {
                Phase::Idle => self.send(Cmd::Arm { target: RecTarget::New }),
                Phase::Armed | Phase::Recording => self.send(Cmd::FinishRec),
                Phase::Playing => {}
            },
            Command::PlayClick => match self.phase() {
                Phase::Playing => self.send(Cmd::Stop),
                Phase::Idle => self.play(0, usize::MAX),
                _ => {}
            },
            Command::SegmentAction { index, kind } => {
                if self.phase() != Phase::Idle {
                    return;
                }
                match kind {
                    SegKind::Rerecord => self.send(Cmd::Arm { target: RecTarget::Segment(index) }),
                    SegKind::Only => self.play(index, index + 1),
                    SegKind::From => self.play(index, usize::MAX),
                }
            }
            Command::CaptureHotkey(slot) => self.send(Cmd::Capture(slot)),
            Command::OpenFile => self.dialog(|b| {
                let file = rfd::FileDialog::new()
                    .add_filter("Macro", &["macro"])
                    .set_directory(store::macros_dir())
                    .pick_file();
                if let Some(p) = file {
                    b.doc.lock().unwrap().load_path(p, &b.shared);
                }
            }),
            Command::SaveFile => {
                let existing = self.doc.lock().unwrap().path.clone();
                match existing {
                    Some(p) => self.doc.lock().unwrap().save_to(p),
                    None => self.dialog(|b| {
                        let file = rfd::FileDialog::new()
                            .add_filter("Macro", &["macro"])
                            .set_directory(store::macros_dir())
                            .set_file_name("route.macro")
                            .save_file();
                        if let Some(mut p) = file {
                            if p.extension().and_then(|e| e.to_str()) != Some("macro") {
                                p.set_extension("macro");
                            }
                            b.doc.lock().unwrap().save_to(p);
                        }
                    }),
                }
            }
            Command::EditFile => {
                let mut d = self.doc.lock().unwrap();
                if d.dirty {
                    if let Some(p) = d.path.clone() {
                        d.save_to(p);
                    }
                }
                if let Some(p) = &d.path {
                    let _ = std::process::Command::new("notepad").arg(p).spawn();
                }
            }
            Command::OpenMacrosDir => {
                let _ = std::process::Command::new("explorer").arg(store::macros_dir()).spawn();
            }
            Command::Speed(v) => self.config(|c| {
                if v > 0.0 {
                    c.speed = v;
                }
            }),
            Command::MouseMode(v) => self.config(|c| c.mouse_mode = v),
            Command::AlwaysOnTop(v) => self.config(|c| c.always_on_top = v),
            Command::Repeat(v) => self.edit(|m| m.repeat = v),
            Command::IntervalMin(v) => self.edit(|m| m.interval_min = v.max(0.0)),
            Command::FromStart(v) => self.edit(|m| m.interval_from_start = v),
        }
    }

    fn play(&self, from: usize, to: usize) {
        self.doc.lock().unwrap().sync(&self.shared);
        self.send(Cmd::Play { from, to, countdown: 3 });
    }

    fn config(&self, f: impl FnOnce(&mut Config)) {
        let mut cfg = self.shared.cfg.lock().unwrap().clone();
        f(&mut cfg);
        *self.shared.cfg.lock().unwrap() = cfg.clone();
        store::save_config(&cfg);
    }

    fn edit(&self, f: impl FnOnce(&mut Macro)) {
        let mut d = self.doc.lock().unwrap();
        let before = (d.mac.repeat, d.mac.interval_min, d.mac.interval_from_start);
        f(&mut d.mac);
        if before != (d.mac.repeat, d.mac.interval_min, d.mac.interval_from_start) {
            d.dirty = true;
            d.sync(&self.shared);
        }
    }
}
