//! The menu for the model at the right of the place to write: the models of today, then the effort, who provides them, and the
//! older models, each with a list of its own beside it.

use super::chat_view::effort_name;
use super::parts::{self, Tipped as _};
use super::theme::Tone;
use super::{Place, Shell, morph, motion, signs, theme};
use crate::gui::talk::Model;
use crate::providers::{self, Login};
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, assets::IconName,
    component::Selectable as _, deferred, div, prelude::FluentBuilder as _, px,
};

const WIDE: f32 = 250.0;
/// More than these only under “More models”, where the agent does not say itself which are old.
const MAIN: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Effort,
    Window,
    Provider,
    More,
}

pub struct Picker {
    /// On which side of the window it is open.
    left: bool,
    side: Option<Side>,
    /// The row the keys are on, and whether that is one beside it.
    at: usize,
    within: bool,
}

/// What a row does.
#[derive(Clone)]
enum Does {
    Model(String),
    Effort(String),
    Window(Option<u64>),
    Provider(Option<Login>),
    Open(Side),
    /// The settings, where the others can be set up.
    Agents,
    Nothing,
}

struct Row {
    id: String,
    label: String,
    icon: Option<IconName>,
    sign: &'static str,
    tag: bool,
    right: String,
    chosen: bool,
    does: Does,
}

fn row(id: impl Into<String>, label: impl Into<String>, does: Does) -> Row {
    let (right, sign) = (String::new(), "");
    Row { id: id.into(), label: label.into(), icon: None, sign, tag: false, right, chosen: false, does }
}

/// The name without what says that it is the usual one, as a sign does that here.
fn bare(name: &str) -> &str {
    name.trim_end_matches(" (usual)")
}

/// The models of today and the older ones. The usual one is also listed under its own name, and once is enough.
fn split<'a>(models: &'a [Model], chosen: &str) -> (Vec<&'a Model>, Vec<&'a Model>) {
    let usual = models.iter().find(|m| m.id.is_empty());
    let twice = |m: &&Model| {
        !m.id.is_empty() && m.id != chosen && !m.old && usual.is_some_and(|u| !u.real.is_empty() && u.real == m.real)
    };
    let (mut now, mut more): (Vec<_>, Vec<_>) = models.iter().filter(|m| !twice(m)).partition(|m| !m.old);
    if now.len() > MAIN && more.is_empty() {
        more = now.split_off(MAIN);
    }
    (now, more)
}

impl Shell {
    fn picked_login(&self) -> Option<Login> {
        self.open_talk().map_or_else(|| Some(self.draft_login()), |t| providers::parse(&t.thread.login).ok())
    }

    fn picked_models(&self) -> Vec<Model> {
        let login = self.picked_login().filter(|l| !l.provider.is_local());
        login.and_then(|l| self.chats.models.get(&l.key()).cloned()).unwrap_or_default()
    }

