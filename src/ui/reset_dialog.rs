//! Window with the settings that are not as at first any more, to choose the ones that go back.

use super::branch_care::{frame, show};
use super::layout::{appearance, chosen_layout, update_appearance, update_layout};
use super::shortcuts;
use super::theme::*;
use super::widgets::{button, checkbox, labelled_checkbox};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::language::{counted, english, later, tr};
use mx_git_viewer::logs;
use mx_git_viewer::settings::{
    ActionsPlace, Animations, Appearance, ConflictView, Layout, LogsLife, PullMode, RepositorySwitcher, TitleBarPress,
};
use rustc_hash::FxHashSet;

#[derive(Clone, Copy)]
enum Reset {
    /// The second one is as at first.
    Appearance(fn(&mut Appearance, &Appearance)),
    Layout(fn(&mut Layout, &Layout)),
    Shortcuts,
}

/// Setting that is not as at first.
#[derive(Clone)]
struct Changed {
    name: &'static str,
    /// What it is, and what it goes back to.
    values: Option<[String; 2]>,
    reset: Reset,
}

/// Every setting that is not as at first, in the order of the pages.
fn changed(cx: &App) -> Vec<Changed> {
    let mut changed: Vec<Changed> = changed_choices(&appearance(cx));
    changed.extend(changed_layout(chosen_layout(cx)));
    if shortcuts::are_changed(cx) {
        changed.push(Changed { name: later("Shortcuts"), values: None, reset: Reset::Shortcuts });
    }
    changed
}

fn changed_choices(now: &Appearance) -> Vec<Changed> {
    type Choice = (&'static str, fn(&Appearance) -> String, fn(&mut Appearance, &Appearance));
    let choices: [Choice; 13] = [
        (later("Theme"), |now| now.theme.name().to_owned(), |now, first| now.theme = first.theme),
        (later("Size of the interface"), |now| format!("{} %", now.scale.percent()), |now, first| now.scale = first.scale),
        (
            later("Files in conflict"),
            |now| tr(if now.conflicts == ConflictView::Panes { "Three panes" } else { "Git markers" }).to_owned(),
            |now, first| now.conflicts = first.conflicts,
        ),
        (
            later("Repositories"),
            |now| tr(if now.repository_switcher == RepositorySwitcher::Tabs { "Tabs" } else { "Dropdown" }).to_owned(),
            |now, first| now.repository_switcher = first.repository_switcher,
        ),
        (
            later("Git actions"),
            |now| tr(if now.actions_place == ActionsPlace::Center { "Center" } else { "Right" }).to_owned(),
            |now, first| now.actions_place = first.actions_place,
        ),
        (
            later("Open panels and their sizes"),
            |now| tr(if now.has_own_layouts { "Own to each repository" } else { "Same for every repository" }).to_owned(),
            |now, first| now.has_own_layouts = first.has_own_layouts,
        ),
        (later("Names of copies"), |now| format!("photo{}.png", now.copy_names.suffix(1)), |now, first| now.copy_names = first.copy_names),
        (later("Animations"), |now| yes_or_no(now.animations == Animations::On), |now, first| now.animations = first.animations),
        (
            later("Click on the title bar while a dialog is open"),
            |now| tr(if now.title_bar == TitleBarPress::ClosesDialog { "Close the dialog" } else { "Move the window" }).to_owned(),
            |now, first| now.title_bar = first.title_bar,
        ),
        (
            later("Pull when you have commits too"),
            |now| {
                let name: &str = match now.pull {
                    PullMode::Git => "Like Git",
                    PullMode::Merge => "Merge",
                    PullMode::Rebase => "Rebase",
                };
                tr(name).to_owned()
            },
            |now, first| now.pull = first.pull,
        ),
        (
            later("Keep the logs for"),
            |now| {
                let name: &str = match now.logs {
                    LogsLife::Week => "1 week",
                    LogsLife::Month => "1 month",
                    LogsLife::Quarter => "3 months",
                    LogsLife::Year => "1 year",
                };
                tr(name).to_owned()
            },
            |now, first| now.logs = first.logs,
        ),
        (later("Ignore spaces"), |now| yes_or_no(now.ignores_spaces), |now, first| now.ignores_spaces = first.ignores_spaces),
        (
            later("Ignored files in searches"),
            |now| yes_or_no(now.finds_ignored || now.searches_ignored),
            |now, first| (now.finds_ignored, now.searches_ignored) = (first.finds_ignored, first.searches_ignored),
        ),
    ];
    let first: Appearance = now.reset();
    let changed = choices.into_iter().filter_map(|(name, value, reset)| {
        let values: [String; 2] = [value(now), value(&first)];
        (values[0] != values[1]).then_some(Changed { name, values: Some(values), reset: Reset::Appearance(reset) })
    });
    changed.collect()
}

fn yes_or_no(is_on: bool) -> String {
    tr(if is_on { later("Yes") } else { later("No") }).to_owned()
}

fn changed_layout(now: &Layout) -> impl Iterator<Item = Changed> {
    type Group = (&'static str, fn(&mut Layout, &Layout));
    let groups: [Group; 3] = [
        (later("Place of the panels"), |now, first| {
            now.placement.clone_from(&first.placement);
            now.branch_sections.clone_from(&first.branch_sections);
            now.has_branches = first.has_branches;
        }),
        (later("Size of the panels"), |now, first| {
            (now.left_width, now.right_width, now.bottom_share) = (first.left_width, first.right_width, first.bottom_share);
            (now.branches_width, now.details_width) = (first.branches_width, first.details_width);
            (now.branches_share, now.details_share) = (first.branches_share, first.details_share);
            (now.message_share, now.message_height_share) = (first.message_share, first.message_height_share);
            now.information_share = first.information_share;
        }),
        (later("Hidden files and directories in the lists"), |now, first| {
            now.has_hidden_files = first.has_hidden_files;
            now.has_hidden_files_when_simple = first.has_hidden_files_when_simple;
            (now.is_files_flat, now.is_changes_flat) = (first.is_files_flat, first.is_changes_flat);
            (now.is_details_flat, now.is_picker_flat) = (first.is_details_flat, first.is_picker_flat);
        }),
    ];
    groups.into_iter().filter_map(|(name, reset)| {
        let mut back: Layout = now.clone();
        reset(&mut back, &Layout::default());
        (back != *now).then_some(Changed { name, values: None, reset: Reset::Layout(reset) })
    })
}

pub struct ResetDialog {
    settings: Vec<Changed>,
    chosen: FxHashSet<usize>,
}

impl ResetDialog {
    pub fn open(window: &mut Window, cx: &mut App) {
        let view: Entity<Self> = cx.new(|cx| {
            let settings: Vec<Changed> = changed(cx);
            Self { chosen: (0..settings.len()).collect(), settings }
        });
        show(later("Reset to defaults"), view, window, cx);
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.settings.iter().enumerate().filter(|(index, _)| self.chosen.contains(index));
        let chosen: Vec<Changed> = chosen.map(|(_, setting)| setting.clone()).collect();
        if chosen.is_empty() { return; }
        window.close_dialog(cx);
        for Changed { name, reset, .. } in chosen {
            logs::action(format_args!("Reset “{}”", english(name)));
            match reset {
                Reset::Appearance(reset) => update_appearance(cx, |now| {
                    let first: Appearance = now.reset();
                    reset(now, &first);
                }),
                Reset::Layout(reset) => update_layout(cx, |now| {
                    reset(now, &Layout::default());
                    // two open panels can have the same place now
                    now.shown.clone().into_iter().for_each(|panel| now.set_open(panel, true));
                }),
                Reset::Shortcuts => shortcuts::reset(cx),
            }
        }
    }

    fn render_setting(&self, index: usize, setting: &Changed, cx: &mut Context<Self>) -> AnyElement {
        let values: Option<String> = setting.values.as_ref().map(|[now, first]| format!("{now} → {first}"));
        div()
            .id(("setting", index))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(9.))
            .hover(|style| style.bg(rgb(CONTROL_HOVER)))
            .child(checkbox(("setting-box", index), self.chosen.contains(&index), false))
            .child(div().flex_1().min_w_0().truncate().child(tr(setting.name)))
            .children(values.map(|values| div().flex_none().text_color(rgb(TEXT_DIM)).child(values)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.chosen.remove(&index) {
                    this.chosen.insert(index);
                }
                cx.notify();
            }))
            .into_any_element()
    }
}

