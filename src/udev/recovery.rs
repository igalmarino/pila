//! Recovering an output from frames that fail at the DRM level (not DRM
//! master yet after a VT switch, a monitor beyond the link's bandwidth, an
//! MST hub going away): each output on its own, so one that keeps failing
//! doesn't stop the others, trying again later and later and logging less
//! and less. How depends on the kernel's errno (`Fault`, `action`).

use std::time::Duration;

use smithay::backend::drm::{
    compositor::{FrameError, RenderFrameError},
    DrmError,
};
use smithay::reexports::rustix::io::Errno;

/// The wait after an output's first failure; it doubles with every one
/// after it, up to `MAX_DELAY`.
const FIRST_DELAY: Duration = Duration::from_millis(100);
const MAX_DELAY: Duration = Duration::from_secs(10);

/// A busy CRTC's first failures in a row wait a refresh period, not
/// `FIRST_DELAY`: the commit in its way is done by then. Past them, the
/// usual doubling waits.
const BUSY_RETRIES: u32 = 4;

/// How a frame failed at the DRM level, as far as recovering goes: from the
/// kernel's errno.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// EBUSY: a commit in its way (one of another output's that shares
    /// state with it, a modeset): try again a refresh later.
    Busy,
    /// EACCES or EPERM, or Smithay's device paused: not DRM master, as in
    /// the moment between a VT switch and the session's pause reaching
    /// Pila, which then waits for the session to come back.
    NoMaster,
    /// ENODEV: the device or its connector is gone (a GPU or an MST hub
    /// unplugged); udev says so next and the output goes.
    Gone,
    /// Anything else: EINVAL (a mode or buffer the kernel won't take),
    /// ENOSPC (bandwidth), ENOMEM, or a failure of the renderer.
    Other,
}

impl Fault {
    pub fn from_errno(errno: Option<i32>) -> Self {
        match errno.map(Errno::from_raw_os_error) {
            Some(Errno::BUSY) => Self::Busy,
            Some(Errno::ACCESS | Errno::PERM) => Self::NoMaster,
            Some(Errno::NODEV) => Self::Gone,
            _ => Self::Other,
        }
    }

    /// The fault of a DRM call.
    pub fn of_drm(err: &DrmError) -> Self {
        match err {
            DrmError::Access(access) => Self::from_errno(access.source.raw_os_error()),
            DrmError::DeviceInactive | DrmError::DrmMasterFailed => Self::NoMaster,
            _ => Self::Other,
        }
    }

    /// The fault of a frame's preparation or commit.
    pub fn of_frame<A, B, F>(err: &FrameError<A, B, F>) -> Self
    where
        A: std::error::Error + Send + Sync + 'static,
        B: std::error::Error + Send + Sync + 'static,
        F: std::error::Error + Send + Sync + 'static,
    {
        match err {
            FrameError::DrmError(err) => Self::of_drm(err),
            _ => Self::Other,
        }
    }
    /// The fault of a frame's drawing (its preparation included).
    pub fn of_render<A, B, F, R>(err: &RenderFrameError<A, B, F, R>) -> Self
    where
        A: std::error::Error + Send + Sync + 'static,
        B: std::error::Error + Send + Sync + 'static,
        F: std::error::Error + Send + Sync + 'static,
        R: std::error::Error,
    {
        match err {
            RenderFrameError::PrepareFrame(err) => Self::of_frame(err),
            RenderFrameError::RenderFrame(_) => Self::Other,
        }
    }
}

/// What an output does after a frame failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Draw again at once, composited: a direct scanout frame's commit
    /// failed (`CrtcState::failed_scanout`).
    Composite,
    /// Try again later (`Recovery::failed`).
    Retry,
    /// Don't draw it again until its CRTC is set up again or the session
    /// comes back (`Recovery::park`): its device is gone.
    Leave,
}

/// What to do after a frame failed with `fault`; `direct`: it was a
/// client's buffer as it is (direct scanout), failed in the commit.
pub(super) fn action(fault: Fault, direct: bool) -> Action {
    match fault {
        Fault::Gone => Action::Leave,
        // The buffer isn't the trouble: the composited frame would fail too.
        Fault::Busy | Fault::NoMaster => Action::Retry,
        Fault::Other if direct => Action::Composite,
        Fault::Other => Action::Retry,
    }
}

/// What a retry does when it's due (`UdevData::schedule_recovery`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RetryStep {
    /// Nothing: the session is on another VT. Taking DRM master there
    /// would take the screen from the session that's on it, if it hasn't
    /// taken master yet (a text console, a greeter starting); and
    /// `ActivateSession` draws every output again anyway.
    Skip,
    /// The output's device didn't come back with the session (its
    /// `activate` failed: `GpuDevice::needs_activate`), so every frame fails
    /// with it inactive: activate it (DRM master first), and draw again, or
    /// leave it to the device's own retry (`UdevData::retry_activation`).
    Activate,
    /// Take DRM master, in case losing it was the failure, and draw again.
    Retry,
}

