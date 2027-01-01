//! Pila's own text in the user's language (`i18n.rs`): the language the
//! locale variables ask for, Pila's own or `[environment]`'s, at startup and
//! on a reload; English where there's no catalog, and in the log.

mod common;

use common::*;
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options as CaptureOptions},
    ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
};

fn spanish() -> Vec<(String, String)> {
    vec![("LANG".into(), "es_AR.UTF-8".into())]
}

#[test]
fn pilas_text_is_in_the_locales_language() {
    // A file with a mistake: the notification at startup says so.
    let mut pila = TestPila::start_with(Options {
        config: "[[window-rule]]\nno-such-field = 1\n".into(),
        env: spanish(),
        ..Options::default()
    });
    pila.wait_log("summary=\"Configuración no válida; se usan los valores predeterminados\"");
    // The log itself stays in English.
    pila.wait_log("language of Pila's own text language=\"es\"");

    // A panel: the cheatsheet, as drawn.
    pila.combo("Super+Shift+slash");
    let state = pila.wait("shown", |s| s["shortcuts_view"]["shown"] == true);
    let view = &state["shortcuts_view"];
    assert_eq!(view["heading"], "Atajos", "{view}");
    let rows = view["rows"].as_array().unwrap();
    assert!(
        rows.contains(&serde_json::json!(["Super+Return", "Terminal"])),
        "{view}"
    );
    assert!(
        rows.contains(&serde_json::json!(["Super+arrastrar", "Mover una ventana"])),
        "{view}"
    );
    assert_eq!(
        view["sections"],
        serde_json::json!(["Ventanas", "Espacios de trabajo", "Mouse", "Pila"]),
        "{view}"
    );
}

#[test]
fn english_first_in_language_or_a_c_locale_keeps_english() {
    let mut english_first = TestPila::start_with(Options {
        config: "[[window-rule]]\nno-such-field = 1\n".into(),
        env: vec![
            ("LANG".into(), "es_AR.UTF-8".into()),
            ("LANGUAGE".into(), "en_GB:es".into()),
        ],
        ..Options::default()
    });
    let mut c_locale = TestPila::start_with(Options {
        config: "[[window-rule]]\nno-such-field = 1\n".into(),
        env: vec![
            ("LANG".into(), "es_AR.UTF-8".into()),
            ("LC_ALL".into(), "C".into()),
        ],
        ..Options::default()
    });
    // Started before waiting for either: the notification gives a daemon a few
    // seconds to start.
    for pila in [&mut english_first, &mut c_locale] {
        pila.wait_log("summary=\"Invalid config, using the defaults\"");
    }
}

#[test]
fn the_environment_sections_locale_is_pilas_too_and_a_reload_applies_it() {
    let mut pila = TestPila::start();
    // The programs Pila starts get it, and Pila takes it up.
    pila.write_config("[environment]\nLANG = \"es_ES.UTF-8\"\n");
    pila.wait_log("summary=\"Configuración recargada\"");
    pila.combo("Super+Shift+slash");
    let state = pila.wait("shown", |s| s["shortcuts_view"]["shown"] == true);
    assert_eq!(state["shortcuts_view"]["heading"], "Atajos");
    pila.combo("Escape");
    pila.wait("hidden", |s| s["shortcuts_view"]["shown"] == false);

    // Removed: Pila's own LANG (C.UTF-8 here) again, English.
    pila.write_config("");
    pila.wait_log("summary=\"Config reloaded\"");
    pila.combo("Super+Shift+slash");
    let state = pila.wait("shown", |s| s["shortcuts_view"]["shown"] == true);
    assert_eq!(state["shortcuts_view"]["heading"], "Shortcuts");
}

/// A capture of the output by `client`: with `enforce`, Pila asks first.
fn capture(client: &Client) -> ExtImageCopyCaptureSessionV1 {
    let source = client.output_source("HEADLESS-1");
    let manager: ExtImageCopyCaptureManagerV1 = client.bind("ext_image_copy_capture_manager_v1", 1);
    let session = manager.create_session(&source, CaptureOptions::empty(), &client.qh, "c".into());
    client.flush();
    session
}

