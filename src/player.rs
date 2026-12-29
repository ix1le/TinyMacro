use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, SYNCHRONIZATION_SYNCHRONIZE, TIMER_MODIFY_STATE,
};

use crate::input_win::Injector;
use crate::timeline::Timed;

const MAX_WAIT_MS: u32 = 20;
const FINAL_SPIN_SECS: f64 = 0.0006;

pub struct PlaybackTimer {
    handle: HANDLE,
    fallback_period: bool,
}

impl PlaybackTimer {
    pub fn new() -> Self {
        let mut timer = Self {
            handle: unsafe {
                CreateWaitableTimerExW(
                    null(),
                    null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    SYNCHRONIZATION_SYNCHRONIZE | TIMER_MODIFY_STATE,
                )
            },
            fallback_period: false,
        };
        if timer.handle == 0 {
            timer.use_fallback();
        }
        timer
    }

    fn use_fallback(&mut self) {
        if self.handle != 0 {
            unsafe { CloseHandle(self.handle) };
            self.handle = 0;
        }
        self.fallback_period = unsafe { timeBeginPeriod(1) } == 0;
    }

    pub fn wait_until(&mut self, start: Instant, t: f64, stop: &AtomicBool) -> bool {
        let max_wait_secs = f64::from(MAX_WAIT_MS) / 1000.0;
        while !stop.load(Ordering::Relaxed) {
            let remaining = t - start.elapsed().as_secs_f64();
            if remaining <= 0.0 {
                return true;
            }
            if self.handle != 0 {
                if remaining <= FINAL_SPIN_SECS {
                    std::hint::spin_loop();
                    continue;
                }
                let sleep_secs = (remaining - FINAL_SPIN_SECS).min(max_wait_secs);
                let due = -(sleep_secs * 10_000_000.0).ceil() as i64;
                let waited = unsafe {
                    SetWaitableTimer(self.handle, &due, 0, None, null(), 0) != 0
                        && WaitForSingleObject(self.handle, MAX_WAIT_MS * 2) != WAIT_FAILED
                };
                if !waited {
                    self.use_fallback();
                }
            } else if remaining > 0.003 {
                std::thread::sleep(Duration::from_secs_f64((remaining - 0.002).min(max_wait_secs)));
            } else {
                std::hint::spin_loop();
            }
        }
        false
    }
}

impl Drop for PlaybackTimer {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe { CloseHandle(self.handle) };
        }
        if self.fallback_period {
            unsafe { timeEndPeriod(1) };
        }
    }
}

pub fn play(tl: &[Timed], duration: f64, stop: &AtomicBool, timer: &mut PlaybackTimer) -> bool {
    let mut inj = Injector::new();
    let start = Instant::now();
    for te in tl {
        if !timer.wait_until(start, te.t, stop) {
            return false;
        }
        inj.apply(&te.ev);
    }
    drop(inj);
    timer.wait_until(start, duration, stop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_rechecks_the_deadline_and_can_reuse_the_timer() {
        let mut timer = PlaybackTimer::new();
        let stop = AtomicBool::new(false);
        let start = Instant::now();
        for deadline in [0.002, 0.008] {
            assert!(timer.wait_until(start, deadline, &stop));
            assert!(start.elapsed().as_secs_f64() >= deadline);
        }
    }

    #[test]
    fn stop_interrupts_a_long_wait() {
        let mut timer = PlaybackTimer::new();
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(5));
                stop.store(true, Ordering::Relaxed);
            });
            assert!(!timer.wait_until(Instant::now(), 1.0, &stop));
        });
    }
}
