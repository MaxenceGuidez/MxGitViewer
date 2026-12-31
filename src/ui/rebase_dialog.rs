use super::model::{Line, RepoModel};
use super::rewriting;
use super::theme::*;
use super::widgets::{TextButton, banner, button, dragged_label, icon, icon_button};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::rewrite::{Action, Plan, Step};
use mx_git_viewer::language::{counted, later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use std::ops::Range;

const SHOWN_ROWS: f32 = 10.;

/// Asks what becomes of each commit, then rebases.
pub struct RebaseDialog {
    model: Entity<RepoModel>,
    line: Line,
    /// Newest first, as in the history.
    steps: Vec<Step>,
    selected: usize,
    /// Message of the selected commit.
    message: Entity<TextareaState>,
    scroll: UniformListScrollHandle,
    _message_changed: Subscription,
}

/// Commit that is dragged, by its row.
struct DraggedStep(usize);

impl RebaseDialog {
    /// `steps` are the commits of `line`, oldest first.
    pub fn open(model: Entity<RepoModel>, line: Line, steps: Vec<Step>, window: &mut Window, cx: &mut App) {
        let branch: String = model.read(cx).snapshot.refs.current_branch().unwrap_or("HEAD").to_owned();
        let title: SharedString = text!("Interactive rebase of {branch}", branch).into();
        let view: Entity<Self> = cx.new(|cx| {
            let message: Entity<TextareaState> = cx.new(|cx| TextareaState::new(window, cx));
            let message_changed: Subscription = cx.subscribe(&message, |this: &mut Self, message, event, cx| {
                if !matches!(event, InputEvent::Change) { return; }
                let text: String = message.read(cx).value().to_string();
                let step: &mut Step = &mut this.steps[this.selected];
                if keeps_message(step.action) {
                    step.message = text;
                    cx.notify();
                }
            });
            let steps: Vec<Step> = steps.into_iter().rev().collect();
            let selected: usize = steps.len() - 1;
            let mut dialog: Self = Self {
                model,
                line,
                steps,
                selected,
                message,
                scroll: UniformListScrollHandle::new(),
                _message_changed: message_changed,
            };
            dialog.select(selected, window, cx);
            dialog
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.clone()))
                .w(px(820.))
                .margin_top(px(60.))
                .bg(rgb(RAISED))
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = index;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        self.show_message(window, cx);
    }

    fn show_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step: &Step = &self.steps[self.selected];
        let (text, placeholder): (String, &'static str) = if keeps_message(step.action) {
            (step.message.clone(), tr("Commit message"))
        } else {
            (String::new(), tr("The message of this commit is not kept"))
        };
        self.message.update(cx, |message, cx| {
            message.set_placeholder(placeholder, window, cx);
            message.set_value(text, window, cx);
        });
        cx.notify();
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let step: &mut Step = &mut self.steps[self.selected];
        logs::action(format_args!("Rebase: {action:?} the commit {}", self.selected));
        step.action = action;
        if action == Action::Pick {
            step.message = step.original.clone();
        }
        self.show_message(window, cx);
    }

    /// Rewording is only picking the commit with another message.
    fn reword(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.steps[self.selected].action = Action::Pick;
        self.show_message(window, cx);
        self.message.update(cx, |message, cx| message.focus(window, cx));
    }

    fn move_step(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if to >= self.steps.len() { return; }
        logs::action(format_args!("Rebase: move the commit {from} to {to}"));
        let step: Step = self.steps.remove(from);
        self.steps.insert(to, step);
        self.select(to, window, cx);
    }

    fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = |step: &Step| self.line.commits.iter().rev().position(|id| *id == step.id);
        self.steps.sort_by_cached_key(place);
        for step in &mut self.steps {
            step.action = Action::Pick;
            step.message = step.original.clone();
        }
        self.show_message(window, cx);
    }

    fn plan(&self) -> Plan {
        Plan {
            head: self.line.head(),
            line: self.line.commits.clone(),
            steps: self.steps.iter().rev().cloned().collect(),
            includes_pushed: false,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let steps: Vec<Step> = self.plan().steps;
        let (model, line): (Entity<RepoModel>, Line) = (self.model.clone(), self.line.clone());
        window.close_dialog(cx);
        rewriting::run(&model, later("Rebasing…"), &line, steps, window, cx);
    }

    fn render_row(&self, index: usize, step: &Step, cx: &mut Context<Self>) -> AnyElement {
        let is_selected: bool = index == self.selected;
        let is_dropped: bool = step.action == Action::Drop;
        let (word, color): (&str, Color) = match step.action {
            Action::Pick if step.is_reworded() => (tr("Reword"), LINK),
            Action::Pick => (tr("Pick"), TEXT_DIM),
            // the word of Git, which the other languages keep
            Action::Edit => ("Edit", LINK),
            Action::Squash => (tr("Squash"), YELLOW),
            Action::Fixup => (tr("Fixup"), YELLOW),
            Action::Drop => (tr("Drop"), RED),
        };
        let message: &str = if keeps_message(step.action) { &step.message } else { &step.original };
        let subject: String = message.trim_start().lines().next().unwrap_or_default().to_owned();
        let dragged: String = subject.clone();
        div()
            .id(index)
            .flex()
            .items_center()
            .h(ROW_HEIGHT)
            .w_full()
            .px(px(8.))
            .gap(px(8.))
            .rounded(px(5.))
            .when(is_selected, |row| row.bg(rgb(SELECTION)))
            .when(!is_selected, |row| row.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .child(icon("grip-vertical", px(14.), rgb(TEXT_FAINT)))
            .child(div().flex_none().w(px(52.)).text_color(rgb(color)).child(word.to_owned()))
            .child(
                div()
                    .flex_none()
                    .font_family(MONO_FONT)
                    .text_size(SMALL_FONT_SIZE)
                    .text_color(rgb(TEXT_FAINT))
                    .child(step.id.to_hex_with_len(8).to_string()),
            )
            // it goes in the commit under it
            .when(step.action.joins(), |row| row.child(icon("corner-left-down", px(14.), rgb(YELLOW))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(is_dropped, |subject| subject.line_through().text_color(rgb(TEXT_FAINT)))
                    .child(subject),
            )
            .when(self.line.is_pushed(&step.id), |row| {
                row.child(
                    div()
                        .id("pushed")
                        .child(icon("cloud", px(14.), rgb(EXPERT)))
                        .tooltip(|window, cx| Tooltip::new(tr("Already pushed")).build(window, cx)),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| this.select(index, window, cx)))
            .on_drag(DraggedStep(index), move |_, _, _, cx| cx.new(|_| dragged_label(dragged.clone())))
            .drag_over::<DraggedStep>(move |style, dragged, _, _| {
                // on the side where it lands
                let style = style.border_color(rgb(ACCENT));
                if dragged.0 < index { style.border_b_2() } else { style.border_t_2() }
            })
            .on_drop(cx.listener(move |this, dragged: &DraggedStep, window, cx| {
                this.move_step(dragged.0, index, window, cx);
            }))
            .into_any_element()
    }

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range.filter_map(|index| Some(self.render_row(index, self.steps.get(index)?, cx))).collect()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let step: &Step = &self.steps[self.selected];
        let is_last: bool = self.selected + 1 == self.steps.len();
        let is_reworded: bool = step.action == Action::Pick && step.is_reworded();
        let action = |id: &'static str, label: &'static str, tooltip: &'static str, action: Action, cx: &mut Context<Self>| {
            let is_refused: bool = action.joins() && is_last;
            let button: TextButton = button(id, label)
                .tooltip(if is_refused { tr("There is no commit under this one to join") } else { tooltip })
                .disabled(is_refused)
                .on_click(cx.listener(move |this, _, window, cx| this.act(action, window, cx)));
            if step.action == action && !is_reworded { button.primary() } else { button.outline() }
        };
        let reword: TextButton = button("reword", tr("Reword"))
            .tooltip(tr("Keep the commit, with the message that you write below"))
            .on_click(cx.listener(|this, _, window, cx| this.reword(window, cx)));
        let (selected, count): (usize, usize) = (self.selected, self.steps.len());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(action("pick", tr("Pick"), tr("Keep the commit as it is"), Action::Pick, cx))
            .child(if is_reworded { reword.primary() } else { reword.outline() })
            .child(action("edit", "Edit", tr("Stop after this commit, to change its files"), Action::Edit, cx))
            .child(action("squash", tr("Squash"), tr("Join the commit under it, with both messages"), Action::Squash, cx))
            .child(action("fixup", tr("Fixup"), tr("Join the commit under it, without this message"), Action::Fixup, cx))
            .child(action("drop", tr("Drop"), tr("Take the commit away, with what it changed"), Action::Drop, cx))
            .child(div().flex_1())
            .child(icon_button("up", "arrow-up", tr("Move up"), selected > 0).when(selected > 0, |button| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    this.move_step(selected, selected - 1, window, cx);
                }))
            }))
            .child(icon_button("down", "arrow-down", tr("Move down"), selected + 1 < count).on_click(cx.listener(
                move |this, _, window, cx| this.move_step(selected, selected + 1, window, cx),
            )))
            .child(
                icon_button("start-over", "rotate-ccw", tr("Start over"), true)
                    .on_click(cx.listener(|this, _, window, cx| this.start_over(window, cx))),
            )
    }

    fn render_footer(&self, plan: &Plan, cx: &mut Context<Self>) -> Div {
        let problem: Option<&'static str> = plan.problem();
        let left: usize = plan.steps.iter().filter(|step| step.action.stays()).count();
        let is_unchanged: bool = plan.untouched() == plan.steps.len();
        // git cannot leave a branch without any commit
        let is_empty: bool = left == 0 && self.line.parent.is_none();
        let commits = |count: usize| counted(count, "1 commit", "{count} commits");
        let (summary, color): (String, Color) = match problem {
            Some(problem) => (problem.to_owned(), RED),
            None if is_empty => (tr("A branch needs one commit at least").to_owned(), RED),
            None if is_unchanged => (tr("Nothing changes yet").to_owned(), TEXT_DIM),
            None if left == plan.steps.len() => (commits(left), TEXT_DIM),
            None => (text!("{value} become {left}", value = commits(plan.steps.len()), left), TEXT_DIM),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().truncate().text_color(rgb(color)).child(summary))
            .child(button("cancel", tr("Cancel")).outline().on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                button("rebase", tr("Rebase"))
                    .primary()
                    .disabled(problem.is_some() || is_unchanged || is_empty)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            )
    }
}