/// What a due retry does, with the session `active` or not, the output's
/// device needing to be activated again (`needs_activate`) or not.
pub(super) fn retry_step(active: bool, needs_activate: bool) -> RetryStep {
    match (active, needs_activate) {
        (false, _) => RetryStep::Skip,
        (true, true) => RetryStep::Activate,
        (true, false) => RetryStep::Retry,
    }
}

/// An output's failures since its last frame queued (`CrtcState::recovery`).
#[derive(Debug, Default)]
pub(super) struct Recovery {
    failures: u32,
    /// A retry is scheduled, or the output is parked (`park`): it isn't
    /// drawn until it's due.
    waiting: bool,
    /// The last failure's fault.
    fault: Option<Fault>,
}

impl Recovery {
    /// A frame failed with `fault` on an output refreshing every `period`:
    /// how long to wait before trying again, or `None` if a retry is
    /// scheduled already.
    pub fn failed(&mut self, fault: Fault, period: Duration) -> Option<Duration> {
        self.failures = self.failures.saturating_add(1);
        self.fault = Some(fault);
        if self.waiting {
            return None;
        }
        self.waiting = true;
        if fault == Fault::Busy && self.failures <= BUSY_RETRIES {
            return Some(period);
        }
        Some(delay(self.failures))
    }

    /// A frame failed for good (`Action::Leave`): no retry; the output
    /// waits for its CRTC to be set up again, or the session to come back
    /// (`CrtcState::default`).
    pub fn park(&mut self) {
        self.failures = self.failures.saturating_add(1);
        self.fault = Some(Fault::Gone);
        self.waiting = true;
    }

    /// The retry is due: the output may be drawn again.
    pub fn retry(&mut self) {
        self.waiting = false;
    }

