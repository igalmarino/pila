//! Gamma ramps of a CRTC (`gamma_control.rs` sets them).
//!
//! A client's change (a night light, every step of its fade) goes out as an
//! atomic commit of the CRTC's `GAMMA_LUT` alone, without waiting
//! (`commit_pending_gamma`): sent while no frame is on its way, it takes the
//! next vblank as a frame would, and drawing resumes at that vblank's event
//! (`frame_finish`). Smithay's DRM compositor has no way to put it in a frame's
//! own commit. The legacy ioctl, which atomic drivers turn into a blocking
//! commit that holds the event loop for a whole refresh (measured: 16.7 ms
//! at 60 Hz), stays for drivers without `GAMMA_LUT`, a commit the driver
//! refuses, and setting gamma again after a modeset, which blocks anyway.
//! Either way how long it took is logged (`pila::frames`), and once in the
//! plain log when a client's change went past the frame budget: setting the
//! ramps again after a modeset blocks as the modeset does, at every startup,
//! and would only spend that one warning.

use std::{
    os::fd::AsFd,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use super::*;

/// The CPU budget of a frame (CLAUDE.md, "Performance pillar").
const FRAME_BUDGET: Duration = Duration::from_millis(4);

/// Why gamma is being set: a client's change (`gamma_control.rs`), or the
/// ramps put back after the CRTC was set up again (`UdevData::reapply_gamma`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum GammaCause {
    Client,
    Modeset,
}

impl UdevData {
    /// The length of the output's gamma ramps (0 = no gamma support).
    pub fn gamma_size(&self, output: &Output) -> Option<u32> {
        let id = self.output_id(output)?;
        self.drm_device(id)?
            .get_crtc(id.crtc)
            .ok()
            .map(|info| info.gamma_length())
            .filter(|n| *n > 0)
    }

    /// Set the output's gamma ramps (`None`: linear) and remember them.
    pub fn set_gamma(&mut self, output: &Output, ramp: Option<&[u16]>) -> bool {
        let Some(id) = self.output_id(output) else {
            return false;
        };
        let Some(size) = self.gamma_size(output) else {
            return false;
        };
        let linear;
        let ramp = match ramp {
            Some(ramp) if ramp.len() == size as usize * 3 => ramp,
            Some(_) => return false,
            None => {
                linear = linear_ramp(size);
                &linear
            }
        };
        let active = self.session.is_active();
        let Some(surface) = self.outputs.get_mut(&id) else {
            return false;
        };
        if !active || surface.drm_output.is_none() {
            // On another VT (no DRM master: setting it would fail, and the
            // client's control with it) or powered off: remembered, and set
            // when the CRTC is back (`reapply_gamma`).
            surface.gamma_pending = None;
        } else if surface.gamma_lut.is_some() {
            // Sent when the CRTC is free, without blocking (`gamma.rs`); a
            // newer change before then replaces it.
            surface.gamma_pending = Some(ramp.to_vec());
            self.schedule_render();
        } else if !self
            .drm_device(id)
            .is_some_and(|drm| apply_gamma(drm, id.crtc, ramp, size, GammaCause::Client))
        {
            return false;
        }
        let Some(surface) = self.outputs.get_mut(&id) else {
            return false;
        };
        surface.gamma = ramp_if_set(ramp, size);
        info!(
            name = surface.output.name(),
            custom = surface.gamma.is_some(),
            "gamma set"
        );
        true
    }

    /// Put the output's gamma back after the CRTC was set up again or
    /// another compositor had the device (VT switch back, mode change,
    /// power on): the remembered ramps, or linear when no client set any
    /// (whoever had the CRTC may have left theirs).
    /// Blocking, which a modeset is too. Ramps still pending go with it.
    pub(super) fn reapply_gamma(&mut self, id: OutputId) {
        let Some(surface) = self.outputs.get_mut(&id) else {
            return;
        };
        surface.gamma_pending = None;
        let output = surface.output.clone();
        let Some(size) = self.gamma_size(&output) else {
            return;
        };
        let Some(surface) = self.outputs.get_mut(&id) else {
            return;
        };
        // Set for the CRTC's size then; should it have changed since, the
        // ramps are dropped rather than read past their end.
        if surface
            .gamma
            .as_ref()
            .is_some_and(|ramp| !ramp_fits(ramp, size))
        {
            warn!(
                name = output.name(),
                size, "the CRTC's gamma size changed: its ramps go back to linear"
            );
            surface.gamma = None;
            // Its client is told, to make a control of the new size and set
            // its ramps again (wlsunset does), not to think them still set.
            let lost = output.clone();
            self.loop_handle
                .insert_idle(move |state| state.gamma_control_lost(&lost));
        }
        let surface = &self.outputs[&id];
        let linear;
        let ramp = match &surface.gamma {
            Some(ramp) => ramp,
            None => {
                linear = linear_ramp(size);
                &linear
            }
        };
        let applied = self
            .drm_device(id)
            .is_some_and(|drm| apply_gamma(drm, id.crtc, ramp, size, GammaCause::Modeset));
        if !applied {
            warn!(name = surface.output.name(), "failed to re-apply gamma");
        }
    }