fn keeps_message(action: Action) -> bool {
    action.stays() || action == Action::Squash
}

impl Render for RebaseDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let plan: Plan = self.plan();
        let changed: &[_] = &plan.line[plan.untouched()..];
        let pushed: usize = changed.iter().filter(|id| self.line.is_pushed(id)).count();
        let count: usize = self.steps.len();
        let is_kept: bool = keeps_message(self.steps[self.selected].action);
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(10.))
            .occlude()
            .child(
                div()
                    .text_color(rgb(TEXT_DIM))
                    .child(tr("The newest commit is at the top. Drag the rows to put them in another order.")),
            )
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .relative()
                    .h(ROW_HEIGHT * SHOWN_ROWS.min(count as f32).max(4.) + px(10.))
                    .p(px(4.))
                    .rounded(CONTROL_RADIUS)
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .bg(rgb(ISLAND))
                    .child(
                        uniform_list("rebase-rows", count, cx.processor(Self::render_rows))
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .child(Textarea::new(&self.message).h(px(120.)).text_size(FONT_SIZE).disabled(!is_kept))
            .when(pushed > 0, |body| {
                let text: String = match pushed {
                    1 => tr("One of the commits that change is already pushed. A force push has to follow.").to_owned(),
                    _ => text!("{pushed} of the commits that change are already pushed. A force push has to follow.", pushed),
                };
                body.child(banner("cloud", text, EXPERT, EXPERT_TINT).rounded(CONTROL_RADIUS))
            })
            .child(self.render_footer(&plan, cx))
    }
}
