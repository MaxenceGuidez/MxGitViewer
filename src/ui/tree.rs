use mx_git_viewer::git::status::FileChange;
use rustc_hash::FxHashSet;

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

/// Flattens files into visible tree rows. `indexes` point into `changes`.
///
/// Directories with a single child are merged, as IDEs do.
pub fn flatten(changes: &[FileChange], indexes: &[usize], collapsed: &FxHashSet<String>, flat: bool) -> Vec<TreeRow> {
    if flat {
        return indexes.iter().map(|&index| TreeRow { depth: 0, node: Node::File { index } }).collect();
    }
    let mut sorted: Vec<usize> = indexes.to_vec();
    sorted.sort_by(|&left, &right| changes[left].path.split('/').cmp(changes[right].path.split('/')));
    let mut rows: Vec<TreeRow> = Vec::with_capacity(sorted.len() * 2);
    push_level(changes, &sorted, "", 0, collapsed, &mut rows);
    rows
}

fn push_level(
    changes: &[FileChange],
    files: &[usize],
    base: &str,
    depth: usize,
    collapsed: &FxHashSet<String>,
    rows: &mut Vec<TreeRow>,
) {
    let inside = |index: usize| -> &str { &changes[index].path[base.len()..] };
    let mut leaves: Vec<usize> = Vec::new();
    let mut start: usize = 0;
    while start < files.len() {
        let Some((name, _)) = inside(files[start]).split_once('/') else {
            leaves.push(files[start]);
            start += 1;
            continue;
        };
        let length: usize = files[start..]
            .iter()
            .take_while(|&&index| inside(index).split_once('/').is_some_and(|(other, _)| other == name))
            .count();
        let group: &[usize] = &files[start..start + length];
        let mut path: String = format!("{base}{name}/");
        while let Some(only) = single_directory(changes, group, &path) {
            path.push_str(&only);
            path.push('/');
        }
        let label: String = path[base.len()..path.len() - 1].to_owned();
        let is_collapsed: bool = collapsed.contains(&path);
        rows.push(TreeRow { depth, node: Node::Directory { path: path.clone(), label, count: length } });
        if !is_collapsed {
            push_level(changes, group, &path, depth + 1, collapsed, rows);
        }
        start += length;
    }
    rows.extend(leaves.into_iter().map(|index| TreeRow { depth, node: Node::File { index } }));
}

fn single_directory(changes: &[FileChange], group: &[usize], path: &str) -> Option<String> {
    let mut names = group.iter().map(|&index| changes[index].path[path.len()..].split_once('/').map(|(name, _)| name));
    let first: &str = names.next()??;
    names.all(|name| name == Some(first)).then(|| first.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mx_git_viewer::git::status::ChangeKind;

    #[test]
    fn merges_single_child_directories_and_lists_them_first() {
        let changes: Vec<FileChange> = ["README.md", "app/src/ui/a.rs", "app/src/ui/b.rs", "app/src/main.rs"]
            .iter()
            .map(|path| FileChange { path: (*path).to_owned(), old_path: None, kind: ChangeKind::Modified })
            .collect();
        let rows: Vec<TreeRow> = flatten(&changes, &[0, 1, 2, 3], &FxHashSet::default(), false);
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
    }
}
