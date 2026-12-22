// Mail files to import: one .eml, or an mbox holding many.

// The messages in a file: an mbox is split at its "From " lines, anything else is one message.
pub fn messages(bytes: &[u8]) -> Vec<Vec<u8>> {
    if !bytes.starts_with(b"From ") {
        return if bytes.iter().all(u8::is_ascii_whitespace) { Vec::new() } else { vec![bytes.to_vec()] };
    }
    let mut found: Vec<Vec<u8>> = Vec::new();
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        if line.starts_with(b"From ") {
            found.push(Vec::new());
            continue;
        }
        // mboxrd: writing put one ">" before "From " lines; take it off.
        let quoted =
            line.iter().position(|byte| *byte != b'>').is_some_and(|at| at > 0 && line[at..].starts_with(b"From "));
        let line = if quoted { &line[1..] } else { line };
        if let Some(message) = found.last_mut() {
            message.extend_from_slice(line);
        }
    }
    // The blank line written before the next "From ".
    for message in &mut found {
        let blank = if message.ends_with(b"\r\n\r\n") { 2 } else { usize::from(message.ends_with(b"\n\n")) };
        message.truncate(message.len() - blank);
    }
    found.retain(|message| !message.is_empty());
    found
}

// "report.pdf" as its `n`th copy beside the first: "report (2).pdf".
pub fn numbered(name: &str, n: usize) -> String {
    if n < 2 {
        return name.to_string();
    }
    match name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) {
        Some((stem, kind)) => format!("{stem} ({n}).{kind}"),
        None => format!("{name} ({n})"),
    }
}

#[cfg(test)]
mod tests {
    use super::{messages, numbered};

    #[test]
    fn numbers_copies_before_the_kind() {
        assert_eq!(numbered("report.pdf", 1), "report.pdf");
        assert_eq!(numbered("report.pdf", 2), "report (2).pdf");
        assert_eq!(numbered(".profile", 3), ".profile (3)");
        assert_eq!(numbered("notes", 2), "notes (2)");
    }

    #[test]
    fn splits_an_mbox_and_keeps_an_eml_whole() {
        let mbox = b"From a@x Mon Dec 21 10:00:00 2026\nSubject: one\n\n>From the start\n\nFrom b@x Tue Dec 22 10:00:00 2026\nSubject: two\n\nbye\n";
        let found = messages(mbox);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], b"Subject: one\n\nFrom the start\n");
        assert_eq!(found[1], b"Subject: two\n\nbye\n");
        assert_eq!(messages(b"Subject: x\r\n\r\nhi"), [b"Subject: x\r\n\r\nhi".to_vec()]);
        assert!(messages(b" \n").is_empty());
    }
}
