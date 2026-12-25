//! What display tools set (wlr-output-management, `Outputs::overrides`),
//! kept for each set of monitors connected: plugged into the dock again, or
//! after a restart, the monitors come back as the user arranged them for
//! that set, and the laptop alone as it was alone. A set nothing was saved
//! for keeps what's set (the config file, and what a tool set meanwhile).
//!
//! In `$XDG_STATE_HOME/pila/outputs.json` (`state_file`), under
//! `monitor-sets`: each set's key (`Pila::monitor_set_key`) and its outputs'
//! settings as `[[output]]` sections would have them (`OutputFile`), read
//! back as the config file's are. Read once, at startup; written on its
//! thread after each change; by the pila that saves sessions alone
//! (`Pila::load_saved_outputs`), so not by a nested one or a second one on
//! a TTY, which keep it in memory. Editing a monitor's `[[output]]` section drops
//! what a tool set for it, saved too (`config_reload.rs`).

use std::collections::HashMap;

use tracing::{info, warn};

use crate::{
    config::{OutputConfig, OutputFile},
    state::Pila,
};

const FILE: &str = "outputs.json";
const KEY: &str = "monitor-sets";

/// Each monitor set's outputs' settings, by output name.
pub type Saved = HashMap<String, HashMap<String, OutputConfig>>;

/// The settings saved, checked as the config file's are: a set with a
/// section that isn't valid is left out. Reads a file: at startup only.
fn read() -> Saved {
    let file: HashMap<String, HashMap<String, OutputFile>> =
        crate::state_file::read_keyed(FILE, KEY, "saved monitor settings");
    file.into_iter()
        .filter_map(|(set, outputs)| {
            let outputs = outputs
                .into_iter()
                .map(|(name, section)| Ok((name, section.validate()?)))
                .collect::<Result<HashMap<_, _>, String>>();
            match outputs {
                Ok(outputs) => Some((set, outputs)),
                Err(err) => {
                    // Not the set: its key has the monitors' serials (`edid.rs`).
                    warn!(err, "saved monitor settings left out");
                    None
                }
            }
        })
        .collect()
}

impl Pila {
    /// Read what's saved, and save from now on, if this pila keeps the
    /// state directory (`SessionManagement::saves`: not a second pila on a
    /// TTY, nor a nested one, which never calls this). Before the outputs
    /// are set up: at startup only.
    pub fn load_saved_outputs(&mut self) {
        if !self.session_management.saves() {
            return;
        }
        self.outputs.saved = read();
        self.outputs.save_outputs = true;
    }

    /// The monitors connected, enabled or not, as a key: each output's name
    /// and the monitor on it (make, model, serial), in order.
    fn monitor_set_key(&self) -> String {
        let mut monitors: Vec<String> = self
            .output_heads()
            .iter()
            .map(|head| {
                let serial = head.serial.as_deref().unwrap_or("");
                format!("{} {} {} {serial}", head.name, head.make, head.model)
                    .trim_end()
                    .to_string()
            })
            .collect();
        monitors.sort();
        monitors.join("; ")
    }

    /// The monitors connected changed (`refresh_output_heads`): the
    /// settings saved for the new set, if any, replace what tools set.
    /// Whether they did: the outputs are to be set up again.
    pub(crate) fn monitor_set_changed(&mut self) -> bool {
        let key = self.monitor_set_key();
        if self.outputs.monitor_set.as_ref() == Some(&key) {
            return false;
        }
        let Some(saved) = self.outputs.saved.get(&key) else {
            self.outputs.monitor_set = Some(key);
            return false;
        };
        let changed = *saved != self.outputs.overrides;
        if changed {
            // Not the key, as in `read`.
            info!(outputs = ?saved.keys(), "monitor settings saved for these monitors");
            self.outputs.overrides = saved.clone();
        }
        self.outputs.monitor_set = Some(key);
        changed
    }

    /// Keep what tools set for the monitors connected now, after a
    /// configuration was applied.
    pub(crate) fn save_output_overrides(&mut self) {
        let key = self.monitor_set_key();
        let names: Vec<String> = self.output_heads().into_iter().map(|h| h.name).collect();
        let set: HashMap<String, OutputConfig> = self
            .outputs
            .overrides
            .iter()
            .filter(|(name, _)| names.contains(name))
            .map(|(name, config)| (name.clone(), config.clone()))
            .collect();
        self.outputs.monitor_set = Some(key.clone());
        self.outputs.saved.insert(key, set);
        self.write_saved_outputs();
    }

