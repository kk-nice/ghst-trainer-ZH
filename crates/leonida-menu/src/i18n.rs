//! The local patch: the menu's one Chinese table.
//!
//! The source of this fork stays English — the same lines, the same words the upstream repository
//! has — so a new upstream release can be merged without a thousand hand edits. Chinese lives in
//! [`crate::i18n_zh::ZH`], an English -> Chinese table, and is put on at run time:
//!
//! * the menu's rows, page titles and choices are translated once, when [`crate::tree::pages`]
//!   builds them ([`localize`]);
//! * the receipts and notices the backend hands back are matched against the table's templates
//!   ([`tr_owned`]) — `Previews {}.` finds `预{览}.`-style Chinese without touching any of the
//!   hundreds of call sites;
//! * whatever the table does not know stays English, which is exactly what a new upstream string
//!   should do until somebody translates it.
//!
//! The language is `lang = en|zh` in `ghst-trainer.ini`; a missing key means English, the source.
//! Log lines (`ghst-trainer.log`) are never translated: they are for reading the crash trace.

use crate::config::Lang;
use crate::i18n_zh::ZH;
use crate::model::{Item, Kind, Page};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

/// 0 = English (the source), 1 = Chinese (the table).
static LANG: AtomicU8 = AtomicU8::new(0);

/// Set when a language row asked the pages to be built again (read once by the app's thread).
static RELOCALIZE: AtomicBool = AtomicBool::new(false);

/// Asks the app to build the pages again: the local patch does this after Settings > Language, so
/// the menu in front of the player changes language at once.
pub fn ask_relocalize() {
    RELOCALIZE.store(true, Ordering::Relaxed);
}

/// Whether somebody asked for the pages to be built again; clears the ask.
pub fn take_relocalize() -> bool {
    RELOCALIZE.swap(false, Ordering::Relaxed)
}

/// Sets the language the menu is drawn in.
pub fn set_lang(lang: Lang) {
    LANG.store(
        match lang {
            Lang::En => 0,
            Lang::Zh => 1,
        },
        Ordering::Relaxed,
    );
}

/// The language the menu is drawn in.
pub fn lang() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::Zh,
        _ => Lang::En,
    }
}

/// The table, as a map, built once.
fn map() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| ZH.iter().copied().collect())
}

