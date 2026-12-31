//! Tooltips of the actions. The interface keeps the words of Git, and explains them there.

use super::theme::*;
use super::shortcuts::with_keys;
use gpui::{AnyView, App, Div, ParentElement as _, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px};
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::language::{english, later, tr};

const MAKES_COMMIT: &str = later("Every conflict has its answer: makes the commit.");
const REQUESTS: &str = later("Page of the site where branches are read by others, before they join the main one.");
const GOES_BACK: &str = later("Brings your files back as they were before.");

/// Title of the tooltip, and what the action does for somebody who does not know Git.
const DESCRIPTIONS: &[(&str, &str)] = &[
    ("Current branch", later("A branch is a line of work with its own commits. Click to go to another one, or to create one.")),
    ("Pull the current branch", later("Brings here the commits that others sent to the server.")),
    ("Push the current branch", later("Shows what goes to the server before it leaves, for others to get it.")),
    ("Commit", later("Saves the checked changes in the history, under your message. They stay on this computer until you push.")),
    ("Commit and push", later("Saves the checked changes in the history, then shows what goes to the server before it leaves.")),
    ("Fetch every remote", later("Asks the servers for new commits, without touching your files.")),
    ("Stash changes", later("Puts your changes aside, and your files go back to the last commit. Pop the stash to get them back.")),
    ("Amend the last commit", later("Your changes go in the last commit, in place of a new one. Its message can change too.")),
    ("Last messages", later("Takes back a message that you already wrote.")),
    ("Ignore spaces", later("Lines where only the spaces changed lose their color. They are committed all the same.")),
    ("Search in every file (Ctrl+Shift+F)", later("Finds a text in the files of the repository, and opens the one that you click.")),
    ("Clean up and recover", later("Deletes the branches that are merged, or brings back deleted ones and lost commits.")),
    ("New changelist", later("A group of changes, to commit them apart from the others.")),
    ("Patch…", later("A file with changes. Export yours to send them, or import the ones that somebody sent you.")),
    ("New branch", later("Starts another line of work from the current commit.")),
    ("Pull requests", REQUESTS),
    ("Merge requests", REQUESTS),
    ("Manage remotes", later("Servers that the repository gets commits from, and sends them to.")),
    ("Show blame", later("Tells who last changed each line, and in which commit.")),
    ("Rollback", later("Brings files back to the last commit. Your versions go to the recycle bin.")),
    ("Refresh (F5)", later("Reads the files of this computer again. It also runs by itself when they change.")),
    ("Files (Alt+1)", later("Every file of the repository, the folder that Git follows.")),
    ("Changes (Alt+0)", later("What you changed since the last commit, and where the next one is made.")),
    ("History (Alt+9)", later("Every commit of the repository, the latest first.")),
    ("Show hidden files", later("Files that Windows or other programs hide, such as settings whose name starts with a dot.")),
    ("Include ignored files", later("Also looks in what a .gitignore leaves out, such as what is built or downloaded. It can take longer.")),
    ("Open the next file in conflict", later("You and somebody else changed the same lines. Choose what to keep.")),
    ("Finish the merge", later("Every conflict has its answer: makes the commit that joins both sides.")),
    ("Finish the rebase", later("Every conflict has its answer: goes on with the next commits.")),
    ("Go on with the rebase", later("Puts your changes in the commit it stopped at, then goes on with the next ones.")),
    ("Finish the cherry-pick", MAKES_COMMIT),
    ("Finish the revert", MAKES_COMMIT),
    ("Give up the merge", GOES_BACK),
    ("Give up the rebase", GOES_BACK),
    ("Give up the cherry-pick", GOES_BACK),
    ("Give up the revert", GOES_BACK),
];

fn known(title: &str) -> Option<&'static str> {
    DESCRIPTIONS.iter().find(|(known, _)| *known == title || tr(known) == title).map(|(_, description)| tr(description))
}

/// Also finds the titles that have a value, which takes longer.
fn description(title: &str) -> Option<&'static str> {
    known(title).or_else(|| known(&english(title)))
}

/// Whether the tooltip says more than the name of the button. Asked each time the button is drawn.
pub fn is_explained(title: &str) -> bool {
    known(title).is_some()
}

/// Tooltip of a button: its title, and something that changes on its last line.
#[derive(Clone)]
pub struct Hint {
    pub title: SharedString,
    state: Option<String>,
}

impl Hint {
    pub fn with_state(self, state: impl Into<String>) -> Self {
        Self { state: Some(state.into()), ..self }
    }

    pub fn show(&self, window: &mut Window, cx: &mut App) -> AnyView {
        tip_with(self.title.clone(), self.state.clone(), window, cx)
    }
}

impl From<SharedString> for Hint {
    fn from(title: SharedString) -> Self {
        Self { title, state: None }
    }
}

impl From<&'static str> for Hint {
    fn from(title: &'static str) -> Self {
        SharedString::from(title).into()
    }
}

impl From<String> for Hint {
    fn from(title: String) -> Self {
        SharedString::from(title).into()
    }
}

pub fn tip(title: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyView {
    tip_with(title, None, window, cx)
}

/// Same one, with something that changes on its last line.
pub fn tip_with(title: impl Into<SharedString>, state: Option<String>, window: &mut Window, cx: &mut App) -> AnyView {
    let title: SharedString = title.into();
    let description: Option<&'static str> = description(&title);
    let title: SharedString = with_keys(&title, cx).into_owned().into();
    if description.is_none() && state.is_none() { return Tooltip::new(title).build(window, cx); }
    let line = |text: SharedString| -> Div { div().text_color(rgb(TEXT_DIM)).child(text) };
    Tooltip::element(move |_, _| {
        div()
            .flex()
            .flex_col()
            .max_w(px(290.))
            .when(description.is_some(), |tip| tip.py(px(3.)).gap(px(3.)))
            .child(title.clone())
            .children(description.map(|text| line(text.into())))
            .children(state.clone().map(|text| line(text.into())))
    })
    .build(window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_are_explained() {
        assert!(description("Rollback").is_some());
        assert!(description("Collapse all").is_none());
        assert!(DESCRIPTIONS.iter().all(|(title, _)| is_explained(title)));
    }
}
