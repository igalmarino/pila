//! The keyboard layouts, their variants and the options xkeyboard-config
//! offers, from its `evdev.xml` (the rules Pila's keymap is built with).

use std::path::{Path, PathBuf};

use quick_xml::events::Event;

/// A layout and its variants.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    pub name: String,
    pub description: String,
    pub variants: Vec<Item>,
}

/// A variant, a model or an option: its name and its description.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    pub name: String,
    pub description: String,
}

/// A group of options (`grp`: switching layouts) and its options.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OptionGroup {
    pub name: String,
    pub description: String,
    /// Whether more than one of its options may be on at once.
    pub multiple: bool,
    pub options: Vec<Item>,
}

/// What `evdev.xml` lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Registry {
    pub models: Vec<Item>,
    pub layouts: Vec<Layout>,
    pub option_groups: Vec<OptionGroup>,
}

impl Registry {
    /// The layout called `name`.
    pub fn layout(&self, name: &str) -> Option<&Layout> {
        self.layouts.iter().find(|l| l.name == name)
    }

    /// The group of the options written `prefix:…` (the group's own name
    /// may be another: "Compose key" for `compose:`).
    pub fn option_group(&self, prefix: &str) -> Option<&OptionGroup> {
        self.option_groups.iter().find(|g| {
            g.options
                .first()
                .and_then(|o| o.name.split_once(':'))
                .is_some_and(|(p, _)| p == prefix)
        })
    }

    /// Only the layouts whose symbols are in `root` (evdev.xml lists
    /// `custom`, whose file is the user's to make).
    pub fn installed(mut self, root: &Path) -> Registry {
        self.layouts
            .retain(|l| root.join("symbols").join(&l.name).is_file());
        self
    }
}

