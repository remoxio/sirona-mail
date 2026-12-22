use crate::Contact;

// RFC 4180: quoted fields may hold commas, line breaks and doubled quotes.
fn rows(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

// Outlook's and Google's exports: columns are found by their names.
pub fn csv_contacts(text: &str) -> Vec<Contact> {
    let mut rows = rows(text).into_iter();
    let Some(header) = rows.next() else { return Vec::new() };
    let header: Vec<String> = header.iter().map(|name| name.trim().to_lowercase()).collect();
    let column = |names: &[&str]| header.iter().position(|name| names.contains(&name.as_str()));
    let full = column(&["name", "display name", "full name"]);
    let parts: Vec<usize> = ["first name", "given name", "middle name", "additional name", "last name", "family name"]
        .iter()
        .filter_map(|name| column(&[name]))
        .collect();
    let organization = column(&["company", "organization name", "organization 1 - name"]);
    let skip = |name: &str| ["type", "label", "display"].iter().any(|word| name.contains(word));
    let all = |test: &dyn Fn(&str) -> bool| -> Vec<usize> {
        header.iter().enumerate().filter(|(_, name)| test(name) && !skip(name)).map(|(at, _)| at).collect()
    };
    let emails = all(&|name| name.contains("mail") && (name.contains("address") || name.contains("value")));
    let phones = all(&|name| name.contains("phone"));
    let mut found = Vec::new();
    for row in rows {
        let cell = |at: usize| row.get(at).map_or("", |value| value.trim());
        let values = |columns: &[usize]| -> Vec<String> {
            let split = columns.iter().flat_map(|at| cell(*at).split(":::").map(str::trim));
            split.filter(|value| !value.is_empty()).map(str::to_string).collect()
        };
        let emails = values(&emails);
        let mut name = full.map(cell).unwrap_or_default().to_string();
        if name.is_empty() {
            name = parts.iter().map(|at| cell(*at)).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
        }
        if name.is_empty() {
            match emails.first() {
                Some(email) => name = email.clone(),
                None => continue,
            }
        }
        let organization = organization.map(cell).unwrap_or_default().to_string();
        found.push(Contact { name, organization, emails, phones: values(&phones), ..Contact::default() });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_outlook_and_google_exports() {
        let outlook = "\u{feff}First Name,Middle Name,Last Name,Company,E-mail Address,E-mail Type,Mobile Phone\r\n\
                       Ada,,Weber,\"Contoso, Inc.\",ada@contoso.com,SMTP,+36 1 234\r\n,,,,,,\r\n";
        let found = csv_contacts(outlook);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].name.as_str(), found[0].organization.as_str()), ("Ada Weber", "Contoso, Inc."));
        assert_eq!(
            (found[0].emails.clone(), found[0].phones.clone()),
            (vec!["ada@contoso.com".into()], vec!["+36 1 234".into()])
        );
        let google = "Name,E-mail 1 - Label,E-mail 1 - Value,Phone 1 - Value\n\
                      \"Marco \"\"M\"\" Rossi\",* Home,m@x.it ::: marco@y.it,\n,,solo@z.com,\n";
        let found = csv_contacts(google);
        assert_eq!(found[0].name, "Marco \"M\" Rossi");
        assert_eq!(found[0].emails, ["m@x.it", "marco@y.it"]);
        assert_eq!((found[1].name.as_str(), found[1].phones.len()), ("solo@z.com", 0));
    }
}