    /// Drop what tools set for the outputs `edited` says, from every set
    /// (their `[[output]]` sections were edited).
    pub(crate) fn forget_saved_outputs(&mut self, edited: impl Fn(&str, &str) -> bool) {
        let mut changed = false;
        for (set_key, set) in &mut self.outputs.saved {
            let before = set.len();
            set.retain(|name, _| !edited(set_key, name));
            changed |= set.len() != before;
        }
        self.outputs.saved.retain(|_, set| !set.is_empty());
        if changed {
            self.write_saved_outputs();
        }
    }

    fn write_saved_outputs(&self) {
        if !self.outputs.save_outputs {
            return;
        }
        let file: HashMap<String, HashMap<String, OutputFile>> = self
            .outputs
            .saved
            .iter()
            .map(|(set, outputs)| {
                let outputs = outputs
                    .iter()
                    .map(|(name, config)| (name.clone(), OutputFile::from(config)))
                    .collect();
                (set.clone(), outputs)
            })
            .collect();
        crate::state_file::save_keyed(FILE, KEY, "monitor settings", file);
    }
}

/// The monitor description (`"{make} {model}"` or `"{make} {model} {serial}"`)
/// recorded for `output_name` inside a `monitor_set_key`.
fn monitor_desc_in_key<'a>(set_key: &'a str, output_name: &str) -> Option<&'a str> {
    set_key
        .split("; ")
        .find_map(|part| part.strip_prefix(output_name)?.strip_prefix(' '))
}

/// The `[[output]]` section matching `output_name` and its saved monitor
/// description `desc`, mirroring `Config::output`'s priority (exact EDID with
/// serial, model, then connector name) when that monitor isn't connected now.
fn output_for_saved<'a>(
    config: &'a crate::config::Config,
    output_name: &str,
    desc: Option<&str>,
) -> Option<&'a OutputConfig> {
    if let Some(desc) = desc {
        if let Some(exact) = config.outputs.iter().find(|o| o.name == desc) {
            return Some(exact);
        }
        // `desc` has `"{make} {model} {serial}"` while a model-only section
        // has `"{make} {model}"` (at least one space, followed by a space).
        if let Some(model) = config
            .outputs
            .iter()
            .filter(|o| {
                o.name.contains(' ')
                    && desc
                        .strip_prefix(o.name.as_str())
                        .is_some_and(|rest| rest.starts_with(' '))
            })
            .max_by_key(|o| o.name.len())
        {
            return Some(model);
        }
    }
    config.outputs.iter().find(|o| o.name == output_name)
}

/// Whether a reload changed the `[[output]]` section that applies to
/// `output_name` in saved monitor set `set_key`.
pub(crate) fn saved_output_changed(
    set_key: &str,
    output_name: &str,
    live: Option<&crate::edid::Monitor>,
    old: &crate::config::Config,
    new: &crate::config::Config,
) -> bool {
    let desc = monitor_desc_in_key(set_key, output_name);
    if let Some(monitor) = live {
        let serial = monitor.serial.as_deref().unwrap_or("");
        let live_desc = format!("{} {} {serial}", monitor.make, monitor.model);
        if desc == Some(live_desc.trim_end()) {
            return old.output(output_name, Some(monitor))
                != new.output(output_name, Some(monitor));
        }
    }
    output_for_saved(old, output_name, desc) != output_for_saved(new, output_name, desc)
}

#[cfg(test)]
mod tests {
    use super::saved_output_changed;
    use crate::config::Config;

    fn cfg(toml: &str) -> Config {
        Config::from_toml(toml, &|_| None).unwrap()
    }

    #[test]
    fn saved_output_changed_matches_disconnected_edid_sections() {
        let key = "A pila headless; B GSM 27GL850 ABC";
        let old = cfg("[[output]]\nname = \"GSM 27GL850\"\nscale = 2.0\n");
        let new = cfg("[[output]]\nname = \"GSM 27GL850\"\nscale = 1.5\n");
        assert!(saved_output_changed(key, "B", None, &old, &new));
        assert!(!saved_output_changed(key, "A", None, &old, &new));

        let exact_new = cfg("[[output]]\nname = \"GSM 27GL850\"\nscale = 2.0\n\
             [[output]]\nname = \"GSM 27GL850 ABC\"\nscale = 1.25\n");
        assert!(saved_output_changed(key, "B", None, &old, &exact_new));

        let other = cfg("[[output]]\nname = \"GSM 27GL850\"\nscale = 2.0\n\
             [[output]]\nname = \"DEL U2720Q\"\nscale = 1.5\n");
        assert!(!saved_output_changed(key, "B", None, &old, &other));
    }
}