/// A fontconfig file whose sans-serif is DejaVu Sans: how wide a text is
/// depends on the font, and Pila takes fontconfig's (`text.rs`), which is
/// another family on another machine (Inter, narrower: the Spanish question
/// then fits the prompt as designed, and it doesn't grow).
fn dejavu_sans_fontconfig() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("pila-dejavu-{}.conf", std::process::id()));
    std::fs::write(
        &path,
        "<?xml version=\"1.0\"?>\n\
         <!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
         <fontconfig>\n\
         <include ignore_missing=\"yes\">/etc/fonts/fonts.conf</include>\n\
         <match target=\"pattern\">\n\
         <test name=\"family\"><string>sans-serif</string></test>\n\
         <edit name=\"family\" mode=\"prepend\" binding=\"strong\">\
         <string>DejaVu Sans</string></edit>\n\
         </match>\n\
         </fontconfig>\n",
    )
    .unwrap();
    path
}

/// The widths of the window menu, the cheatsheet and the capture prompt in
/// `lang`, each once `wider` says it's laid out as it should be, in DejaVu
/// Sans (`dejavu_sans_fontconfig`).
fn panel_widths(lang: &str, wider: [i64; 3]) -> [i64; 3] {
    let fonts = dejavu_sans_fontconfig();
    let mut pila = TestPila::start_with(Options {
        config: "[permissions]\nenforce = true\n".into(),
        env: vec![
            ("LANG".into(), lang.into()),
            ("FONTCONFIG_FILE".into(), fonts.display().to_string()),
        ],
        ..Options::default()
    });
    pila.wait_log("fonts loaded");
    assert!(
        pila.log().contains("family=\"DejaVu Sans\""),
        "this test measures text in DejaVu Sans (package ttf-dejavu), not installed:\n{}",
        pila.log()
    );
    if lang != "C.UTF-8" {
        pila.wait_log("measured the panels' texts");
    }
    let client = pila.client();
    client.window("app").size(400, 300).create();
    pila.wait_focus("app");
    pila.settle();
    client.roundtrip();
    let width = |value: &Value| rect(value).2;

    pila.combo("Alt+space");
    let state = pila.wait("menu", |s| !s["window_menu"].is_null());
    let menu = width(&state["window_menu"]["geometry"]);
    pila.combo("Escape");
    pila.wait("menu closed", |s| s["window_menu"].is_null());

    pila.combo("Super+Shift+slash");
    let state = pila.wait("cheatsheet", |s| {
        s["shortcuts_view"]["text"] == true && width(&s["shortcuts_view"]["rect"]) > wider[1]
    });
    let sheet = width(&state["shortcuts_view"]["rect"]);
    pila.combo("Escape");
    pila.wait("cheatsheet hidden", |s| {
        s["shortcuts_view"]["shown"] == false
    });

    // Its question has the program's name in it: measured once it's shown.
    let _session = capture(&client);
    let state = pila.wait("prompt", |s| {
        let shown = &s["capture_permission"]["shown"];
        shown["text"] == true && width(&shown["panel"]) > wider[2]
    });
    let prompt = width(&state["capture_permission"]["shown"]["panel"]);
    let _ = std::fs::remove_file(&fonts);
    [menu, sheet, prompt]
}

#[test]
fn panels_grow_to_fit_their_text_in_a_longer_language() {
    // English: as designed (nothing is measured).
    let english = panel_widths("C.UTF-8", [0; 3]);
    assert_eq!(english, [220, 860, 720]);
    // Spanish: the menu's "En todos los espacios de trabajo", the keys
    // "arrastrar con el botón derecho", the question "¿Permitir que … capture
    // tu pantalla?" with this test's name in it.
    let spanish = panel_widths("es_ES.UTF-8", english);
    assert!(spanish[0] > english[0], "{spanish:?} {english:?}");
}
