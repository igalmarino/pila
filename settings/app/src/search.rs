//! The window's search: the rows of every page whose title, group title or
//! tooltip holds each word asked for.
//!
//! It reads the pages as they are shown, not the schema: Displays,
//! Shortcuts, Rules and the keyboard layouts are built by hand, and their
//! rows' titles are the texts as the user reads them, in the user's language.
//! The walk is made for each query, so it never holds a page `fill` or a
//! page's own refill has replaced.

use adw::prelude::*;
use gtk::glib;

use crate::pages::{Page, PAGES};

/// A row that matched.
pub struct Hit {
    pub page: &'static Page,
    pub row: glib::WeakRef<adw::PreferencesRow>,
    /// The row's title, as plain text.
    pub title: String,
    /// Its group's title, if it has one.
    pub group: Option<String>,
}

/// Every row of `stack`'s pages matching `query`, page by page in the
/// sidebar's order, each page's in its own; none for a blank query.
pub fn hits(stack: &gtk::Stack, query: &str) -> Vec<Hit> {
    let words = words(query);
    if words.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for page in PAGES {
        let Some(child) = stack.child_by_name(page.id) else {
            continue;
        };
        collect(&child, page, None, &words, &mut hits);
    }
    hits
}

fn collect(
    widget: &gtk::Widget,
    page: &'static Page,
    group: Option<&str>,
    words: &[String],
    hits: &mut Vec<Hit>,
) {
    if !widget.is_visible() {
        return;
    }
    if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>() {
        let title = plain(row);
        let tooltip = row.tooltip_text().unwrap_or_default();
        let texts = [title.as_str(), group.unwrap_or(""), tooltip.as_str()];
        if !title.is_empty() && matches(words, &texts) {
            hits.push(Hit {
                page,
                row: row.downgrade(),
                title,
                group: group.map(str::to_string),
            });
        }
        return;
    }
    let titled = widget
        .downcast_ref::<adw::PreferencesGroup>()
        .map(|g| g.title().to_string())
        .filter(|title| !title.is_empty());
    let group = titled
        .as_deref()
        .map(|title| plain_text(title, true))
        .or(group.map(str::to_string));
    let mut child = widget.first_child();
    while let Some(widget) = child {
        collect(&widget, page, group.as_deref(), words, hits);
        child = widget.next_sibling();
    }
}

/// A row's title as shown: its markup, if it takes markup, read.
fn plain(row: &adw::PreferencesRow) -> String {
    plain_text(&row.title(), row.uses_markup())
}

fn plain_text(text: &str, markup: bool) -> String {
    if !markup {
        return text.to_string();
    }
    match gtk::pango::parse_markup(text, '\0') {
        Ok((_, plain, _)) => plain.to_string(),
        Err(_) => text.to_string(),
    }
}

/// `text` folded for comparing: case folded and its accents gone, so
/// "animacion" finds "Animación".
fn fold(text: &str) -> String {
    let folded = glib::casefold(text);
    glib::normalize(&folded, glib::NormalizeMode::All)
        .chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect()
}

/// The query's words, folded.
fn words(query: &str) -> Vec<String> {
    fold(query).split_whitespace().map(str::to_string).collect()
}

/// Whether each word is in one of `texts`, a row's title, its group's and
/// its tooltip (anywhere in a word: Chinese writes no spaces).
fn matches(words: &[String], texts: &[&str]) -> bool {
    let haystack = fold(&texts.join("\n"));
    words.iter().all(|word| haystack.contains(word.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(query: &str, title: &str, group: Option<&str>) -> bool {
        matches(&words(query), &[title, group.unwrap_or("")])
    }

    #[test]
    fn case_and_accents_dont_matter() {
        assert!(finds("repeat RATE", "Repeat rate (per second)", None));
        assert!(finds("animacion", "Animación", None));
        assert!(finds("ANIMACIÓN", "animacion", None));
    }

    #[test]
    fn every_word_is_needed() {
        assert!(!finds("repeat delay", "Repeat rate (per second)", None));
        assert!(finds(
            "rate typing",
            "Repeat rate (per second)",
            Some("Typing")
        ));
    }

    #[test]
    fn the_group_counts() {
        assert!(finds("touch", "Tap to click", Some("Touchpad")));
        assert!(!finds("touch", "Tap to click", None));
    }

    #[test]
    fn the_tooltip_counts() {
        let words = words("german variant");
        assert!(matches(&words, &["German", "Layouts", "Variant"]));
        assert!(!matches(&words, &["German", "Layouts", ""]));
    }

    #[test]
    fn a_word_is_found_inside_another() {
        assert!(finds("pad", "Tap to click", Some("Touchpad")));
        assert!(finds("布局", "键盘布局", None));
    }

    #[test]
    fn a_blank_query_has_no_words() {
        assert!(words(" \t ").is_empty());
    }
}
