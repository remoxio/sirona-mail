// Spell checking with the system's Hunspell dictionaries: the user's language, then English.
use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::component::input::SpellChecker;
use gpui_kit::*;
use spellbook::Dictionary;

// shortcut: Hunspell files only, from the system, LibreOffice or the profile; macOS and Windows' own spell checkers are not asked.
const FOLDERS: [&str; 3] = ["/usr/share/hunspell", "/usr/share/myspell/dicts", "/usr/share/myspell"];
// LibreOffice keeps each language's dictionary in a dict-* folder under these.
const LIBREOFFICE: [&str; 4] = [
    "/usr/lib/libreoffice/share/extensions",
    "/Applications/LibreOffice.app/Contents/Resources/extensions",
    "C:\\Program Files\\LibreOffice\\share\\extensions",
    "C:\\Program Files (x86)\\LibreOffice\\share\\extensions",
];

// Where .aff and .dic files may be: the profile's own folder first.
fn folders(own: PathBuf) -> Vec<PathBuf> {
    let office = LIBREOFFICE.iter().filter_map(|base| std::fs::read_dir(base).ok()).flatten().flatten();
    let office = office
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("dict-")));
    std::iter::once(own).chain(FOLDERS.iter().map(PathBuf::from)).chain(office).collect()
}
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
    // macOS and Windows give no LANG; their locale reads "hu-HU".
    let set = set.or_else(|| sm_core::l10n::system_locale().map(|tag| tag.replace('-', "_")));
    let own = set.and_then(|value| value.split(['.', '@']).next().map(str::to_string)).filter(|own| own.contains('_'));
    let mut wanted: Vec<String> = own.into_iter().collect();
    if !wanted.iter().any(|language| language.starts_with("en_")) {
        wanted.push("en_US".into());
    }
    wanted
}

fn load(folders: &[PathBuf], language: &str) -> Option<Dictionary> {
    folders.iter().find_map(|folder| {
        let aff = std::fs::read_to_string(folder.join(format!("{language}.aff"))).ok()?;
        let dic = std::fs::read_to_string(folder.join(format!("{language}.dic"))).ok()?;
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
        let own = file.with_file_name("dictionaries");
        std::thread::spawn(move || {
            let folders = folders(own);
            let _ = filling.set(languages().iter().filter_map(|language| load(&folders, language)).collect());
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
    use super::{folders, load, words};

    #[test]
    fn finds_a_dictionary_in_the_profile() {
        let own = std::env::temp_dir().join(format!("sm-dictionaries-{}", std::process::id()));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("xx_XX.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(own.join("xx_XX.dic"), "1\nszia\n").unwrap();
        let found = load(&folders(own.clone()), "xx_XX").map(|dictionary| dictionary.check("szia"));
        std::fs::remove_dir_all(own).unwrap();
        assert_eq!(found, Some(true));
    }

    #[test]
    fn checks_words_but_not_quotes_links_or_the_signature() {
        let text = "Hello wörld, it's half-done.\n> quoted wrng\nsee https://x.org or a@b.c on 3rd\n-- \nAda Wbr";
        let found: Vec<&str> = words(text).into_iter().map(|range| &text[range]).collect();
        assert_eq!(found, ["Hello", "wörld", "it's", "half-done", "see", "or", "on"]);
    }
}
