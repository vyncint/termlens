//! On Windows `spawn` does not wait for a click.
//!
//! Of a program for another processor Windows can show a box that says so
//! ("Machine Type Mismatch"), and the call that starts the program returns once
//! somebody has clicked. Where nobody sees the box, the test stands still for
//! ever. In the steps of a workflow on GitHub such boxes are switched off. At a
//! desk, or for a service that runs tests, they often are not.
//!
//! So they are switched off for the thread that looks for a program and starts
//! it, as long as it does that, and `spawn` returns the error that the box would
//! show. That is the setting of one thread. The program has the one of the
//! process, and shows its own boxes or not as it does without termlens.

#[link(name = "kernel32")]
extern "system" {
    fn SetThreadErrorMode(mode: u32, before: *mut u32) -> i32;
}

/// `SEM_FAILCRITICALERRORS`: an error goes to the caller, and into no box.
const TO_THE_CALLER: u32 = 1;

/// While this lives, Windows shows no box for what this thread asks of it.
pub(crate) struct NoBox {
    before: u32,
}

impl NoBox {
    pub(crate) fn for_a_start() -> Self {
        Self {
            before: set(TO_THE_CALLER),
        }
    }
}

impl Drop for NoBox {
    fn drop(&mut self) {
        set(self.before);
    }
}

/// Give this thread another setting, and return the one before it.
fn set(mode: u32) -> u32 {
    let mut before = 0;
    // SAFETY: a number, and the place of one that Windows fills in.
    #[allow(unsafe_code)]
    unsafe {
        SetThreadErrorMode(mode, &mut before);
    }
    before
}
