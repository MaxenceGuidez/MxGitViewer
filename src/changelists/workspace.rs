use crate::git::status::FileChange;
use anyhow::{Result, ensure};
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::ops::Range;

const PROJECT_DIR: &str = "$PROJECT_DIR$/";
const COMPONENT: &str = "ChangeListManager";

/// A change as an IDE records it, with repository-relative paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedChange {
    pub before: Option<String>,
    pub after: Option<String>,
}

impl ListedChange {
    pub fn matches(&self, change: &FileChange) -> bool {
        change
            .all_paths()
            .any(|path| self.before.as_ref() == Some(path) || self.after.as_ref() == Some(path))
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        let shares = |path: &Option<String>| path.is_some() && (*path == other.before || *path == other.after);
        shares(&self.before) || shares(&self.after)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Changelist {
    pub id: String,
    pub name: String,
    pub comment: String,
    pub is_active: bool,
    pub changes: Vec<ListedChange>,
}

impl Changelist {
    pub fn default_list() -> Self {
        Self {
            // stable, so queued edits can refer to it before it is written
            id: "00000000-0000-4000-8000-000000000000".to_owned(),
            name: "Changes".to_owned(),
            comment: String::new(),
            is_active: true,
            changes: Vec::new(),
        }
    }
}

#[derive(Default)]
struct Parsed {
    lists: Vec<Changelist>,
    /// Bytes from the first `<list` to the end of the last one.
    lists_span: Option<Range<usize>>,
    /// Offset right after the component's opening tag.
    component_start: Option<usize>,
}

pub fn parse(xml: &str, prefix: &str) -> Result<Vec<Changelist>> {
    Ok(scan(xml, prefix)?.lists)
}

fn scan(xml: &str, prefix: &str) -> Result<Parsed> {
    let mut parsed: Parsed = Parsed::default();
    // the file can be megabytes, only this component matters
    let marker: &str = "<component name=\"ChangeListManager\"";
    let Some(base) = xml.find(marker) else { return Ok(parsed) };
    let mut reader: quick_xml::Reader<&[u8]> = quick_xml::Reader::from_str(&xml[base..]);
    let mut depth: usize = 0;
    loop {
        let start: usize = base + reader.buffer_position() as usize;
        let event: Event<'_> = reader.read_event()?;
        let end: usize = base + reader.buffer_position() as usize;
        match &event {
            Event::Start(element) | Event::Empty(element) => {
                let is_empty: bool = matches!(event, Event::Empty(_));
                match (depth, element.name().as_ref()) {
                    (0, "component") => {
                        debug_assert!(attribute(element, "name").is_some_and(|name| name == COMPONENT));
                        if is_empty { break; }
                        parsed.component_start = Some(end);
                    }
                    (1, "list") => {
                        parsed.lists.push(Changelist {
                            id: attribute(element, "id").unwrap_or_default(),
                            name: attribute(element, "name").unwrap_or_default(),
                            comment: attribute(element, "comment").unwrap_or_default(),
                            is_active: attribute(element, "default").is_some_and(|value| value == "true"),
                            changes: Vec::new(),
                        });
                        let span: &mut Range<usize> = parsed.lists_span.get_or_insert(start..end);
                        span.end = end;
                    }
                    (2, "change") => {
                        if let Some(list) = parsed.lists.last_mut() {
                            list.changes.push(ListedChange {
                                before: attribute(element, "beforePath").map(|path| to_repository(&path, prefix)),
                                after: attribute(element, "afterPath").map(|path| to_repository(&path, prefix)),
                            });
                        }
                    }
                    _ => {}
                }
                if !is_empty {
                    depth += 1;
                }
            }
            Event::End(element) => {
                depth = depth.saturating_sub(1);
                if depth == 1 && element.name().as_ref() == "list" {
                    if let Some(span) = parsed.lists_span.as_mut() {
                        span.end = end;
                    }
                }
                if depth == 0 { break; }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(parsed)
}

fn attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    let attribute = element.try_get_attribute(name).ok()??;
    let raw: &str = &attribute.value;
    quick_xml::escape::unescape(raw).ok().map(|value| value.into_owned())
}

fn to_repository(path: &str, prefix: &str) -> String {
    match path.strip_prefix(PROJECT_DIR) {
        Some(relative) if prefix.is_empty() => relative.to_owned(),
        Some(relative) => match relative.strip_prefix("../") {
            Some(outside) => outside.to_owned(),
            None => format!("{prefix}/{relative}"),
        },
        None => path.to_owned(),
    }
}

fn to_project(path: &str, prefix: &str) -> String {
    let is_absolute: bool = path.contains(':') || path.starts_with(['/', '$']);
    if is_absolute { return path.to_owned(); }
    if prefix.is_empty() { return format!("{PROJECT_DIR}{path}"); }
    match path.strip_prefix(prefix).and_then(|path| path.strip_prefix('/')) {
        Some(inside) => format!("{PROJECT_DIR}{inside}"),
        None => format!("{PROJECT_DIR}../{path}"),
    }
}

fn escape(value: &str) -> String {
    let mut escaped: String = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\n' => escaped.push_str("&#10;"),
            '\r' => escaped.push_str("&#13;"),
            '\t' => escaped.push_str("&#9;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn render(lists: &[Changelist], prefix: &str) -> String {
    let mut xml: String = String::new();
    for (index, list) in lists.iter().enumerate() {
        if index > 0 {
            xml.push_str("\n    ");
        }
        xml.push_str("<list ");
        if list.is_active {
            xml.push_str("default=\"true\" ");
        }
        let _ = write!(
            xml,
            "id=\"{}\" name=\"{}\" comment=\"{}\"",
            escape(&list.id),
            escape(&list.name),
            escape(&list.comment)
        );
        if list.changes.is_empty() {
            xml.push_str(" />");
            continue;
        }
        xml.push('>');
        for change in &list.changes {
            xml.push_str("\n      <change");
            for (path, name) in [(&change.before, "before"), (&change.after, "after")] {
                if let Some(path) = path {
                    let path: String = escape(&to_project(path, prefix));
                    let _ = write!(xml, " {name}Path=\"{path}\" {name}Dir=\"false\"");
                }
            }
            xml.push_str(" />");
        }
        xml.push_str("\n    </list>");
    }
    xml
}

/// Rewrites the lists and leaves every other byte of the file as it is.
pub fn replace_lists(xml: &str, lists: &[Changelist], prefix: &str) -> Result<String> {
    let rendered: String = render(lists, prefix);
    let parsed: Parsed = scan(xml, prefix)?;
    let updated: String = match (parsed.lists_span, parsed.component_start, xml.rfind("</project>")) {
        (Some(span), _, _) => format!("{}{rendered}{}", &xml[..span.start], &xml[span.end..]),
        (None, Some(start), _) => format!("{}\n    {rendered}{}", &xml[..start], &xml[start..]),
        (None, None, Some(end)) => format!(
            "{}  <component name=\"ChangeListManager\">\n    {rendered}\n  </component>\n{}",
            &xml[..end],
            &xml[end..]
        ),
        (None, None, None) => {
            ensure!(xml.trim().is_empty(), "Unexpected workspace.xml content, changelists were not written");
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<project version=\"4\">\n  \
                 <component name=\"ChangeListManager\">\n    {rendered}\n  </component>\n</project>\n"
            )
        }
    };
    ensure!(parse(&updated, prefix)? == lists, "Changelists would not survive a round trip, file left untouched");
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewriting_unchanged_lists_is_byte_identical() -> Result<()> {
        let xml: &str = include_str!("../../tests/fixtures/workspace.xml");
        assert_eq!(replace_lists(xml, &parse(xml, "")?, "")?, xml);
        Ok(())
    }

    #[test]
    fn paths_are_mapped_between_project_and_repository() {
        for path in ["Unity Game/Assets/a.cs", "README.md"] {
            assert_eq!(to_repository(&to_project(path, "Unity Game"), "Unity Game"), path);
        }
        assert_eq!(to_project("Unity Game/Assets/a.cs", "Unity Game"), "$PROJECT_DIR$/Assets/a.cs");
    }
}