    /// Linear gamma on every output: on exit, so the next compositor on
    /// the seat doesn't inherit a client's ramps.
    pub fn reset_gamma(&mut self) {
        let ids: Vec<_> = self.outputs.keys().copied().collect();
        for id in ids {
            if let Some(surface) = self.outputs.get_mut(&id) {
                if surface.gamma.take().is_some() {
                    self.reapply_gamma(id);
                }
            }
        }
    }
}

/// Set a CRTC's gamma ramps through the legacy ioctl, which atomic drivers
/// serve too, as a blocking commit.
pub(super) fn apply_gamma(
    device: &DrmDevice,
    crtc: crtc::Handle,
    ramp: &[u16],
    size: u32,
    cause: GammaCause,
) -> bool {
    if !ramp_fits(ramp, size) {
        warn!(
            len = ramp.len(),
            size, "gamma ramps of another size than the CRTC's: not set"
        );
        return false;
    }
    let n = size as usize;
    let started = Instant::now();
    let result = device.set_gamma(crtc, &ramp[..n], &ramp[n..2 * n], &ramp[2 * n..3 * n]);
    record_time(started, "ioctl", cause);
    match result {
        Ok(()) => true,
        Err(err) => {
            warn!(?err, "set_gamma failed");
            false
        }
    }
}

/// Whether setting gamma that took `took` is worth the plain log's one
/// warning: a client's change past the frame budget, not one after a modeset.
fn warns(took: Duration, cause: GammaCause) -> bool {
    cause == GammaCause::Client && took > FRAME_BUDGET
}

/// Log how long setting gamma held the event loop, and which way it went
/// (`commit` or the blocking `ioctl`).
fn record_time(started: Instant, how: &str, cause: GammaCause) {
    let took = started.elapsed();
    let ms = took.as_secs_f64() * 1000.0;
    tracing::debug!(target: "pila::frames", ms, how, "gamma");
    static WARNED: AtomicBool = AtomicBool::new(false);
    if warns(took, cause) && !WARNED.swap(true, Ordering::Relaxed) {
        warn!(
            ms,
            "setting gamma held the event loop past a frame's budget (logged once)"
        );
    }
}

/// The CRTC's `GAMMA_LUT` property, on an atomic device that has one.
pub(super) fn gamma_lut_property(
    drm: &PilaDrmOutputManager,
    crtc: crtc::Handle,
) -> Option<property::Handle> {
    let device = drm.device();
    if !device.is_atomic() {
        return None;
    }
    let props = device.get_properties(crtc).ok()?;
    props.into_iter().find_map(|(handle, _)| {
        let info = device.get_property(handle).ok()?;
        (info.name().to_str() == Ok("GAMMA_LUT")).then_some(handle)
    })
}

/// Ramps (red, green, blue, `size` entries each) as a `GAMMA_LUT` blob: an
/// array of `struct drm_color_lut { __u16 red, green, blue, reserved; }`.
/// The legacy ramp size is one every driver takes: it's what the kernel's
/// own legacy gamma path puts in `GAMMA_LUT`.
fn lut_bytes(ramp: &[u16], size: u32) -> Vec<u8> {
    let n = size as usize;
    (0..n)
        .flat_map(|i| [ramp[i], ramp[n + i], ramp[2 * n + i], 0])
        .flat_map(u16::to_ne_bytes)
        .collect()
}

/// Commit `ramp` as the CRTC's `GAMMA_LUT` without waiting: the kernel sets
/// it at the next vblank and sends that vblank's event, as for a frame.
/// `false` if it wasn't taken.
fn commit_gamma_lut(
    device: &DrmDevice,
    crtc: crtc::Handle,
    prop: property::Handle,
    ramp: &[u16],
    size: u32,
) -> bool {
    let started = Instant::now();
    let mut bytes = lut_bytes(ramp, size);
    let blob = match drm_ffi::mode::create_property_blob(device.as_fd(), &mut bytes) {
        Ok(blob) => u64::from(blob.blob_id),
        Err(err) => {
            debug!(?err, "couldn't make a GAMMA_LUT blob");
            return false;
        }
    };
    let mut request = AtomicModeReq::new();
    request.add_property(crtc, prop, property::Value::Blob(blob));
    let result = device.atomic_commit(
        AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT,
        request,
    );
    // The CRTC's state holds a reference of its own.
    if let Err(err) = device.destroy_property_blob(blob) {
        debug!(?err, "couldn't destroy a GAMMA_LUT blob");
    }
    record_time(started, "commit", GammaCause::Client);
    match result {
        Ok(()) => true,
        Err(err) => {
            debug!(?err, "GAMMA_LUT commit refused");
            false
        }
    }
}

