//! `[keyboard]`'s lists as the app edits them: `layout` and `variant` are
//! parallel, comma-separated lists (one variant per layout, empty for the
//! layout's own), and `options` a comma-separated list of `group:option`.

/// How many layouts a keymap holds (xkb's groups).
pub const MAX_LAYOUTS: usize = 4;

/// The option groups the app offers a choice in, one option each; the
/// other options in the file are kept as they are.
pub const SHOWN_OPTION_GROUPS: &[&str] = &["grp", "caps", "compose", "lv3"];

/// A layout and its variant (empty: the layout's own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub layout: String,
    pub variant: String,
}

fn split(list: &str) -> Vec<String> {
    list.split(',')
        .map(|item| item.trim().to_string())
        .collect()
}

/// The layouts `layout` and `variant` name.
pub fn layouts(layout: Option<&str>, variant: Option<&str>) -> Vec<Layout> {
    let Some(layout) = layout.filter(|l| !l.trim().is_empty()) else {
        return Vec::new();
    };
    let variants = variant.map(split).unwrap_or_default();
    split(layout)
        .into_iter()
        .enumerate()
        .map(|(i, layout)| Layout {
            layout,
            variant: variants.get(i).cloned().unwrap_or_default(),
        })
        .collect()
}

/// `layout` and `variant` for `layouts`: `None` where the key should go
/// (no layouts: the keymap's default; no variants: none written).
pub fn join(layouts: &[Layout]) -> (Option<String>, Option<String>) {
    if layouts.is_empty() {
        return (None, None);
    }
    let layout = layouts
        .iter()
        .map(|l| l.layout.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let variant = layouts.iter().any(|l| !l.variant.is_empty()).then(|| {
        layouts
            .iter()
            .map(|l| l.variant.as_str())
            .collect::<Vec<_>>()
            .join(",")
    });
    (Some(layout), variant)
}

/// The options `options` names.
pub fn options(options: Option<&str>) -> Vec<String> {
    options
        .map(split)
        .unwrap_or_default()
        .into_iter()
        .filter(|o| !o.is_empty())
        .collect()
}

/// The first option of `group` in `options`.
pub fn option_in<'a>(options: &'a [String], group: &str) -> Option<&'a str> {
    options
        .iter()
        .map(String::as_str)
        .find(|o| o.split_once(':').is_some_and(|(g, _)| g == group))
}

/// `options` with `group`'s replaced by `choice` (none: taken out), where
/// the group's first one was, else last; the others kept in their order.
pub fn with_option(options: &[String], group: &str, choice: Option<&str>) -> Vec<String> {
    let in_group = |o: &str| o.split_once(':').is_some_and(|(g, _)| g == group);
    let mut result = Vec::new();
    let mut placed = false;
    for option in options {
        if in_group(option) {
            if !placed {
                result.extend(choice.map(str::to_string));
                placed = true;
            }
        } else {
            result.push(option.clone());
        }
    }
    if !placed {
        result.extend(choice.map(str::to_string));
    }
    result
}

/// `options` as the config writes it; `None` for none.
pub fn join_options(options: &[String]) -> Option<String> {
    (!options.is_empty()).then(|| options.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(layout: &str, variant: &str) -> Layout {
        Layout {
            layout: layout.into(),
            variant: variant.into(),
        }
    }

    #[test]
    fn layouts_and_variants_pair_up() {
        assert_eq!(
            layouts(Some("us, de,es"), Some(",nodeadkeys")),
            [
                layout("us", ""),
                layout("de", "nodeadkeys"),
                layout("es", "")
            ]
        );
        assert!(layouts(None, Some("intl")).is_empty());
        assert!(layouts(Some(" "), None).is_empty());
    }

    #[test]
    fn variants_are_written_only_when_one_is_set() {
        assert_eq!(join(&[]), (None, None));
        assert_eq!(
            join(&[layout("us", ""), layout("de", "")]),
            (Some("us,de".into()), None)
        );
        assert_eq!(
            join(&[layout("us", ""), layout("de", "nodeadkeys")]),
            (Some("us,de".into()), Some(",nodeadkeys".into()))
        );
    }

    #[test]
    fn an_options_group_is_replaced_in_place_and_the_rest_kept() {
        let current = options(Some(
            "grp:alt_shift_toggle,caps:escape,grp:win_space_toggle,ctrl:nocaps",
        ));
        assert_eq!(option_in(&current, "caps"), Some("caps:escape"));
        assert_eq!(option_in(&current, "lv3"), None);
        assert_eq!(
            with_option(&current, "grp", Some("grp:caps_toggle")),
            ["grp:caps_toggle", "caps:escape", "ctrl:nocaps"]
        );
        assert_eq!(
            with_option(&current, "caps", None),
            [
                "grp:alt_shift_toggle",
                "grp:win_space_toggle",
                "ctrl:nocaps"
            ]
        );
        assert_eq!(
            with_option(&current, "lv3", Some("lv3:ralt_switch"))
                .last()
                .map(String::as_str),
            Some("lv3:ralt_switch")
        );
        // Not "grp" for "grp_led".
        assert_eq!(option_in(&options(Some("grp_led:scroll")), "grp"), None);
        assert_eq!(join_options(&[]), None);
    }
}