impl Render for ResetDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (count, chosen): (usize, usize) = (self.settings.len(), self.chosen.len());
        let notice: Option<SharedString> = (count == 0).then(|| tr("Every setting is already as at first").into());
        let rows: Vec<AnyElement> =
            self.settings.iter().enumerate().map(|(index, setting)| self.render_setting(index, setting, cx)).collect();
        let label: String = match chosen {
            0 => tr("No setting selected").to_owned(),
            _ => counted(chosen, "1 setting selected", "{count} settings selected"),
        };
        let all = labelled_checkbox("all-settings", chosen > 0, chosen == count, div().text_color(rgb(TEXT_DIM)).child(label));
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(div().text_color(rgb(TEXT_DIM)).child(tr("What you changed, and what it goes back to.")))
            .child(frame("changed-settings", notice, rows))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(all.on_click(cx.listener(move |this, _, _, cx| {
                        this.chosen = if chosen == count { FxHashSet::default() } else { (0..count).collect() };
                        cx.notify();
                    })))
                    .child(div().flex_1())
                    .child(button("cancel", tr("Cancel")).outline().on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(
                        button("reset-chosen", tr("Reset"))
                            .primary()
                            .disabled(chosen == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mx_git_viewer::settings::{Interface, Panel, Scale, Theme, Zone};

    /// Settings are often added: each one of them has to be found here.
    #[test]
    fn every_choice_goes_back() {
        assert!(changed_choices(&Appearance::default()).is_empty());
        let now: Appearance = Appearance {
            theme: Theme::Onyx,
            repository_switcher: RepositorySwitcher::Menu,
            actions_place: ActionsPlace::Right,
            has_own_layouts: true,
            interface: Interface::Expert,
            conflicts: ConflictView::Markers,
            animations: Animations::Off,
            title_bar: TitleBarPress::MovesWindow,
            logs: LogsLife::Year,
            copy_names: mx_git_viewer::settings::CopyNames::Dot,
            scale: Scale::default().step(true),
            pull: PullMode::Rebase,
            ignores_spaces: true,
            finds_ignored: true,
            searches_ignored: true,
            language: Appearance::default().language,
        };
        let mut back: Appearance = now;
        for setting in changed_choices(&now) {
            let Reset::Appearance(reset) = setting.reset else { unreachable!() };
            reset(&mut back, &now.reset());
        }
        assert_eq!(back, now.reset());
    }

    #[test]
    fn every_part_of_the_layout_goes_back() {
        let first: Layout = Layout::default();
        assert_eq!(changed_layout(&first).count(), 0);
        let mut now: Layout = Layout { left_width: 200., information_share: 0.5, is_picker_flat: true, has_branches: false, ..first.clone() };
        now.move_panel(Panel::Changes, Zone::RightTop, None);
        assert_eq!(changed_layout(&now).count(), 3);
        for setting in changed_layout(&now.clone()) {
            let Reset::Layout(reset) = setting.reset else { unreachable!() };
            reset(&mut now, &first);
        }
        assert_eq!(now, first);
    }
}
