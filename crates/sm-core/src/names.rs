// A full name as a list by last name shows it: "Ada Lovelace" as "Lovelace, Ada".
// shortcut: takes the last word as the family name; cards' N field would be exact, read it if this misorders names.
pub fn last_first(name: &str) -> String {
    let name = name.trim();
    match name.rsplit_once(' ') {
        Some((given, family)) if !name.contains(',') => format!("{family}, {}", given.trim_end()),
        _ => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::last_first;

    #[test]
    fn puts_the_last_word_first() {
        assert_eq!(last_first("Ada Lovelace"), "Lovelace, Ada");
        assert_eq!(last_first(" Ada  King Lovelace "), "Lovelace, Ada  King");
        assert_eq!(last_first("Lovelace, Ada"), "Lovelace, Ada");
        assert_eq!(last_first("Ada"), "Ada");
        assert_eq!(last_first(""), "");
    }
}
