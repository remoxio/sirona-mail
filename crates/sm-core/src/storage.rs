// How full a mailbox is, and which folders fill it.
use crate::{Folder, FolderRole};

// In bytes; none where the server does not tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Storage {
    pub used: Option<u64>,
    pub limit: Option<u64>,
    // By folder id.
    pub folders: Vec<(String, u64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub role: Option<FolderRole>,
    pub size: u64,
    pub total: u32,
}

fn flat(folders: &[Folder]) -> Vec<&Folder> {
    folders.iter().flat_map(|folder| std::iter::once(folder).chain(flat(&folder.children))).collect()
}

// The folders worth asking about.
pub fn filled(folders: &[Folder]) -> Vec<String> {
    flat(folders).into_iter().filter(|folder| folder.total > 0).map(|folder| folder.id.clone()).collect()
}

impl Storage {
    // The largest first.
    pub fn rows(&self, folders: &[Folder]) -> Vec<Row> {
        let folders = flat(folders);
        let mut rows: Vec<Row> = self
            .folders
            .iter()
            .filter_map(|(id, size)| {
                let folder = folders.iter().find(|folder| folder.id == *id)?;
                let (name, role) = (folder.name.clone(), folder.role);
                Some(Row { id: id.clone(), name, role, size: *size, total: folder.total })
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.size));
        rows
    }

    pub fn taken(&self) -> u64 {
        self.used.unwrap_or_else(|| self.folders.iter().map(|(_, size)| size).sum())
    }

    // The `most` largest folders and the rest, each as a share of the whole bar: the limit, else what is used.
    pub fn shares(&self, rows: &[Row], most: usize) -> (Vec<f32>, f32) {
        let taken = self.taken();
        let whole = self.limit.unwrap_or(taken).max(taken).max(1) as f32;
        let shown: Vec<u64> = rows.iter().take(most).map(|row| row.size).collect();
        let rest = taken.saturating_sub(shown.iter().sum());
        (shown.into_iter().map(|size| size as f32 / whole).collect(), rest as f32 / whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_the_bar_among_the_largest_folders() {
        let folder = |id: &str, total, children| Folder {
            id: id.into(),
            name: id.to_uppercase(),
            role: None,
            unread: 0,
            total,
            children,
        };
        let folders = [folder("in", 3, vec![folder("sub", 1, vec![])]), folder("none", 0, vec![])];
        assert_eq!(filled(&folders), ["in", "sub"]);
        let sizes = vec![("in".into(), 10), ("sub".into(), 30), ("gone".into(), 5)];
        let mut storage = Storage { used: Some(50), limit: Some(100), folders: sizes };
        let rows = storage.rows(&folders);
        assert_eq!(rows.iter().map(|row| (row.name.as_str(), row.size)).collect::<Vec<_>>(), [("SUB", 30), ("IN", 10)]);
        assert_eq!(storage.shares(&rows, 1), (vec![0.3], 0.2));
        (storage.used, storage.limit) = (None, None);
        assert_eq!((storage.taken(), storage.shares(&rows, 2).1), (45, 5. / 45.));
    }
}