    /// A frame was queued: start from scratch. The failures before it.
    pub fn succeeded(&mut self) -> u32 {
        std::mem::take(self).failures
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// Whether this failure is logged: the 1st, 2nd, 4th, 8th…, so an output
    /// that never recovers doesn't flood the log.
    pub fn should_log(&self) -> bool {
        self.failures.is_power_of_two()
    }

    /// Whether it's logged as a warning: not the first for lack of DRM
    /// master, which a VT switch brings before the session's pause reaches
    /// Pila (a debug line then); a second means DRM master really is gone.
    pub fn should_warn(&self) -> bool {
        self.should_log() && !(self.fault == Some(Fault::NoMaster) && self.failures == 1)
    }

    /// Whether the output waits for its retry instead of being drawn.
    pub fn blocks_render(&self) -> bool {
        self.waiting
    }
}

/// The wait after the `failures`th failure in a row.
fn delay(failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(16);
    FIRST_DELAY.saturating_mul(1 << doublings).min(MAX_DELAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: Duration = Duration::from_micros(16_667);

    #[test]
    fn the_wait_doubles_up_to_a_limit() {
        let waits: Vec<u64> = (1..=10).map(|n| delay(n).as_millis() as u64).collect();
        assert_eq!(
            waits,
            [100, 200, 400, 800, 1600, 3200, 6400, 10_000, 10_000, 10_000]
        );
        assert_eq!(delay(u32::MAX), MAX_DELAY);
    }

    #[test]
    fn a_failing_output_waits_for_its_retry() {
        let mut recovery = Recovery::default();
        assert!(!recovery.blocks_render());
        assert_eq!(
            recovery.failed(Fault::Other, PERIOD),
            Some(Duration::from_millis(100))
        );
        assert!(recovery.blocks_render());
        // Already scheduled: no second retry.
        assert_eq!(recovery.failed(Fault::Other, PERIOD), None);
        recovery.retry();
        assert!(!recovery.blocks_render());
        assert_eq!(
            recovery.failed(Fault::Other, PERIOD),
            Some(Duration::from_millis(400))
        );
    }

    #[test]
    fn failures_are_logged_ever_more_rarely() {
        let mut recovery = Recovery::default();
        let mut logged = Vec::new();
        for _ in 0..20 {
            recovery.failed(Fault::Other, PERIOD);
            recovery.retry();
            if recovery.should_log() {
                logged.push(recovery.failures());
            }
        }
        assert_eq!(logged, [1, 2, 4, 8, 16]);
    }

    #[test]
    fn a_frame_queued_starts_from_scratch() {
        let mut recovery = Recovery::default();
        recovery.failed(Fault::Other, PERIOD);
        recovery.retry();
        recovery.failed(Fault::Other, PERIOD);
        recovery.retry();
        assert_eq!(recovery.succeeded(), 2);
        assert_eq!(recovery.failures(), 0);
        assert_eq!(recovery.failed(Fault::Other, PERIOD), Some(FIRST_DELAY));
        assert_eq!(Recovery::default().succeeded(), 0);
    }

    #[test]
    fn outputs_recover_independently() {
        let (mut broken, mut fine) = (Recovery::default(), Recovery::default());
        broken.failed(Fault::Other, PERIOD);
        assert!(broken.blocks_render());
        assert!(!fine.blocks_render());
        assert_eq!(fine.succeeded(), 0);
    }

    /// The kernel's errno says what an output does about a failed frame.
    #[test]
    fn the_errno_says_what_to_do() {
        use smithay::reexports::rustix::io::Errno;
        let fault = |errno: Errno| Fault::from_errno(Some(errno.raw_os_error()));
        assert_eq!(fault(Errno::BUSY), Fault::Busy);
        assert_eq!(fault(Errno::ACCESS), Fault::NoMaster);
        assert_eq!(fault(Errno::PERM), Fault::NoMaster);
        assert_eq!(fault(Errno::NODEV), Fault::Gone);
        for other in [Errno::INVAL, Errno::NOSPC, Errno::NOMEM] {
            assert_eq!(fault(other), Fault::Other);
        }
        assert_eq!(Fault::from_errno(None), Fault::Other);
        assert_eq!(Fault::of_drm(&DrmError::DeviceInactive), Fault::NoMaster);

        // A direct scanout frame is drawn again at once, composited, unless
        // the buffer can't be what failed.
        assert_eq!(action(Fault::Other, true), Action::Composite);
        assert_eq!(action(Fault::Other, false), Action::Retry);
        for direct in [true, false] {
            assert_eq!(action(Fault::Busy, direct), Action::Retry);
            assert_eq!(action(Fault::NoMaster, direct), Action::Retry);
            assert_eq!(action(Fault::Gone, direct), Action::Leave);
        }
    }

    /// A busy CRTC is tried again a refresh later, a few times, then as
    /// slowly as any failure.
    #[test]
    fn a_busy_crtc_is_tried_again_a_refresh_later() {
        let mut recovery = Recovery::default();
        let mut waits = Vec::new();
        for _ in 0..6 {
            waits.push(recovery.failed(Fault::Busy, PERIOD));
            recovery.retry();
        }
        let busy = Some(PERIOD);
        assert_eq!(
            waits,
            [busy, busy, busy, busy, Some(delay(5)), Some(delay(6))]
        );
    }

    /// The first failure for lack of DRM master (a VT switch's) isn't a
    /// warning; a second is, and other failures always are.
    #[test]
    fn losing_drm_master_once_isnt_a_warning() {
        let mut recovery = Recovery::default();
        recovery.failed(Fault::NoMaster, PERIOD);
        assert!(recovery.should_log() && !recovery.should_warn());
        recovery.retry();
        recovery.failed(Fault::NoMaster, PERIOD);
        assert!(recovery.should_warn());
        let mut other = Recovery::default();
        other.failed(Fault::Other, PERIOD);
        assert!(other.should_warn());
    }

    /// An output whose device is gone isn't drawn, nor tried again, until
    /// its CRTC starts over.
    #[test]
    fn an_output_whose_device_is_gone_waits_to_be_set_up_again() {
        let mut recovery = Recovery::default();
        recovery.park();
        assert!(recovery.blocks_render());
        assert!(recovery.should_warn());
        assert_eq!(recovery.failed(Fault::Gone, PERIOD), None, "no retry");
        assert!(!Recovery::default().blocks_render());
    }

    /// A retry due while the session is on another VT neither takes DRM
    /// master nor draws: the session there would lose the screen.
    #[test]
    fn a_retry_waits_for_the_session_to_come_back() {
        for needs_activate in [false, true] {
            assert_eq!(retry_step(false, needs_activate), RetryStep::Skip);
        }
        assert_eq!(retry_step(true, false), RetryStep::Retry);
    }

    /// A device whose activation failed when the session came back is
    /// activated again by a retry of its own, ever later until it works
    /// (`UdevData::retry_activation`, `GpuDevice::activation`, as no DRM
    /// master); a frame failing with the device inactive meanwhile is
    /// retried too.
    #[test]
    fn a_device_that_didnt_come_back_is_activated_by_a_retry() {
        assert_eq!(retry_step(true, true), RetryStep::Activate);
        let mut recovery = Recovery::default();
        let inactive = Fault::of_drm(&DrmError::DeviceInactive);
        assert_eq!(action(inactive, false), Action::Retry);
        let first = recovery.failed(inactive, PERIOD);
        recovery.retry();
        let second = recovery.failed(inactive, PERIOD);
        assert_eq!((first, second), (Some(FIRST_DELAY), Some(delay(2))));
    }
}