/// Send the output's pending gamma, if it has some and the CRTC is free (no
/// frame on its way). `true` if it went out as a commit of its own: drawing
/// waits for its vblank. Refused, it's set the blocking way, and drawing
/// goes on.
pub(super) fn commit_pending_gamma(data: &mut UdevData, id: OutputId) -> bool {
    let active = data.session.is_active();
    let UdevData {
        outputs,
        devices,
        clock,
        ..
    } = data;
    let (Some(surface), Some(GpuDevice { drm, .. })) =
        (outputs.get_mut(&id), devices.get(&id.node))
    else {
        return false;
    };
    let crtc = id.crtc;
    if !surface.can_commit(active) {
        return false;
    }
    let Some(ramp) = surface.gamma_pending.take() else {
        return false;
    };
    let size = (ramp.len() / 3) as u32;
    if let Some(prop) = surface.gamma_lut {
        let committed: Duration = clock.now().into();
        if commit_gamma_lut(drm.device(), crtc, prop, &ramp, size) {
            surface
                .crtc_state
                .committed(committed, super::Commit::Gamma);
            return true;
        }
    }
    if !apply_gamma(drm.device(), crtc, &ramp, size, GammaCause::Client) {
        warn!(name = surface.output.name(), "failed to set gamma");
    }
    false
}

/// Whether `ramp` holds red, green and blue ramps of `size` entries each:
/// the CRTC's gamma size, which a ramp set earlier is checked against again
/// before it's set (`UdevData::reapply_gamma`).
pub(super) fn ramp_fits(ramp: &[u16], size: u32) -> bool {
    size > 0 && ramp.len() == 3 * size as usize
}

/// Identity ramps (red, green, blue) of `size` entries each.
pub(super) fn linear_ramp(size: u32) -> Vec<u16> {
    let one: Vec<u16> = (0..size).map(|i| linear_value(i, size)).collect();
    [one.clone(), one.clone(), one].concat()
}

/// Entry `i` of a linear ramp of `size` entries.
pub(super) fn linear_value(i: u32, size: u32) -> u16 {
    (u64::from(i) * 0xffff / u64::from(size - 1).max(1)) as u16
}

/// The ramp to remember: none if it's the linear one.
pub(super) fn ramp_if_set(ramp: &[u16], size: u32) -> Option<Vec<u16>> {
    let n = size as usize;
    let linear = (0..3 * n).all(|i| ramp[i] == linear_value((i % n) as u32, size));
    (!linear).then(|| ramp.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clients_slow_change_warns_not_one_after_a_modeset() {
        let slow = FRAME_BUDGET * 4;
        assert!(warns(slow, GammaCause::Client));
        assert!(!warns(FRAME_BUDGET / 2, GammaCause::Client));
        // Expected: a modeset blocks anyway, every output at every startup.
        assert!(!warns(slow, GammaCause::Modeset));
    }

    #[test]
    fn a_ramp_fits_only_three_times_the_crtcs_size() {
        assert!(ramp_fits(&linear_ramp(256), 256));
        assert!(!ramp_fits(&linear_ramp(256), 1024));
        assert!(!ramp_fits(&linear_ramp(1024), 256));
        assert!(!ramp_fits(&[], 0));
    }

    #[test]
    fn a_gamma_lut_interleaves_the_ramps_with_a_padding_entry() {
        // Two entries: red 1, 2; green 3, 4; blue 5, 6.
        let bytes = lut_bytes(&[1, 2, 3, 4, 5, 6], 2);
        let entries: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_ne_bytes(*b))
            .collect();
        assert_eq!(entries, [1, 3, 5, 0, 2, 4, 6, 0]);
        // `struct drm_color_lut` is 8 bytes.
        assert_eq!(bytes.len(), 2 * 8);
    }

    #[test]
    fn linear_ramps_are_recognized() {
        let linear = linear_ramp(256);
        assert_eq!(linear.len(), 3 * 256);
        assert_eq!((linear[0], linear[255], linear[256]), (0, 0xffff, 0));
        assert_eq!(ramp_if_set(&linear, 256), None);
        let mut dimmed = linear.clone();
        dimmed[100] /= 2;
        assert_eq!(ramp_if_set(&dimmed, 256), Some(dimmed.clone()));
        // A size of one doesn't divide by zero.
        assert_eq!(linear_ramp(1), vec![0, 0, 0]);
    }
}