/// The translations already handed out, so the same text is leaked once and not once a frame.
fn cache() -> &'static Mutex<HashMap<String, &'static str>> {
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The Chinese for a fixed menu string, or the string itself when the table has no entry.
pub fn tr(text: &'static str) -> &'static str {
    if lang() == Lang::En {
        return text;
    }
    if let Some(zh) = map().get(text) {
        return zh;
    }
    if let Some(zh) = cache().lock().unwrap_or_else(|e| e.into_inner()).get(text) {
        return *zh;
    }
    text
}
/// The Chinese for a string built at run time: a template from the table, with this call's values
/// put back into it. `Previews {}.` + `on` gives the Chinese template with `开` in the slot.
/// Text the table does not know is handed back as it is, so nothing is ever lost.
pub fn tr_owned(text: &str) -> String {
    if lang() == Lang::En {
        return text.to_owned();
    }
    if let Some(zh) = map().get(text) {
        return (*zh).to_owned();
    }
    {
        let cached = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(zh) = cached.get(text) {
            return (*zh).to_owned();
        }
    }
    let Some(zh) = by_template(text) else {
        return text.to_owned();
    };
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    let zh: &'static str = cache
        .entry(text.to_owned())
        .or_insert_with(|| Box::leak(zh.into_boxed_str()));
    (*zh).to_owned()
}

/// The `{...}` slots of a template, and the words between them.
fn slots(template: &str) -> (Vec<&str>, usize) {
    let mut words = Vec::new();
    let (mut at, mut count) = (0, 0);
    while let Some(open) = template[at..].find('{') {
        let open = at + open;
        let Some(close) = template[open..].find('}') else {
            break;
        };
        words.push(&template[at..open]);
        at = open + close + 1;
        count += 1;
    }
    words.push(&template[at..]);
    (words, count)
}

/// The name of each `{...}` slot (`noun` for `{noun}`, empty for `{}` and `{0}`).
fn slot_names(template: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut at = 0;
    while let Some(open) = template[at..].find('{') {
        let open = at + open;
        let Some(close) = template[open..].find('}') else {
            break;
        };
        let inner = &template[open + 1..open + close];
        let name = inner.split([':', '}']).next().unwrap_or("");
        names.push(
            if name.is_empty() || name.chars().all(|c| c.is_ascii_digit()) {
                String::new()
            } else {
                name.to_owned()
            },
        );
        at = open + close + 1;
    }
    names
}

/// Matches `text` against every template in the table; the one that fits with the most literal
/// text wins (`{at}: money {value:?} is not on or off` beats a shorter one that also fits).
fn by_template(text: &str) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for (en, zh) in ZH.iter().copied() {
        if !en.contains('{') || en == zh {
            continue;
        }
        let (words, count) = slots(en);
        if count == 0 {
            continue;
        }
        let (zh_words, zh_count) = slots(zh);
        if zh_count != count {
            continue;
        }
        let Some(values) = fit(text, &words) else {
            continue;
        };
        // A value that is itself a word of the table is translated too (`on` -> `开`), exactly, so
        // this cannot recurse.
        let values: Vec<&str> = values
            .iter()
            .map(|v| map().get(*v).copied().unwrap_or(v))
            .collect();
        let literal: usize = words.iter().map(|w| w.chars().count()).sum();
        if best.as_ref().is_none_or(|(b, _)| literal > *b) {
            // Chinese often puts the slots in another order (`No {noun} matches "{inner}"` becomes
            // `没有匹配"{inner}"的{noun}`), so a named slot takes the value of the same name; a
            // `{}` slot takes its turn.
            let en_names = slot_names(en);
            let zh_names = slot_names(zh);
            let mut out = String::with_capacity(zh.len() + text.len());
            for (i, word) in zh_words.iter().enumerate() {
                out.push_str(word);
                let named = zh_names.get(i).filter(|n| !n.is_empty()).and_then(|n| {
                    en_names
                        .iter()
                        .position(|m| m == n)
                        .and_then(|j| values.get(j))
                });
                if let Some(v) = named.or_else(|| values.get(i)) {
                    out.push_str(v);
                }
            }
            best = Some((literal, out));
        }
    }
    best.map(|(_, out)| out)
}

/// The values of `text`'s slots, if it fits the template: the first and the last word anchor the
/// ends, the words in between have to appear in this order.
fn fit<'a>(text: &'a str, words: &[&str]) -> Option<Vec<&'a str>> {
    let first = words.first()?;
    let last = words.last()?;
    let mut rest = text.strip_prefix(first)?;
    if words.len() == 1 {
        return (rest.is_empty()).then(|| Vec::new());
    }
    let mut values = Vec::with_capacity(words.len() - 1);
    for word in &words[1..words.len() - 1] {
        let at = rest.find(word)?;
        values.push(&rest[..at]);
        rest = &rest[at + word.len()..];
    }
    let tail = rest.strip_suffix(last)?;
    values.push(tail);
    Some(values)
}

/// Puts the table on a page: the title, every row's label and help, and a choice's labels.
pub fn localize_page(page: &mut Page) {
    page.title = tr(page.title);
    for item in &mut page.items {
        localize_item(item);
    }
}

fn localize_item(item: &mut Item) {
    item.label = tr(item.label);
    item.help = tr(item.help);
    if let Kind::Choice(options) = item.kind {
        let zh: Vec<&'static str> = options.iter().map(|o| tr(o)).collect();
        item.kind = Kind::Choice(Box::leak(zh.into_boxed_slice()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_the_source_and_a_missing_key_stays_english() {
        set_lang(Lang::En);
        assert_eq!(tr("God mode"), "God mode");
        assert_eq!(tr_owned("Previews on."), "Previews on.");
        set_lang(Lang::En);
    }

    #[test]
    fn the_table_translates_a_fixed_string() {
        set_lang(Lang::Zh);
        assert_eq!(tr("God mode"), "无敌");
        set_lang(Lang::En);
    }

    #[test]
    fn a_receipt_finds_its_template_and_keeps_this_calls_values() {
        set_lang(Lang::Zh);
        let line = tr_owned("Previews on.");
        assert_eq!(line, "预览图：开。");
        set_lang(Lang::En);
    }

    #[test]
    fn a_string_the_table_does_not_know_comes_back_untouched() {
        set_lang(Lang::Zh);
        assert_eq!(tr_owned("no such line 12345"), "no such line 12345");
        set_lang(Lang::En);
    }

    #[test]
    fn a_template_puts_the_values_in_the_chinese_order() {
        set_lang(Lang::Zh);
        // English: No {noun} matches "{inner}" — Chinese: 没有匹配"{inner}"的{noun}
        assert_eq!(
            tr_owned("No vehicles matches \"tank\""),
            "没有匹配“tank”的载具"
        );
        set_lang(Lang::En);
    }
}
