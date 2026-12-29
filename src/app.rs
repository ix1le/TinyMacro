use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub use crate::config::HkSlot as Slot;
use crate::config::{vk_name, Config};
pub use crate::engine::Phase;
use crate::engine::{Cmd, Msg, RecTarget, Shared};
use crate::model::*;
pub use crate::model::PathMode as Mouse;
use crate::{engine, store};
use crate::timeline::Playback;

pub struct Doc {
    mac: Macro,
    path: Option<PathBuf>,
    dirty: bool,
    mtime: Option<SystemTime>,
    source: Option<String>,
    conflict: bool,
    last_poll: Instant,
    total_secs: f64,
    toast: String,
    backup_failed: bool,
    pending_recording: Option<Vec<Segment>>,
}

impl Doc {
    fn new() -> Self {
        Doc {
            mac: Macro::new(),
            path: None,
            dirty: false,
            mtime: None,
            source: None,
            conflict: false,
            last_poll: Instant::now(),
            total_secs: 0.0,
            toast: String::new(),
            backup_failed: false,
            pending_recording: None,
        }
    }

    fn sync(&mut self, shared: &Shared) {
        self.total_secs = self.mac.duration();
        *shared.mac.lock().unwrap() = self.mac.clone();
        if self.dirty && !self.mac.segments.is_empty() {
            self.backup_failed = store::backup_last(&self.mac).is_err();
        } else {
            store::remove_backup();
            self.backup_failed = false;
        }
    }

    fn restore(&mut self, shared: &Shared) {
        if let Some(m) = store::load_backup() {
            self.mac = m;
            self.dirty = true;
            self.sync(shared);
        } else if let Some(p) = store::last_file() {
            self.load_path(p.clone(), shared);
            if self.path.is_none() {
                self.path = Some(p);
                self.conflict = true;
            }
        }
    }

    fn file_name(&self) -> String {
        match &self.path {
            Some(p) => p.file_name().and_then(|n| n.to_str()).unwrap_or("macro").to_string(),
            None => String::new(),
        }
    }

    fn has_unsaved_macro(&self) -> bool {
        self.dirty && !self.mac.segments.is_empty()
    }

    fn load_path(&mut self, p: PathBuf, shared: &Shared) {
        match store::load_macro(&p) {
            Ok((mac, text)) => self.install_macro(p, mac, text, shared),
            Err(e) => self.toast = format!("Could not open: {}", e),
        }
    }

    fn install_macro(&mut self, path: PathBuf, mac: Macro, text: String, shared: &Shared) {
        self.mac = mac;
        self.source = Some(text);
        self.conflict = false;
        self.mtime = store::mtime(&path);
        store::remember_file(&path);
        self.path = Some(path);
        self.dirty = false;
        self.sync(shared);
        self.toast.clear();
    }

    fn save_to(&mut self, p: PathBuf) -> bool {
        let original = self.path.as_ref().is_some_and(|path| {
            path == &p || std::fs::canonicalize(path).is_ok_and(|a| std::fs::canonicalize(&p).is_ok_and(|b| a == b))
        });
        if original && self.conflict {
            self.toast = "File changed on disk. Choose a different name.".into();
            return false;
        }
        let expected = if original { self.source.as_deref() } else { None };
        match store::save_macro(&p, &self.mac, expected) {
            Ok(text) => {
                self.source = Some(text);
                self.conflict = false;
                self.mtime = store::mtime(&p);
                store::remember_file(&p);
                self.path = Some(p);
                self.dirty = false;
                self.backup_failed = false;
                store::remove_backup();
                self.toast.clear();
                true
            }
            Err(e) => {
                if original && std::fs::read_to_string(&p).ok() != self.source {
                    self.conflict = true;
                }
                self.toast = format!("Save failed: {}", e);
                false
            }
        }
    }

    fn poll_inbox(&mut self, shared: &Shared) {
        let r = {
            let mut status = shared.status.lock().unwrap();
            let Some(r) = status.inbox.take() else { return };
            if r.target == RecTarget::New && self.has_unsaved_macro() {
                self.pending_recording = Some(r.segments);
                status.review_recording = true;
                return;
            }
            r
        };
        match r.target {
            RecTarget::New => self.install_recording(r.segments, shared),
            RecTarget::Segment(i) => {
                if i < self.mac.segments.len() {
                    self.mac.replace_segment(i, r.segments);
                    self.dirty = true;
                    self.sync(shared);
                    self.toast.clear();
                }
            }
        }
    }

