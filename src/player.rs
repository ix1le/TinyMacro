use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::input_win::Injector;
use crate::timeline::Timed;

pub fn begin_timer_period() {
    unsafe {
        let _ = windows_sys::Win32::Media::timeBeginPeriod(1);
    }
}

pub fn wait_until(start: Instant, t: f64, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let remaining = t - start.elapsed().as_secs_f64();
        if remaining <= 0.0 {
            return true;
        }
        if remaining > 0.003 {
            std::thread::sleep(Duration::from_secs_f64((remaining - 0.002).min(0.02)));
        } else {
            std::hint::spin_loop();
        }
    }
}

pub fn sleep_interruptible(secs: f64, stop: &AtomicBool) -> bool {
    wait_until(Instant::now(), secs, stop)
}

pub fn play(tl: &[Timed], stop: &AtomicBool) -> bool {
    let mut inj = Injector::new();
    let start = Instant::now();
    for te in tl {
        if !wait_until(start, te.t, stop) {
            return false;
        }
        inj.apply(&te.ev);
    }
    true
}
