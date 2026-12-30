// Spell checking with the system's Hunspell dictionaries: the app's language, the system's, then English.
use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, RwLock};

use gpui_kit::component::input::SpellChecker;
use gpui_kit::*;
use spellbook::{Dictionary, ParseDictionaryErrorSource};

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

// Each with its language ("pl_PL"); None while loading.
type Loaded = Option<Vec<(String, Dictionary)>>;

#[derive(Clone)]
pub struct Speller {
    // Filled once loaded off the UI thread, each with its language; checks nothing until then.
    dictionaries: Arc<RwLock<Loaded>>,
    learned: Rc<RefCell<HashSet<String>>>,
    file: PathBuf,
}

impl Global for Speller {}

// The app's language ("pt-BR" → pt_BR, "de" any de_*), the system's ("hu_HU.UTF-8" → hu_HU), then English.
fn languages(app: &str) -> Vec<String> {
    let app = (!app.starts_with("en") && !app.starts_with("zh")).then(|| app.replace('-', "_"));
    let set =
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
    // macOS and Windows give no LANG; their locale reads "hu-HU".
    let set = set.or_else(|| sm_core::l10n::system_locale().map(|tag| tag.replace('-', "_")));
    let own = set.and_then(|value| value.split(['.', '@']).next().map(str::to_string)).filter(|own| own.contains('_'));
    let mut wanted: Vec<String> = app.into_iter().collect();
    // The system's region of the same language is the better pick: de_AT before any de_*.
    if let Some(own) = own {
        match wanted.first().is_some_and(|app| own.starts_with(&format!("{app}_"))) {
            true => wanted[0] = own,
            false if !wanted.contains(&own) => wanted.push(own),
            false => {}
        }
    }
    if !wanted.iter().any(|language| language.starts_with("en_")) {
        wanted.push("en_US".into());
    }
    wanted
}

// A bare language ("de") takes the first of its regions found.
fn load(folders: &[PathBuf], language: &str) -> Option<Dictionary> {
    folders.iter().find_map(|folder| {
        let name = match language.contains('_') {
            true => language.to_string(),
            false => {
                let mut regions: Vec<String> = std::fs::read_dir(folder)
                    .ok()?
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok()?.strip_suffix(".aff").map(str::to_string))
                    .filter(|name| name.strip_prefix(language).is_some_and(|rest| rest.starts_with('_')))
                    .collect();
                regions.sort();
                regions.into_iter().next()?
            }
        };
        let aff = std::fs::read(folder.join(format!("{name}.aff"))).ok()?;
        let dic = std::fs::read(folder.join(format!("{name}.dic"))).ok()?;
        let (aff, dic) = sm_core::dictionaries::as_text(&aff, &dic)?;
        lenient(aff, dic).map_err(|error| eprintln!("the {language} dictionary could not be read: {error}")).ok()
    })
}

// As Hunspell, past a line it can't read (Danish "A/S", Turkish's flag 0): a .aff line is left out,
// a .dic word kept without its flags.
fn lenient(mut aff: String, mut dic: String) -> Result<Dictionary, spellbook::ParseDictionaryError> {
    let mut left = 50;
    loop {
        let error = match Dictionary::new(&aff, &dic) {
            Ok(dictionary) => return Ok(dictionary),
            Err(error) => error,
        };
        let Some(number) = error.line_number.filter(|number| *number > 0 && left > 0) else { return Err(error) };
        left -= 1;
        let text = match error.source {
            ParseDictionaryErrorSource::Aff => &mut aff,
            ParseDictionaryErrorSource::Dic => &mut dic,
        };
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        let Some(line) = lines.get_mut(number - 1) else { return Err(error) };
        match (error.source, line.split_once('/')) {
            (ParseDictionaryErrorSource::Dic, Some((word, _))) if !word.is_empty() => *line = word.to_string(),
            _ => line.clear(),
        }
        *text = lines.join("\n");
    }
}

impl Speller {
    // `file` keeps the words learned, one per line.
    pub fn start(file: PathBuf) -> Self {
        let learned = std::fs::read_to_string(&file).unwrap_or_default().lines().map(str::to_string).collect();
        let speller = Self { dictionaries: Default::default(), learned: Rc::new(RefCell::new(learned)), file };
        _ = speller.reload();
        speller
    }

    // The profile's own dictionaries, where downloaded ones go.
    pub fn folder(&self) -> PathBuf {
        self.file.with_file_name("dictionaries")
    }

