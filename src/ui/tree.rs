use mx_git_viewer::git::status::FileChange;

/// Something listed by its path in the repository.
pub trait Located {
    fn path(&self) -> &str;
}

impl Located for FileChange {
    fn path(&self) -> &str {
        &self.path
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Directory { path: String, label: String, count: usize },
    File { index: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub depth: usize,
    pub node: Node,
}

impl TreeRow {
    pub fn directory(&self) -> Option<&str> {
        match &self.node {
            Node::Directory { path, .. } => Some(path),
            Node::File { .. } => None,
        }
    }
}

pub fn flat_rows(indexes: &[usize]) -> Vec<TreeRow> {
    indexes.iter().map(|&index| TreeRow { depth: 0, node: Node::File { index } }).collect()
}

/// Flattens files into visible tree rows. `indexes` point into `files`.
///
/// Directories with a single child are merged, as IDEs do.
pub fn tree_rows<T: Located>(files: &[T], indexes: &[usize], is_open: &dyn Fn(&str) -> bool) -> Vec<TreeRow> {
    let mut sorted: Vec<usize> = indexes.to_vec();
    sorted.sort_by(|&left, &right| files[left].path().split('/').cmp(files[right].path().split('/')));
    let mut rows: Vec<TreeRow> = Vec::new();
    push_level(files, &sorted, "", 0, is_open, &mut rows);
    rows
}

fn push_level<T: Located>(
    files: &[T],
    level: &[usize],
    base: &str,
    depth: usize,
    is_open: &dyn Fn(&str) -> bool,
    rows: &mut Vec<TreeRow>,
) {
    let inside = |index: usize| -> &str { &files[index].path()[base.len()..] };
    let mut leaves: Vec<usize> = Vec::new();
    let mut start: usize = 0;
    while start < level.len() {
        let Some(name) = first_directory(inside(level[start])) else {
            leaves.push(level[start]);
            start += 1;
            continue;
        };
        let length: usize = level[start..]
            .iter()
            .take_while(|&&index| first_directory(inside(index)) == Some(name))
            .count();
        let group: &[usize] = &level[start..start + length];
        let mut path: String = format!("{base}{name}/");
        while let Some(only) = single_directory(files, group, &path) {
            path.push_str(&only);
            path.push('/');
        }
        let label: String = path[base.len()..path.len() - 1].to_owned();
        rows.push(TreeRow { depth, node: Node::Directory { path: path.clone(), label, count: length } });
        if is_open(&path) {
            push_level(files, group, &path, depth + 1, is_open, rows);
        }
        start += length;
    }
    rows.extend(leaves.into_iter().map(|index| TreeRow { depth, node: Node::File { index } }));
}

/// None for what is right there: a file, or a folder listed as a whole, whose path ends with a slash.
fn first_directory(path: &str) -> Option<&str> {
    path.split_once('/').filter(|(_, rest)| !rest.is_empty()).map(|(name, _)| name)
}

fn single_directory<T: Located>(files: &[T], group: &[usize], path: &str) -> Option<String> {
    let mut names = group.iter().map(|&index| first_directory(&files[index].path()[path.len()..]));
    let first: &str = names.next()??;
    names.all(|name| name == Some(first)).then(|| first.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mx_git_viewer::git::status::ChangeKind;

    #[test]
    fn a_repository_inside_is_one_row_with_its_name() {
        let changes: Vec<FileChange> = ["inner/", "libs/other/", "libs/a.rs"]
            .iter()
            .map(|path| FileChange { path: (*path).to_owned(), old_path: None, kind: ChangeKind::Untracked })
            .collect();
        let rows: Vec<TreeRow> = tree_rows(&changes, &[0, 1, 2], &|_| true);
        let labels: Vec<(usize, &str)> = rows
            .iter()
            .map(|row| match &row.node {
                Node::Directory { label, .. } => (row.depth, label.as_str()),
                Node::File { index } => (row.depth, changes[*index].file_name()),
            })
            .collect();
        assert_eq!(labels, [(0, "libs"), (1, "a.rs"), (1, "other"), (0, "inner")]);
    }

    #[test]
    fn merges_single_child_directories_and_lists_them_first() {
        let changes: Vec<FileChange> = ["README.md", "app/src/ui/a.rs", "app/src/ui/b.rs", "app/src/main.rs"]
            .iter()
            .map(|path| FileChange { path: (*path).to_owned(), old_path: None, kind: ChangeKind::Modified })
            .collect();
        let rows: Vec<TreeRow> = tree_rows(&changes, &[0, 1, 2, 3], &|_| true);
        let labels: Vec<(usize, String)> = rows
            .iter()
            .map(|row| match &row.node {
                Node::Directory { label, count, .. } => (row.depth, format!("{label} {count}")),
                Node::File { index } => (row.depth, changes[*index].file_name().to_owned()),
            })
            .collect();
        let expected: [(usize, &str); 6] =
            [(0, "app/src 3"), (1, "ui 2"), (2, "a.rs"), (2, "b.rs"), (1, "main.rs"), (0, "README.md")];
        assert_eq!(labels, expected.map(|(depth, label)| (depth, label.to_owned())));
        assert_eq!(tree_rows(&changes, &[0, 1, 2, 3], &|_| false).len(), 2);
    }
}
