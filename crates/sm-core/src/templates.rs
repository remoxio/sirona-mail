// Saved messages to start new ones from, named by their subject.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub subject: String,
    pub text: String,
}

impl Template {
    // What was written, without the signature below it.
    pub fn of(subject: &str, body: &str) -> Self {
        let text = body.split("\n-- \n").next().unwrap_or_default().trim_end();
        Template { subject: subject.trim().to_string(), text: format!("{text}\n") }
    }

    pub fn name(&self) -> &str {
        if self.subject.trim().is_empty() { "(No subject)" } else { self.subject.trim() }
    }

    // The name as shown; `name` stays the key.
    pub fn label(&self) -> String {
        if self.subject.trim().is_empty() { crate::t!("templates.no_subject") } else { self.subject.trim().to_string() }
    }
}

// One per name, the newest kept, in name order.
pub fn keep(list: &mut Vec<Template>, template: Template) {
    list.retain(|kept| kept.name() != template.name());
    list.push(template);
    list.sort_by_key(|kept| kept.name().to_lowercase());
}

// Its text goes above what is written; its subject only where there is none.
pub fn applied(template: &Template, subject: &str, body: &str) -> (String, String) {
    let subject = if subject.trim().is_empty() { template.subject.clone() } else { subject.to_string() };
    let text = template.text.trim_end();
    let body = if body.trim().is_empty() { format!("{text}\n") } else { format!("{text}\n{body}") };
    (subject, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(subject: &str, text: &str) -> Template {
        Template { subject: subject.into(), text: text.into() }
    }

    #[test]
    fn keeps_one_per_name_and_fills_in() {
        let mut list = vec![template("Weekly report", "Old")];
        keep(&mut list, template("Agenda", "1."));
        keep(&mut list, template("Weekly report", "Done:\n"));
        assert_eq!(list.iter().map(Template::name).collect::<Vec<_>>(), ["Agenda", "Weekly report"]);
        assert_eq!(applied(&list[1], "", ""), ("Weekly report".into(), "Done:\n".into()));
        assert_eq!(applied(&list[1], "Mine", "\n\n-- \nAda"), ("Mine".into(), "Done:\n\n\n-- \nAda".into()));
        assert_eq!(Template::of(" Agenda ", "1. Plan\n\n-- \nAda"), template("Agenda", "1. Plan\n"));
    }
}