    /// The rows of the menu, and where a line stands between them.
    fn rows_of(&self, side: Option<Side>) -> (Vec<Row>, Vec<usize>) {
        let options = self.open_talk().map_or(&self.chats.draft.options, |t| &t.thread.options);
        let (models, login) = (self.picked_models(), self.picked_login());
        let (now, more) = split(&models, &options.model);
        let model_row = |m: &Model| {
            let name = bare(&m.name).to_string();
            let icon = Some(signs::of_model(&format!("{name} {}", m.id)));
            let id = if m.id.is_empty() { "default" } else { &m.id };
            let (tag, chosen) = (m.id.is_empty(), m.id == options.model);
            Row { icon, tag, chosen, ..row(format!("model-{id}"), name, Does::Model(m.id.clone())) }
        };
        match side {
            None => {
                let mut rows: Vec<Row> = now.into_iter().map(model_row).collect();
                if rows.is_empty() {
                    let waits = login.as_ref().is_some_and(super::start::tells_models);
                    let label = match &login {
                        _ if waits => "Asking which models there are…".to_string(),
                        Some(l) if l.provider.is_local() => l.account.clone(),
                        _ => "Its usual model".into(),
                    };
                    rows.push(Row { chosen: !waits, ..row("no-model", label, Does::Nothing) });
                }
                for (n, row) in
                    rows.iter_mut().enumerate().filter(|(n, r)| *n < 9 && !r.chosen && !matches!(r.does, Does::Nothing))
                {
                    row.right = (n + 1).to_string();
                }
                let mut lines = vec![rows.len()];
                let model = models.iter().find(|m| m.id == options.model);
                if model.is_some_and(|m| !m.efforts.is_empty()) {
                    let effort = Row { right: effort_name(&options.effort), ..row("effort", "Effort", Does::Open(Side::Effort)) };
                    rows.push(Row { icon: Some(signs::of_effort(&options.effort)), ..effort });
                }
                if login.as_ref().is_some_and(|l| !super::context::sizes(l).is_empty()) {
                    let right = super::context::size_name(options.window);
                    let window = row("window", "Context", Does::Open(Side::Window));
                    rows.push(Row { icon: Some(IconName::Layers), right, ..window });
                }
                let name = login.as_ref().map_or_else(String::new, Login::name);
                // Only its account knows a conversation, so that stays the same once it has begun.
                let does = if self.place == Place::New { Does::Open(Side::Provider) } else { Does::Nothing };
                let sign = login.as_ref().map_or("", |l| l.provider.icon);
                rows.push(Row { right: name, sign, ..row("provider", "Provider", does) });
                if !more.is_empty() {
                    lines.push(rows.len());
                    rows.push(Row { icon: Some(IconName::Clock), ..row("more-models", "More models", Does::Open(Side::More)) });
                }
                (rows, lines)
            }
            Some(Side::More) => (more.into_iter().map(model_row).collect(), Vec::new()),
            Some(Side::Effort) => {
                let efforts = models.iter().find(|m| m.id == options.model).map(|m| m.efforts.clone()).unwrap_or_default();
                let all = std::iter::once(String::new()).chain(efforts);
                let rows = all.map(|e| Row {
                    icon: Some(signs::of_effort(&e)),
                    chosen: e == options.effort,
                    ..row(format!("effort-{}", if e.is_empty() { "usual" } else { &e }), effort_name(&e), Does::Effort(e.clone()))
                });
                (rows.collect(), Vec::new())
            }
            Some(Side::Window) => {
                let sizes = login.as_ref().map(super::context::sizes).unwrap_or_default();
                let all = std::iter::once(None).chain(sizes.iter().copied().map(Some));
                let rows = all.map(|size| Row {
                    chosen: size == options.window,
                    icon: Some(IconName::Layers),
                    ..row(
                        size.map_or("window-usual".into(), |s| format!("window-{}", s / 1000)),
                        super::context::size_name(size),
                        Does::Window(size),
                    )
                });
                (rows.collect(), Vec::new())
            }
            Some(Side::Provider) => {
                let (own, with) = (self.login_of(self.chats.draft.folder.as_deref()), &self.chats.draft.login);
                let usual = Row {
                    sign: own.provider.icon,
                    tag: true,
                    chosen: with.is_none(),
                    ..row("provider-usual", own.name(), Does::Provider(None))
                };
                let others = self.chats.logins.iter().flatten().filter(|l| l.key() != own.key()).map(|l| Row {
                    sign: l.provider.icon,
                    chosen: with.as_ref() == Some(l),
                    ..row(format!("provider-{}", l.key()), l.name(), Does::Provider(Some(l.clone())))
                });
                let mut rows: Vec<Row> = std::iter::once(usual).chain(others).collect();
                if self.chats.logins.is_none() {
                    rows.push(row("no-provider", "Looking for others…", Does::Nothing));
                }
                let more = Row { icon: Some(IconName::Plus), ..row("more-agents", "Set up another…", Does::Agents) };
                let lines = if rows.len() > 1 { vec![1, rows.len()] } else { vec![1] };
                rows.push(more);
                (rows, lines)
            }
        }
    }