/// xkeyboard-config's directory: `$XKB_CONFIG_ROOT`, else the usual place.
pub fn root() -> PathBuf {
    std::env::var_os("XKB_CONFIG_ROOT")
        .filter(|r| !r.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/X11/xkb"))
}

/// The system's registry, its installed layouts only, or an error saying
/// why there's none.
pub fn registry() -> Result<Registry, String> {
    let root = root();
    let path = root.join("rules/evdev.xml");
    let text =
        std::fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    let registry = parse(&text).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(registry.installed(&root))
}

/// What's in a `configItem` being read.
#[derive(Default)]
struct ConfigItem {
    name: String,
    description: String,
}

/// Read an `evdev.xml`.
pub fn parse(text: &str) -> Result<Registry, String> {
    let mut reader = quick_xml::Reader::from_str(text);
    let mut registry = Registry::default();
    // The open elements, outermost first.
    let mut stack: Vec<String> = Vec::new();
    let mut item = ConfigItem::default();
    let mut multiple = false;
    loop {
        let event = reader.read_event().map_err(|err| err.to_string())?;
        match event {
            Event::Start(start) => {
                let name = start.local_name().as_ref().to_string();
                if name == "group" {
                    multiple = start
                        .try_get_attribute("allowMultipleSelection")
                        .ok()
                        .flatten()
                        .is_some_and(|a| a.value == "true");
                }
                if name == "configItem" {
                    item = ConfigItem::default();
                }
                stack.push(name);
            }
            Event::Text(text) => {
                let text = text.xml10_content();
                push_text(&stack, &mut item, &text);
            }
            Event::GeneralRef(reference) => {
                let name = reference.xml10_content();
                let resolved = match reference.resolve_char_ref() {
                    Ok(Some(c)) => Some(c.to_string()),
                    _ => quick_xml::escape::resolve_predefined_entity(&name).map(str::to_string),
                };
                if let Some(text) = resolved {
                    push_text(&stack, &mut item, &text);
                }
            }
            Event::End(_) => {
                let Some(name) = stack.pop() else {
                    continue;
                };
                if name == "configItem" {
                    let item = std::mem::take(&mut item);
                    let item = Item {
                        name: item.name.trim().to_string(),
                        description: item.description.trim().to_string(),
                    };
                    place(&mut registry, &stack, item, multiple);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(registry)
}

/// Text inside a `configItem`'s `name` or `description`.
fn push_text(stack: &[String], item: &mut ConfigItem, text: &str) {
    match stack
        .iter()
        .rev()
        .take(2)
        .map(String::as_str)
        .collect::<Vec<_>>()[..]
    {
        ["name", "configItem"] => item.name.push_str(text),
        ["description", "configItem"] => item.description.push_str(text),
        _ => {}
    }
}

/// A finished `configItem`, in whatever `stack` says it describes.
fn place(registry: &mut Registry, stack: &[String], item: Item, multiple: bool) {
    match stack.last().map(String::as_str) {
        Some("model") => registry.models.push(item),
        Some("layout") => registry.layouts.push(Layout {
            name: item.name,
            description: item.description,
            variants: Vec::new(),
        }),
        Some("variant") => {
            if let Some(layout) = registry.layouts.last_mut() {
                layout.variants.push(item);
            }
        }
        Some("group") => registry.option_groups.push(OptionGroup {
            name: item.name,
            description: item.description,
            multiple,
            options: Vec::new(),
        }),
        Some("option") => {
            if let Some(group) = registry.option_groups.last_mut() {
                group.options.push(item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVDEV: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xkbConfigRegistry SYSTEM "xkb.dtd">
<xkbConfigRegistry version="1.1">
  <modelList>
    <model><configItem><name>pc105</name><description>Generic 105-key PC</description><vendor>Generic</vendor></configItem></model>
  </modelList>
  <layoutList>
    <layout>
      <configItem><name>us</name><shortDescription>en</shortDescription><description>English (US)</description>
        <languageList><iso639Id>eng</iso639Id></languageList></configItem>
      <variantList>
        <variant><configItem><name>intl</name><description>English (US, intl., with dead keys)</description></configItem></variant>
      </variantList>
    </layout>
    <layout><configItem><name>de</name><description>German</description></configItem></layout>
  </layoutList>
  <optionList>
    <group allowMultipleSelection="true">
      <configItem><name>grp</name><description>Switching to another layout</description></configItem>
      <option><configItem><name>grp:alt_shift_toggle</name><description>Alt+Shift</description></configItem></option>
    </group>
    <group><configItem><name>caps</name><description>Caps Lock &amp; behavior</description></configItem>
      <option><configItem><name>caps:escape</name><description>Make Caps Lock an additional Esc</description></configItem></option>
    </group>
  </optionList>
</xkbConfigRegistry>"#;

    #[test]
    fn layouts_variants_models_and_options_are_read() {
        let registry = parse(EVDEV).unwrap();
        assert_eq!(registry.models[0].name, "pc105");
        let us = registry.layout("us").unwrap();
        assert_eq!(us.description, "English (US)");
        assert_eq!(us.variants[0].name, "intl");
        assert!(registry.layout("de").unwrap().variants.is_empty());
        let groups = &registry.option_groups;
        assert_eq!((groups[0].name.as_str(), groups[0].multiple), ("grp", true));
        assert_eq!(groups[0].options[0].name, "grp:alt_shift_toggle");
        assert_eq!(groups[1].description, "Caps Lock & behavior");
        assert!(!groups[1].multiple);
    }

    /// The system's own file, where there is one: no layout without a
    /// name, and the usual ones there.
    #[test]
    fn the_systems_registry_reads() {
        let Ok(registry) = registry() else {
            return;
        };
        assert!(registry.layout("us").is_some());
        assert!(registry.layout("custom").is_none());
        assert_eq!(
            registry
                .option_group("compose")
                .map(|g| g.description.as_str()),
            Some("Position of Compose key")
        );
        assert!(registry.layouts.iter().all(|l| !l.name.is_empty()));
        assert!(registry.option_groups.iter().any(|g| g.name == "grp"));
    }
}
