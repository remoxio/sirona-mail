// Spell checking with the system's Hunspell dictionaries: the user's language, then English.
use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::component::input::SpellChecker;
use gpui_kit::*;
use spellbook::Dictionary;

// shortcut: Linux's Hunspell folders only; macOS and Windows check nothing until their spell checkers are used.
const FOLDERS: [&str; 3] = ["/usr/share/hunspell", "/usr/share/myspell/dicts", "/usr/share/myspell"];
const MOST_GUESSES: usize = 6;

#[derive(Clone)]
pub struct Speller {
    // Filled once loaded off the UI thread; checks nothing until then.
    dictionaries: Arc<OnceLock<Vec<Dictionary>>>,
    learned: Rc<RefCell<HashSet<String>>>,
    file: PathBuf,
}

impl Global for Speller {}

// "hu_HU.UTF-8" → hu_HU, then English.
fn languages() -> Vec<String> {
    let set =
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
    let own = set.and_then(|value| value.split(['.', '@']).next().map(str::to_string)).filter(|own| own.contains('_'));
    let mut wanted: Vec<String> = own.into_iter().collect();
    if !wanted.iter().any(|language| language.starts_with("en_")) {
        wanted.push("en_US".into());
    }
    wanted
}

fn load(language: &str) -> Option<Dictionary> {
    FOLDERS.iter().find_map(|folder| {
        let aff = std::fs::read_to_string(Path::new(folder).join(format!("{language}.aff"))).ok()?;
        let dic = std::fs::read_to_string(Path::new(folder).join(format!("{language}.dic"))).ok()?;
        Dictionary::new(&aff, &dic)
            .map_err(|error| eprintln!("the {language} dictionary could not be read: {error}"))
            .ok()
    })
}

impl Speller {
    // `file` keeps the words learned, one per line.
    pub fn start(file: PathBuf) -> Self {
        let dictionaries = Arc::new(OnceLock::new());
        let filling = dictionaries.clone();
        std::thread::spawn(move || {
            let _ = filling.set(languages().iter().filter_map(|language| load(language)).collect());
        });
        let learned = std::fs::read_to_string(&file).unwrap_or_default().lines().map(str::to_string).collect();
        Self { dictionaries, learned: Rc::new(RefCell::new(learned)), file }
    }

    fn known(&self, word: &str) -> bool {
        let Some(dictionaries) = self.dictionaries.get() else { return true };
        dictionaries.is_empty()
            || self.learned.borrow().contains(word)
            || dictionaries.iter().any(|dictionary| dictionary.check(word))
    }
}

// The words to check and where: not in quoted lines, nor below the signature mark,
// nor in addresses, links or anything with digits.
pub fn words(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "-- " {
            break;
        }
        if !line.starts_with('>') {
            let mut at = 0;
            for token in line.split_inclusive(char::is_whitespace) {
                let start = line_start + at;
                at += token.len();
                let token = token.trim_end();
                if token.contains(['@', '/', ':', '\\', '_']) || token.chars().any(|c| c.is_ascii_digit()) {
                    continue;
                }
                let mut word_start = None;
                for (offset, c) in token.char_indices().chain([(token.len(), ' ')]) {
                    let inner = (c == '\'' || c == '-' || c == '’')
                        && word_start.is_some()
                        && token[offset + c.len_utf8().min(token.len() - offset)..].starts_with(char::is_alphabetic);
                    match (c.is_alphabetic() || inner, word_start) {
                        (true, None) => word_start = Some(offset),
                        (false, Some(begun)) => {
                            found.push(start + begun..start + offset);
                            word_start = None;
                        }
                        _ => {}
                    }
                }
            }
        }
        line_start += line.len();
    }
    found
}

impl SpellChecker for Speller {
    fn misspelled_words(&self, text: &str, _: &App) -> Vec<Range<usize>> {
        words(text).into_iter().filter(|range| !self.known(&text[range.clone()])).collect()
    }

    fn guesses(&self, word: &str, _: &App) -> Vec<SharedString> {
        let mut guesses = Vec::new();
        for dictionary in self.dictionaries.get().into_iter().flatten() {
            let mut found = Vec::new();
            dictionary.suggest(word, &mut found);
            guesses.extend(found.into_iter().filter(|guess| !guesses.contains(guess)).collect::<Vec<_>>());
        }
        guesses.truncate(MOST_GUESSES);
        guesses.into_iter().map(Into::into).collect()
    }

    fn learn(&self, word: &str, _: &mut App) {
        if self.learned.borrow_mut().insert(word.to_string()) {
            let mut words: Vec<String> = self.learned.borrow().iter().cloned().collect();
            words.sort();
            if let Err(error) = sm_engine::write_atomic(&self.file, (words.join("\n") + "\n").as_bytes(), false) {
                eprintln!("the learned words could not be kept: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn checks_words_but_not_quotes_links_or_the_signature() {
        let text = "Hello wörld, it's half-done.\n> quoted wrng\nsee https://x.org or a@b.c on 3rd\n-- \nAda Wbr";
        let found: Vec<&str> = words(text).into_iter().map(|range| &text[range]).collect();
        assert_eq!(found, ["Hello", "wörld", "it's", "half-done", "see", "or", "on"]);
    }
}