    pub(super) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let was = self.chats.picker.take().is_some();
        if was {
            self.focus_back(window, cx);
            cx.notify();
        }
        was
    }

    pub(super) fn open_picker(&mut self, at: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        // The press that closed it was on the button as well.
        if self.chats.picked.take().is_some_and(|pressed| Some(pressed) == at) {
            return;
        }
        let at = self.rows_of(None).0.iter().position(|r| r.chosen).unwrap_or(0);
        (self.chats.suggest, self.chats.mind) = (None, None);
        self.chats.picker = Some(Picker { left: self.left, side: None, at, within: false });
        self.ask_models(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn take_row(&mut self, does: Does, window: &mut Window, cx: &mut Context<Self>) {
        match does {
            Does::Nothing => return,
            Does::Agents => {
                self.chats.picker = None;
                return self.open_settings_at(super::settings::AGENTS, window, cx);
            }
            Does::Open(side) => {
                if let Some(picker) = &mut self.chats.picker {
                    (picker.side, picker.within, picker.at) = (Some(side), true, 0);
                }
                let at = self.rows_of(Some(side)).0.iter().position(|r| r.chosen);
                if let (Some(picker), Some(at)) = (&mut self.chats.picker, at) {
                    picker.at = at;
                }
                return cx.notify();
            }
            Does::Model(id) => {
                let efforts = self.picked_models().into_iter().find(|m| m.id == id).map(|m| m.efforts).unwrap_or_default();
                let change = |o: &mut super::talk::Options| {
                    if !efforts.contains(&o.effort) {
                        o.effort.clear();
                    }
                    o.model = id;
                };
                self.choose_options(change, cx);
            }
            Does::Window(size) => self.choose_options(|o| o.window = size, cx),
            Does::Effort(effort) => self.choose_options(|o| o.effort = effort, cx),
            Does::Provider(login) => {
                // Another agent has other models.
                if self.draft_login().key() != login.as_ref().map(Login::key).unwrap_or_default() {
                    let options = &mut self.chats.draft.options;
                    (options.model, options.effort, options.window) = Default::default();
                }
                self.chats.draft.login = login;
                self.ask_models(cx);
                // There is more to choose now than before.
                if let Some(picker) = &mut self.chats.picker {
                    (picker.side, picker.within, picker.at) = (None, false, 0);
                }
                return cx.notify();
            }
        }
        self.close_picker(window, cx);
    }

    /// Keys while it is open. Returns whether it is.
    pub(super) fn picker_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &self.chats.picker else { return false };
        let (at, within) = (picker.at, picker.within);
        let rows = self.rows_of(picker.side.filter(|_| within)).0;
        let step = |by: isize| {
            let all = rows.len().max(1) as isize;
            let places = (1..=all).map(|n| (at as isize + by * n).rem_euclid(all) as usize);
            places.into_iter().find(|n| rows.get(*n).is_some_and(|r| !matches!(r.does, Does::Nothing))).unwrap_or(at)
        };
        let to = match key {
            "down" | "j" => step(1),
            "up" | "k" => step(-1),
            "left" if within => {
                if let Some(picker) = &mut self.chats.picker {
                    (picker.side, picker.within, picker.at) = (None, false, 0);
                }
                cx.notify();
                return true;
            }
            "enter" | "space" | "right" => {
                let does = rows.get(at).map(|r| r.does.clone());
                if let Some(does) = does.filter(|d| key != "right" || matches!(d, Does::Open(_))) {
                    self.take_row(does, window, cx);
                }
                return true;
            }
            _ => {
                let number = key.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|_| !within);
                let does = number.and_then(|n| rows.get(n)).map(|r| r.does.clone()).filter(|d| matches!(d, Does::Model(_)));
                if let Some(does) = does {
                    self.take_row(does, window, cx);
                }
                return true;
            }
        };
        if let Some(picker) = &mut self.chats.picker {
            picker.at = to;
            if !within {
                picker.side = None;
            }
        }
        cx.notify();
        true
    }

    fn row_line(&self, n: usize, r: Row, beside: bool, picker: &Picker, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = picker.at == n && picker.within == beside;
        let opens = if let Does::Open(side) = &r.does { Some(*side) } else { None };
        let open = !beside && opens.is_some() && picker.side == opens;
        let (does, nothing) = (r.does.clone(), matches!(r.does, Does::Nothing));
        let icon = match r.icon {
            Some(icon) => parts::lead(super::layers::small_icon(icon)),
            None => parts::agent_icon(r.sign),
        };
        let tag = r.tag.then(|| parts::muted("Default").flex_none().text_size(theme::letters(12.0)));
        let right = match r.chosen {
            true => {
                div().child(gpui_kit::component::Icon::new(IconName::Check).size(px(14.0)).text_color(theme::sign(Tone::Works)))
            }
            false => parts::figures(parts::muted(r.right).text_size(theme::letters(13.0))).min_w_0().truncate(),
        };
        let label: SharedString = r.label.into();
        let whole = (label.chars().count() > 26).then(|| label.clone());
        parts::row(SharedString::from(r.id), (on && self.keys) || open)
            .mx_0()
            .min_h(px(30.0))
            .aria_label(label.clone())
            .child(icon)
            .child(div().min_w_0().truncate().child(label))
            .children(tag)
            .child(div().flex_1())
            .child(right)
            .when(opens.is_some(), |row| row.child(super::layers::small_icon(IconName::ChevronRight)))
            .when(nothing, |row| row.text_color(theme::muted()).cursor_default())
            .when_some(whole, |row, whole| row.tipped(whole))
            // The mouse opens what is beside a row by resting on it, and closes it on the others.
            .when(!beside, |row| {
                row.on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(picker) = this.chats.picker.as_mut().filter(|p| p.side != opens) {
                        (picker.side, picker.within, picker.at) = (opens, false, n);
                        this.keys = false;
                        cx.notify();
                    }
                }))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.take_row(does.clone(), window, cx)))
    }

    fn picker_pane(&self, side: Option<Side>, picker: &Picker, cx: &mut Context<Self>) -> Stateful<Div> {
        let (rows, lines) = self.rows_of(side);
        let mut children: Vec<AnyElement> = Vec::new();
        let last = rows.len();
        for (n, r) in rows.into_iter().enumerate() {
            if lines.contains(&n) && n > 0 && n < last {
                children.push(div().flex_none().h(px(1.0)).mx_2().my_1().bg(theme::line()).into_any_element());
            }
            children.push(self.row_line(n, r, side.is_some(), picker, cx).test_support().into_any_element());
        }
        div()
            .id(SharedString::from(format!("picker-{side:?}")))
            .flex()
            .flex_none()
            .flex_col()
            .w(px(WIDE))
            .max_h(px(400.0))
            .overflow_y_scroll()
            .p_1()
            .rounded(theme::corner(12.0))
            .bg(theme::floating())
            .shadow(theme::shadow())
            .children(children)
    }

    /// The button with the model, and its menu above it once it is open.
    pub(super) fn model_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let options = self.open_talk().map_or(&self.chats.draft.options, |t| &t.thread.options);
        let (models, login) = (self.picked_models(), self.picked_login());
        let name = match (models.iter().find(|m| m.id == options.model), &login) {
            (Some(model), _) => bare(&model.name).to_string(),
            (_, Some(l)) if l.provider.is_local() => l.account.clone(),
            (_, Some(l)) if !super::start::tells_models(l) && options.model.is_empty() => l.provider.name.into(),
            _ if options.model.is_empty() => "Usual model".into(),
            _ => options.model.clone(),
        };
        let of = self.chats.composer.as_ref().map_or("", |c| &c.of);
        let sign =
            morph::morph(format!("model-of-{of}"), signs::of_model(&format!("{name} {}", options.model)), 14.0, theme::text());
        let effort = (!options.effort.is_empty()).then(|| parts::muted(effort_name(&options.effort)));
        let picker = self.chats.picker.as_ref().filter(|p| p.left == self.left);
        let open = picker.is_some();
        let caret = parts::turned_chevron("model-caret", open);
        let words = div()
            .flex()
            .items_center()
            .gap(px(parts::SIGN_GAP))
            .child(parts::lead(sign))
            .child(name)
            .children(effort)
            .child(caret);
        let button = gpui_kit::component::button::Button::new("model");
        let button = parts::quiet(button).child(words).selected(open).tooltip("Model, effort, context and provider");
        let button = button
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.open_picker(Some(event.position()), window, cx)));
        let menu = picker.map(|picker| {
            let beside = picker.side.map(|side| {
                let id = SharedString::from(format!("beside-{side:?}"));
                motion::come(div().child(self.picker_pane(Some(side), picker, cx)), id, 0)
            });
            let main = motion::come(div().child(self.picker_pane(None, picker, cx)), "picker-comes", 0);
            let both = div()
                .id("picker")
                .occlude()
                .absolute()
                .right_0()
                .bottom(px(32.0))
                .flex()
                .items_end()
                .gap_1()
                .on_mouse_down_out(cx.listener(|this, event: &gpui_kit::MouseDownEvent, window, cx| {
                    this.close_picker(window, cx);
                    this.chats.picked = Some(event.position);
                }))
                .children(beside)
                .child(main);
            deferred(both).with_priority(2)
        });
        div().relative().flex_none().child(button).children(menu).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_models_stand_apart_and_the_usual_one_only_once() {
        let model = |id: &str, real: &str, old: bool| Model {
            id: id.into(),
            name: id.into(),
            real: real.into(),
            old,
            ..Model::default()
        };
        let all = [model("", "o-5", false), model("opus", "o-5", false), model("haiku", "h-5", false), model("o-4", "o-4", true)];
        let names = |list: Vec<&Model>| list.into_iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        let (now, more) = split(&all, "");
        assert_eq!((names(now), names(more)), (vec![String::new(), "haiku".into()], vec!["o-4".to_string()]));
        // Unless it is the one that was chosen by its name.
        assert_eq!(names(split(&all, "opus").0).len(), 3);
        // An agent that does not say which are old.
        let many: Vec<Model> = (0..8).map(|n| model(&format!("m{n}"), "", false)).collect();
        let (now, more) = split(&many, "");
        assert_eq!((now.len(), more.len()), (5, 3));
        assert_eq!(bare("Opus 5.5 (usual)"), "Opus 5.5");
    }
}
