use mx_git_viewer::git::diff::{RowKey, RowSelection};

/// Part of a changed file that goes into the next commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Inclusion {
    #[default]
    None,
    Rows(RowSelection),
    All,
}

impl Inclusion {
    pub fn contains(&self, key: &RowKey) -> bool {
        match self {
            Self::None => false,
            Self::Rows(selection) => selection.contains(key),
            Self::All => true,
        }
    }

    /// Adds or removes rows. `every` lists all the changed rows of the file.
    pub fn with_rows(&self, every: &[RowKey], rows: &[RowKey], is_included: bool) -> Self {
        let mut selection: RowSelection = every.iter().filter(|key| self.contains(key)).copied().collect();
        for key in rows {
            if is_included { selection.insert(*key); } else { selection.remove(key); }
        }
        match selection.len() {
            0 => Self::None,
            count if count == every.len() => Self::All,
            _ => Self::Rows(selection),
        }
    }
}
