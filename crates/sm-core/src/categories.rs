// The account's list of categories: names with one of Outlook's 25 colours.
use serde::{Deserialize, Serialize};

// Outlook's presets in its order: Graph's "preset0" is the first, Exchange's color="0" too.
pub const COLORS: [u32; 25] = [
    0xE74856, 0xFF8C00, 0xAB6A3E, 0xD9A600, 0x47A84B, 0x00A3A3, 0x7F8F2A, 0x3A8DDE, 0x8E63CE, 0xD1477F, 0x7A8CA0,
    0x4F6478, 0x8A8A8A, 0x5C5C5C, 0x1F1F1F, 0xA4262C, 0xC45A00, 0x6B4226, 0x9A7600, 0x1E6B2E, 0x006B6B, 0x556010,
    0x1B4F8F, 0x54308F, 0x8A1F4F,
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Category {
    pub name: String,
    // Into COLORS; None is Outlook's "no colour".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<usize>,
}

impl Category {
    pub fn rgb(&self) -> u32 {
        self.color.and_then(|color| COLORS.get(color)).copied().unwrap_or(0x8A8A8A)
    }
}

// What an account starts with where no server keeps a list: Thunderbird's tags in its colours.
pub fn defaults() -> Vec<Category> {
    let colors = [0, 1, 4, 7, 8];
    crate::TAGS
        .iter()
        .zip(colors)
        .map(|(name, color)| Category { name: name.to_string(), color: Some(color) })
        .collect()
}

// Exchange tells two apart by their names in any case.
pub fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

pub fn put(list: &mut Vec<Category>, category: Category) {
    match list.iter_mut().find(|known| same(&known.name, &category.name)) {
        Some(known) => known.color = category.color,
        None => list.push(category),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_a_category_once() {
        let mut list = defaults();
        put(&mut list, Category { name: "work".into(), color: Some(3) });
        put(&mut list, Category { name: "Travel".into(), color: None });
        assert_eq!(list.len(), 6);
        assert_eq!((list[1].name.as_str(), list[1].rgb(), list[5].rgb()), ("Work", COLORS[3], 0x8A8A8A));
    }
}
