//! `include = ["~/..."]` resolved as Pila resolves it (`src/config/paths.rs`)
//! when `HOME` isn't an absolute path. A test binary of its own: it sets
//! `HOME`, which every thread of the process reads.

use std::path::Path;

use pila_settings_model::document::Config;

#[test]
fn a_relative_home_is_no_home_for_includes() {
    let path = Path::new("/etc/pila/config.toml");
    let text = "include = [\"~/a.toml\"]\n";
    for home in ["home/me", ""] {
        std::env::set_var("HOME", home);
        let config = Config::from_text(path, text).unwrap();
        assert_eq!(
            config.include_paths(),
            [Path::new("/etc/pila/~/a.toml")],
            "HOME={home:?}"
        );
    }
    std::env::set_var("HOME", "/home/me");
    let config = Config::from_text(path, text).unwrap();
    assert_eq!(config.include_paths(), [Path::new("/home/me/a.toml")]);
}
