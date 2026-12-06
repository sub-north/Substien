//! The title's first-person view, which no control of its reaches
//! (`larp_game::hooks::FirstPerson`): the settings' `first_person`, its
//! row in the layer's menu.
//!
//! The title's own test for that view is true when its view mode is 2; its
//! camera selector then picks the first-person camera. While the option is
//! on, the mode is kept at 2 from the selector's entry ([`selecting`]),
//! which runs on the title's camera thread; switched off, the value found
//! there is put back. A short black cut, as when the title changes view.
//! The hook: `apps/larp` `hooks.rs` `first_person`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const FIRST_PERSON_MODE: u32 = 2;

static ON: AtomicBool = AtomicBool::new(false);
static FOV_OFFSET: AtomicU32 = AtomicU32::new(0);
/// The mode is ours, and what the title's was.
static HELD: AtomicBool = AtomicBool::new(false);
static SAVED: AtomicU32 = AtomicU32::new(0);

/// The option's value (`crate::settings`).
pub fn set(on: bool) {
    ON.store(on, Ordering::Release);
}

pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

pub fn set_fov_offset(degrees: f32) {
    FOV_OFFSET.store(degrees.to_bits(), Ordering::Release);
}

pub fn fov_offset() -> f32 {
    f32::from_bits(FOV_OFFSET.load(Ordering::Acquire))
}

/// The adjustment in vertical degrees, within the title's projection limits.
pub fn adjusted_fov(stock: f32, offset: f32) -> Option<f32> {
    const MIN_FOV: f32 = 1.0;
    const MAX_FOV: f32 = 130.0;
    if offset == 0.0 || !offset.is_finite() || !(MIN_FOV..=MAX_FOV).contains(&stock) {
        return None;
    }
    Some((stock + offset).clamp(MIN_FOV, MAX_FOV))
}

/// At the entry of the title's camera selector: the view mode at `mode`
/// is made first person while the option is on, and the title's own again
/// once it is off.
///
/// # Safety
/// `mode` is the title's view mode, readable and writable, on the thread
/// that selects the camera.
pub unsafe fn selecting(mode: *mut u32) {
    // SAFETY: the caller's view mode.
    let now = unsafe { mode.read_unaligned() };
    if on() {
        if now != FIRST_PERSON_MODE {
            if !HELD.swap(true, Ordering::Relaxed) {
                SAVED.store(now, Ordering::Relaxed);
            }
            // SAFETY: as above.
            unsafe { mode.write_unaligned(FIRST_PERSON_MODE) };
        }
    } else if HELD.swap(false, Ordering::Relaxed) {
        // SAFETY: as above.
        unsafe { mode.write_unaligned(SAVED.load(Ordering::Relaxed)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fov_offset_preserves_stock_and_uses_camera_limits() {
        assert_eq!(adjusted_fov(45.0, 0.0), None);
        assert_eq!(adjusted_fov(45.0, 10.0), Some(55.0));
        assert_eq!(adjusted_fov(20.0, -5.0), Some(15.0));
        assert_eq!(adjusted_fov(128.0, 10.0), Some(130.0));
        assert_eq!(adjusted_fov(2.0, -5.0), Some(1.0));
        assert_eq!(adjusted_fov(f32::NAN, 10.0), None);
        assert_eq!(adjusted_fov(0.0, 10.0), None);
    }

    #[test]
    fn holds_first_person_and_gives_the_titles_mode_back() {
        let mut mode = 1u32;
        // SAFETY: a u32 of the test's own.
        let mut select = || unsafe {
            selecting(&mut mode);
            mode
        };
        assert_eq!(select(), 1);
        set(true);
        assert_eq!(select(), FIRST_PERSON_MODE);
        // Held: a second look does not take 2 for the title's mode.
        assert_eq!(select(), FIRST_PERSON_MODE);
        set(false);
        assert_eq!(select(), 1);
        assert_eq!(select(), 1);
    }
}
