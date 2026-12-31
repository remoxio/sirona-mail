// An account's named signatures, formatted, beside the one its server may keep for each address.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Signature {
    pub name: String,
    pub html: String,
}

// Which one a message starts with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Pick {
    // The server's for the address it goes out from.
    #[default]
    Address,
    None,
    Named(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Signatures {
    pub new: Pick,
    pub reply: Pick,
    pub list: Vec<Signature>,
}

impl Signatures {
    // The one plain text an account had before.
    pub fn from_text(name: &str, text: &str) -> Self {
        if text.trim().is_empty() {
            return Self::default();
        }
        let pick = Pick::Named(name.to_string());
        let list = vec![Signature { name: name.to_string(), html: crate::rich::paragraphs(text) }];
        Self { new: pick.clone(), reply: pick, list }
    }

    pub fn html<'a>(&'a self, pick: &Pick, address: Option<&'a str>) -> &'a str {
        match pick {
            Pick::Address => address.unwrap_or_default(),
            Pick::None => "",
            Pick::Named(name) => self.named(name).map_or("", |found| &found.html),
        }
    }

    pub fn named(&self, name: &str) -> Option<&Signature> {
        self.list.iter().find(|signature| signature.name == name)
    }

    // A new one without `before`; a new name goes on being the default the old one was.
    pub fn put(&mut self, before: Option<&str>, signature: Signature) {
        let at = before.and_then(|before| self.list.iter().position(|known| known.name == before));
        for pick in [&mut self.new, &mut self.reply] {
            if before.is_some_and(|before| *pick == Pick::Named(before.to_string())) {
                *pick = Pick::Named(signature.name.clone());
            }
        }
        match at {
            Some(at) => self.list[at] = signature,
            None => self.list.push(signature),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.list.retain(|signature| signature.name != name);
        for pick in [&mut self.new, &mut self.reply] {
            if *pick == Pick::Named(name.to_string()) {
                *pick = Pick::default();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_defaults_through_a_new_name_and_a_removal() {
        let mut all = Signatures::from_text("Work", "Ada\nSirona");
        assert_eq!(all.html(&all.new, Some("<b>server</b>")), "<div>Ada</div><div>Sirona</div>");
        all.put(Some("Work"), Signature { name: "Office".into(), html: "<b>Ada</b>".into() });
        all.put(None, Signature { name: "Short".into(), html: "A".into() });
        all.reply = Pick::Named("Short".into());
        assert_eq!((all.html(&all.new, None), all.html(&all.reply, None)), ("<b>Ada</b>", "A"));
        all.remove("Office");
        assert_eq!((all.html(&all.new, Some("server")), all.list.len()), ("server", 1));
        assert_eq!(all.html(&Pick::None, Some("server")), "");
        assert_eq!(Signatures::from_text("Work", " "), Signatures::default());
    }
}
