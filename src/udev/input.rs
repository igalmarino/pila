//! Input devices on bare metal: keyboards for their LEDs, `[input]` on
//! touchpads, mice and trackpoints.

use super::*;

/// Device setup before an input event is processed: keyboards for LEDs,
/// `[input]` settings on touchpads and mice.
pub(super) fn on_input_device(state: &mut Pila, event: &mut InputEvent<LibinputInputBackend>) {
    let Some(Backend::Udev(data)) = &mut state.backend else {
        return;
    };
    let input = &state.config.input;
    match event {
        InputEvent::DeviceAdded { device } => {
            if device.has_capability(libinput::DeviceCapability::Keyboard) {
                if let Some(keyboard) = state.seat.get_keyboard() {
                    device.led_update(keyboard.led_state().into());
                }
                data.keyboards.push(device.clone());
            }
            if let Some(config) = pointer_config(device, input) {
                configure_pointer(device, config);
                data.pointers.push(device.clone());
            }
        }
        InputEvent::DeviceRemoved { device } => {
            data.keyboards.retain(|keyboard| keyboard != device);
            data.pointers.retain(|pointer| pointer != device);
        }
        _ => {}
    }
}

/// The `[input]` section for a device: touchpads are the devices that can
/// tap, trackpoints those udev tags as pointing sticks; other pointing
/// devices are mice. `None` for anything else.
pub(super) fn pointer_config<'a>(
    device: &libinput::Device,
    input: &'a InputConfig,
) -> Option<&'a PointerConfig> {
    if device.config_tap_finger_count() > 0 {
        Some(&input.touchpad)
    } else if !device.has_capability(libinput::DeviceCapability::Pointer) {
        None
    } else if is_pointing_stick(device) {
        Some(&input.trackpoint)
    } else {
        Some(&input.mouse)
    }
}

/// Whether udev tags `device` as a pointing stick (a trackpoint), as
/// libinput itself tells them apart.
fn is_pointing_stick(device: &libinput::Device) -> bool {
    // SAFETY: the udev context is libinput's own: the device comes from
    // the context `udev_device` asks for, and the crate takes a reference
    // of its own on what it returns.
    let udev = unsafe { device.udev_device() };
    // "1" when it is: a hwdb entry or rule may set it to "0" to say not.
    udev.is_some_and(|udev| {
        udev.property_value("ID_INPUT_POINTINGSTICK") == Some(std::ffi::OsStr::new("1"))
    })
}

/// Apply `[input.touchpad]` or `[input.mouse]` to a device. Unset options
/// get libinput's default for the device (so removing one from the config
/// undoes it on reload); options the device doesn't support are skipped.
pub(super) fn configure_pointer(device: &mut libinput::Device, config: &PointerConfig) {
    let name = device.name().to_string();
    let mut failed = Vec::new();
    let mut check = |what: &'static str, result: libinput::DeviceConfigResult| {
        if let Err(err) = result {
            failed.push((what, err));
        }
    };
    if device.config_tap_finger_count() > 0 {
        let tap = config
            .tap
            .unwrap_or_else(|| device.config_tap_default_enabled());
        check("tap", device.config_tap_set_enabled(tap));
    }
    if device.config_scroll_has_natural_scroll() {
        let natural = config
            .natural_scroll
            .unwrap_or_else(|| device.config_scroll_default_natural_scroll_enabled());
        check(
            "natural-scroll",
            device.config_scroll_set_natural_scroll_enabled(natural),
        );
    }
    if device.config_accel_is_available() {
        let speed = config
            .accel_speed
            .unwrap_or_else(|| device.config_accel_default_speed());
        check("accel-speed", device.config_accel_set_speed(speed));
        let profile = match config.accel_profile {
            Some(AccelProfile::Adaptive) => Some(libinput::AccelProfile::Adaptive),
            Some(AccelProfile::Flat) => Some(libinput::AccelProfile::Flat),
            None => device.config_accel_default_profile(),
        };
        if let Some(profile) = profile.filter(|p| device.config_accel_profiles().contains(p)) {
            check("accel-profile", device.config_accel_set_profile(profile));
        }
    }
    if device.config_dwt_is_available() {
        let dwt = config
            .disable_while_typing
            .unwrap_or_else(|| device.config_dwt_default_enabled());
        check("disable-while-typing", device.config_dwt_set_enabled(dwt));
    }
    if device.config_dwtp_is_available() {
        let dwtp = config
            .disable_while_trackpointing
            .unwrap_or_else(|| device.config_dwtp_default_enabled());
        check(
            "disable-while-trackpointing",
            device.config_dwtp_set_enabled(dwtp),
        );
    }
    let external = libinput::SendEventsMode::DISABLED_ON_EXTERNAL_MOUSE;
    if device.config_send_events_modes().contains(external) {
        // libinput's default is always enabled.
        let mode = match config.disable_on_external_mouse {
            Some(true) => external,
            Some(false) | None => libinput::SendEventsMode::ENABLED,
        };
        check(
            "disable-on-external-mouse",
            device.config_send_events_set_mode(mode),
        );
    }
    if device.config_left_handed_is_available() {
        let left = config
            .left_handed
            .unwrap_or_else(|| device.config_left_handed_default());
        check("left-handed", device.config_left_handed_set(left));
    }
    let scroll = match config.scroll_method {
        Some(ScrollMethod::TwoFinger) => Some(libinput::ScrollMethod::TwoFinger),
        Some(ScrollMethod::Edge) => Some(libinput::ScrollMethod::Edge),
        Some(ScrollMethod::OnButtonDown) => Some(libinput::ScrollMethod::OnButtonDown),
        Some(ScrollMethod::NoScroll) => Some(libinput::ScrollMethod::NoScroll),
        None => device.config_scroll_default_method(),
    };
    if let Some(scroll) = scroll.filter(|m| device.config_scroll_methods().contains(m)) {
        check("scroll-method", device.config_scroll_set_method(scroll));
    }
    if device
        .config_scroll_methods()
        .contains(&libinput::ScrollMethod::OnButtonDown)
    {
        let button = config
            .scroll_button
            .unwrap_or_else(|| device.config_scroll_default_button());
        check("scroll-button", device.config_scroll_set_button(button));
    }
    let method = match config.click_method {
        Some(ClickMethod::ButtonAreas) => Some(libinput::ClickMethod::ButtonAreas),
        Some(ClickMethod::Clickfinger) => Some(libinput::ClickMethod::Clickfinger),
        None => device.config_click_default_method(),
    };
    if let Some(method) = method.filter(|m| device.config_click_methods().contains(m)) {
        check("click-method", device.config_click_set_method(method));
    }
    if device.config_middle_emulation_is_available() {
        let middle = config
            .middle_emulation
            .unwrap_or_else(|| device.config_middle_emulation_default_enabled());
        check(
            "middle-emulation",
            device.config_middle_emulation_set_enabled(middle),
        );
    }
    for (what, err) in &failed {
        debug!(device = name, what, ?err, "input setting not applied");
    }
    info!(device = name, ?config, "configured pointer device");
}