    // Loads the dictionaries again off the UI thread, as after one is downloaded.
    pub fn reload(&self) -> std::thread::JoinHandle<()> {
        let filling = self.dictionaries.clone();
        let own = self.folder();
        std::thread::spawn(move || {
            let folders = folders(own);
            let wanted = languages(sm_core::l10n::language());
            let found = wanted.into_iter().filter_map(|language| Some((language.clone(), load(&folders, &language)?)));
            *filling.write().unwrap() = Some(found.collect());
        })
    }

    // Whether the app's language has a dictionary; None while loading.
    pub fn has_own(&self) -> Option<bool> {
        let own = sm_core::l10n::language().replace('-', "_");
        let loaded = self.dictionaries.read().unwrap();
        loaded
            .as_ref()
            .map(|all| all.iter().any(|(language, _)| language == &own || language.starts_with(&format!("{own}_"))))
    }

    pub fn loaded(&self) -> bool {
        self.dictionaries.read().unwrap().is_some()
    }

    pub fn misspelled(&self, text: &str) -> Vec<Range<usize>> {
        words(text).into_iter().filter(|range| !self.known(&text[range.clone()])).collect()
    }

    fn known(&self, word: &str) -> bool {
        let loaded = self.dictionaries.read().unwrap();
        let Some(dictionaries) = loaded.as_ref() else { return true };
        // Thai, Chinese, Hindi… only by their own dictionary, never flagged by English's.
        let latin = word.chars().all(|c| (c as u32) < 0x530);
        let fit = |language: &str| latin || !language.starts_with("en_");
        dictionaries.iter().all(|(language, _)| !fit(language))
            || self.learned.borrow().contains(word)
            || dictionaries.iter().any(|(language, dictionary)| fit(language) && dictionary.check(word))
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
        self.misspelled(text)
    }

    fn guesses(&self, word: &str, _: &App) -> Vec<SharedString> {
        let mut guesses = Vec::new();
        for (_, dictionary) in self.dictionaries.read().unwrap().iter().flatten() {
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
    use super::{folders, languages, load, words};

    #[test]
    fn reads_past_lines_hunspell_would_skip() {
        let aff = "SET UTF-8\nFLAG num\nSFX 0 N 1\nSFX 0 0 s .\nSFX 7 N 1\nSFX 7 0 s .\n".to_string();
        let dic = "3\nA/S\ncat/7\nseven/0,7\n".to_string();
        let dictionary = super::lenient(aff, dic).unwrap();
        assert!(dictionary.check("cats") && dictionary.check("seven") && !dictionary.check("sevens"));
    }

    #[test]
    fn english_leaves_other_scripts_alone() {
        let english = spellbook::Dictionary::new("SET UTF-8\n", "1\nhello\n").unwrap();
        let speller = super::Speller {
            dictionaries: std::sync::Arc::new(std::sync::RwLock::new(Some(vec![("en_US".to_string(), english)]))),
            learned: Default::default(),
            file: Default::default(),
        };
        assert!(speller.known("hello") && speller.known("สวัสดี") && !speller.known("helo"));
    }

    #[test]
    fn picks_the_apps_language_then_english() {
        let wanted = languages("pt-BR");
        assert_eq!(wanted.first().map(String::as_str), Some("pt_BR"));
        assert!(wanted.iter().any(|language| language.starts_with("en_")));
        assert!(!languages("zh-Hans").iter().any(|language| language.starts_with("zh")));
    }

    #[test]
    fn finds_a_dictionary_in_the_profile() {
        let own = std::env::temp_dir().join(format!("sm-dictionaries-{}", std::process::id()));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("xx_XX.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(own.join("xx_XX.dic"), "1\nszia\n").unwrap();
        let found = load(&folders(own.clone()), "xx_XX").map(|dictionary| dictionary.check("szia"));
        let by_language = load(&folders(own.clone()), "xx").map(|dictionary| dictionary.check("szia"));
        std::fs::remove_dir_all(own).unwrap();
        assert_eq!((found, by_language), (Some(true), Some(true)));
    }

    #[test]
    fn checks_words_but_not_quotes_links_or_the_signature() {
        let text = "Hello wörld, it's half-done.\n> quoted wrng\nsee https://x.org or a@b.c on 3rd\n-- \nAda Wbr";
        let found: Vec<&str> = words(text).into_iter().map(|range| &text[range]).collect();
        assert_eq!(found, ["Hello", "wörld", "it's", "half-done", "see", "or", "on"]);
    }
}