    fn install_recording(&mut self, segments: Vec<Segment>, shared: &Shared) {
        let mut mac = Macro::new();
        mac.repeat = self.mac.repeat;
        mac.interval_min = self.mac.interval_min;
        mac.interval_from_start = self.mac.interval_from_start;
        mac.segments = segments;
        self.mac = mac;
        self.path = None;
        self.source = None;
        self.conflict = false;
        self.mtime = None;
        self.dirty = true;
        self.sync(shared);
        self.toast.clear();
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
                match store::load_macro(&p) {
                    Ok((mac, text)) => {
                        self.mtime = m;
                        self.source = Some(text);
                        self.conflict = false;
                        self.mac = mac;
                        self.sync(shared);
                        self.toast.clear();
                    }
                    Err(e) => {
                        self.mtime = m;
                        self.conflict = true;
                        self.toast = format!("File error: {}", e);
                    }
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
    pub confirm_open: bool,
    pub review_recording: bool,
    pub file_dialog: bool,
    pub total_secs: f64,
    pub toast: String,
    pub backup_failed: bool,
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
    KeepPreviousRecording,
    UseNewRecording,
    SaveAndUseNewRecording,
    CancelReplacement,
    DiscardAndContinue,
    SaveAndContinue,
    OpenFile,
    SaveFile,
    EditFile,
    OpenMacrosDir,
    RecordClick,
    PlayClick,
    CaptureHotkey(Slot),
    CancelCapture,
    SegmentAction { index: usize, kind: SegKind },
    Speed(f64),
    Repeat(u32),
    IntervalMin(f64),
    FromStart(bool),
    MouseMode(Mouse),
    AlwaysOnTop(bool),
}

#[derive(Clone, Copy)]
enum AfterSave {
    Stay,
    OpenMacro,
    UseNewRecording,
}

pub struct Backend {
    shared: Arc<Shared>,
    tx: Sender<Msg>,
    doc: Mutex<Doc>,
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
        let (phase, text, rec_elapsed, rec_cuts, next_run, capturing, confirm_open, review_recording, file_dialog) = {
            let s = self.shared.status.lock().unwrap();
            (
                s.phase,
                s.text.clone(),
                s.rec_started.map_or(0.0, |t| t.elapsed().as_secs_f64()),
                s.rec_cuts,
                s.next_run.map(|n| n.saturating_duration_since(Instant::now()).as_secs()),
                s.capturing,
                s.pending_open.is_some(),
                s.review_recording,
                s.file_dialog,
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
            confirm_open,
            review_recording,
            file_dialog,
            total_secs: d.total_secs,
            toast: d.toast.clone(),
            backup_failed: d.backup_failed,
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
        {
            let mut status = self.shared.status.lock().unwrap();
            if status.file_dialog || status.phase != Phase::Idle {
                return;
            }
            status.file_dialog = true;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            f(&this);
            this.shared.status.lock().unwrap().file_dialog = false;
            (this.wake)();
        });
    }

    fn continue_replacement(&self) {
        let pending_open = self.shared.status.lock().unwrap().pending_open.clone();
        if let Some(path) = pending_open {
            self.doc.lock().unwrap().load_path(path, &self.shared);
            self.shared.status.lock().unwrap().pending_open = None;
        }
    }

    fn finish_recording_review(&self, use_new: bool) {
        let mut doc = self.doc.lock().unwrap();
        let pending = doc.pending_recording.take();
        let mut text = "Previous macro kept.";
        if use_new {
            if let Some(segments) = pending {
                doc.install_recording(segments, &self.shared);
                text = "Recording ready. Press Save.";
            }
        }
        let mut status = self.shared.status.lock().unwrap();
        status.review_recording = false;
        status.text = text.into();
    }

    fn save_at(&self, path: PathBuf, after_save: AfterSave) {
        if !self.doc.lock().unwrap().save_to(path) {
            return;
        }
        match after_save {
            AfterSave::Stay => {}
            AfterSave::OpenMacro => self.continue_replacement(),
            AfterSave::UseNewRecording => self.finish_recording_review(true),
        }
    }

    fn save(self: &Arc<Self>, after_save: AfterSave) {
        let existing = {
            let doc = self.doc.lock().unwrap();
            doc.path.clone().filter(|_| !doc.conflict)
        };
        if !matches!(after_save, AfterSave::UseNewRecording) {
            if let Some(path) = existing {
                self.save_at(path, after_save);
                return;
            }
        }
        self.dialog(move |b| {
            let file = rfd::FileDialog::new()
                .add_filter("Macro", &["macro"])
                .set_directory(store::macros_dir())
                .set_file_name("route.macro")
                .save_file();
            if let Some(mut path) = file {
                if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("macro")) {
                    path.set_extension("macro");
                    if path.exists() {
                        b.doc.lock().unwrap().toast = "File exists. Choose another name.".into();
                        return;
                    }
                }
                b.save_at(path, after_save);
            }
        });
    }

    pub fn handle(self: &Arc<Self>, command: Command) {
        {
            let status = self.shared.status.lock().unwrap();
            let resolving_open = matches!(command, Command::CancelReplacement | Command::DiscardAndContinue | Command::SaveAndContinue);
            let resolving_recording = matches!(
                command,
                Command::KeepPreviousRecording | Command::UseNewRecording | Command::SaveAndUseNewRecording
            );
            if status.file_dialog || status.inbox.is_some()
                || status.pending_open.is_some() != resolving_open
                || status.review_recording != resolving_recording
            {
                return;
            }
        }
        match command {
            Command::KeepPreviousRecording => self.finish_recording_review(false),
            Command::UseNewRecording => self.finish_recording_review(true),
            Command::SaveAndUseNewRecording => self.save(AfterSave::UseNewRecording),
            Command::CancelReplacement => {
                self.shared.status.lock().unwrap().pending_open = None;
            }
            Command::DiscardAndContinue => self.continue_replacement(),
            Command::SaveAndContinue => self.save(AfterSave::OpenMacro),
            Command::RecordClick => match self.phase() {
                Phase::Idle => self.send(Cmd::Arm { target: RecTarget::New }),
                Phase::Armed | Phase::Recording => self.send(Cmd::FinishRec),
                Phase::Playing => {}
            },
            Command::PlayClick => match self.phase() {
                Phase::Playing => self.send(Cmd::Stop),
                Phase::Idle => self.play(Playback::All),
                _ => {}
            },
            Command::SegmentAction { index, kind } => {
                if self.phase() != Phase::Idle {
                    return;
                }
                match kind {
                    SegKind::Rerecord => self.send(Cmd::Arm { target: RecTarget::Segment(index) }),
                    SegKind::Only => self.play(Playback::Only(index)),
                    SegKind::From => self.play(Playback::From(index)),
                }
            }
            Command::CaptureHotkey(slot) => self.send(Cmd::Capture(slot)),
            Command::CancelCapture => self.send(Cmd::CancelCapture),
            Command::OpenFile => self.dialog(|b| {
                b.send(Cmd::CancelCapture);
                let file = rfd::FileDialog::new()
                    .add_filter("Macro", &["macro"])
                    .set_directory(store::macros_dir())
                    .pick_file();
                if let Some(p) = file {
                    let mut doc = b.doc.lock().unwrap();
                    match store::load_macro(&p) {
                        Ok(_) if doc.has_unsaved_macro() => {
                            doc.toast.clear();
                            b.shared.status.lock().unwrap().pending_open = Some(p);
                        }
                        Ok((mac, text)) => doc.install_macro(p, mac, text, &b.shared),
                        Err(e) => doc.toast = format!("Could not open: {}", e),
                    }
                }
            }),
            Command::SaveFile => self.save(AfterSave::Stay),
            Command::EditFile => {
                let mut d = self.doc.lock().unwrap();
                if d.dirty && !d.conflict {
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

    fn play(&self, playback: Playback) {
        self.doc.lock().unwrap().sync(&self.shared);
        self.send(Cmd::Play { playback, countdown: 3 });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_recording_waits_before_replacing_a_draft() {
        let shared = Arc::new(Shared {
            status: Mutex::new(engine::Status::new()),
            mac: Mutex::new(Macro::new()),
            cfg: Mutex::new(Config::new()),
        });
        let mut doc = Doc::new();
        doc.mac.segments.push(Segment::new("Previous"));
        doc.dirty = true;
        shared.status.lock().unwrap().inbox = Some(engine::RecResult {
            target: RecTarget::New,
            segments: vec![Segment::new("New")],
        });
        doc.poll_inbox(&shared);
        assert_eq!(doc.mac.segments[0].name, "Previous");
        assert_eq!(doc.pending_recording.as_ref().unwrap()[0].name, "New");
        assert!(shared.status.lock().unwrap().review_recording);

        let backend = Arc::new(Backend {
            shared,
            tx: std::sync::mpsc::channel().0,
            doc: Mutex::new(doc),
            wake: Arc::new(|| {}),
        });
        let missing_folder = std::env::temp_dir().join(format!("tinymacro-missing-{}", std::process::id()));
        backend.save_at(missing_folder.join("previous.macro"), AfterSave::UseNewRecording);
        {
            let doc = backend.doc.lock().unwrap();
            assert!(doc.toast.starts_with("Save failed:"));
            assert_eq!(doc.mac.segments[0].name, "Previous");
            assert_eq!(doc.pending_recording.as_ref().unwrap()[0].name, "New");
        }
        assert!(backend.shared.status.lock().unwrap().review_recording);
        backend.handle(Command::KeepPreviousRecording);
        let doc = backend.doc.lock().unwrap();
        assert_eq!(doc.mac.segments[0].name, "Previous");
        assert!(doc.pending_recording.is_none());
        assert!(doc.dirty);
        assert!(!backend.shared.status.lock().unwrap().review_recording);
    }

    #[test]
    fn only_a_nonempty_dirty_macro_needs_replacement_confirmation() {
        let mut doc = Doc::new();
        doc.dirty = true;
        assert!(!doc.has_unsaved_macro());
        doc.mac.segments.push(Segment::new("Route"));
        assert!(doc.has_unsaved_macro());
        doc.dirty = false;
        assert!(!doc.has_unsaved_macro());
    }
}
