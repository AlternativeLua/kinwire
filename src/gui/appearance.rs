//! Everything about how the window looks, in the settings. Each choice shows at once, as the whole window is the sample of it.

use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::settings::{at_end, setting_line};
use super::theme::{self, Choice, Face, Look};
use super::{Shell, parts};
use gpui_kit::{
    AnyElement, Context, IntoElement as _, ParentElement as _, SharedString, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{Sizable as _, switch::Switch},
    div,
};

/// A line with the words it is found by.
type Line = (String, AnyElement);

fn line(id: &'static str, icon: IconName, label: &str, about: &'static str, value: AnyElement) -> Line {
    let row = setting_line(parts::row(SharedString::from(format!("look-{id}")), false), icon, label, about, value);
    (format!("{label} {about} look appearance"), row.test_support().into_any_element())
}

impl Shell {
    pub(super) fn look_switch(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        set: fn(&mut Look, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let press = cx.listener(move |this, on: &bool, _: &mut Window, cx| {
            let mut look = this.look;
            set(&mut look, *on);
            this.set_look(look, cx);
        });
        let id = SharedString::from(format!("set-{id}"));
        Switch::new(id).small().checked(on).accessibility_label(label).on_click(press).into_any_element()
    }

    /// A menu with everything that can be chosen.
    pub(super) fn look_menu<T: Choice>(
        &self,
        id: &'static str,
        now: T,
        set: fn(&mut Look, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        let button = parts::text_button(SharedString::from(format!("set-{id}")), now.name()).dropdown_caret(true);
        let menu = button.dropdown_menu(move |menu, _, _| {
            T::ALL.iter().fold(menu, |menu, one| {
                let (this, one) = (this.clone(), *one);
                menu.item(PopupMenuItem::new(one.name()).checked(one == now).on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        let mut look = this.look;
                        set(&mut look, one);
                        this.set_look(look, cx);
                    });
                }))
            })
        });
        at_end(menu).into_any_element()
    }

    fn face_menu(
        &self,
        id: &'static str,
        now: Face,
        own: &'static str,
        all: Vec<String>,
        set: fn(&mut Look, Face),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let named = move |face: Option<&str>| match face {
            None => format!("{own} (usual)"),
            Some(theme::SYSTEM) => "That of the system".into(),
            Some(name) => name.to_string(),
        };
        let this = cx.weak_entity();
        let button = parts::text_button(SharedString::from(format!("set-{id}")), named(now.0)).dropdown_caret(true);
        let menu = button.dropdown_menu(move |menu, _, _| {
            let all = std::iter::once(None).chain(all.iter().map(|name| Some(name.as_str())));
            all.fold(menu, |menu, one| {
                let (this, face) = (this.clone(), one.map_or(Face(None), Face::named));
                menu.item(PopupMenuItem::new(named(one)).checked(face == now).on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        let mut look = this.look;
                        set(&mut look, face);
                        this.set_look(look, cx);
                    });
                }))
            })
        });
        at_end(menu).into_any_element()
    }

    pub(super) fn appearance_lines(&self, cx: &mut Context<Self>) -> Vec<Line> {
        let look = self.look;
        let head = |text: &'static str| (String::new(), parts::section(text).into_any_element());
        let [text, code] = theme::faces(cx);
        let mut out = vec![
            head("Colours"),
            line("shade", IconName::SunMoon, "Look", "", self.look_menu("light", look.shade, |l, v| l.shade = v, cx)),
            line(
                "accent",
                IconName::Palette,
                "Accent",
                "For the main button and switches that are on. It needs “Colours” below.",
                self.look_menu("accent", look.accent, |l, v| l.accent = v, cx),
            ),
            line(
                "black",
                IconName::Moon,
                "Black background",
                "Only for the dark look.",
                self.look_switch("black", "Black background", look.black, |l, on| l.black = on, cx),
            ),
        ];
        if theme::HAS_GLASS {
            let about = "What is behind the window shows through, blurred. The Mac’s “Reduce transparency” turns it off too.";
            out.push(line(
                "glass",
                IconName::Sparkles,
                "Glass",
                about,
                self.look_switch("glass", "Glass", look.glass, |l, on| l.glass = on, cx),
            ));
        }
        out.extend([
            line(
                "color",
                IconName::Palette,
                "Colours",
                "For code, errors, and the signs that say how something stands.",
                self.look_switch("color", "Colours", look.color, |l, on| l.color = on, cx),
            ),
            line(
                "colored",
                IconName::SquareTerminal,
                "Colours in terminals",
                "Shows what agents draw in a terminal in their own colours. Off, it is grey.",
                self.look_switch("colored", "Colours in terminals", look.colored, |l, on| l.colored = on, cx),
            ),
            head("Text"),
            line(
                "letters",
                IconName::TextQuote,
                "Size of text",
                "",
                self.look_menu("letters", look.letters, |l, v| l.letters = v, cx),
            ),
            line(
                "face",
                IconName::PenLine,
                "Font",
                "",
                self.face_menu("face", look.face, theme::TEXT, text, |l, f| l.face = f, cx),
            ),
            line(
                "code-letters",
                IconName::Terminal,
                "Size of code",
                "Also in the terminal.",
                self.look_menu("code-letters", look.code_letters, |l, v| l.code_letters = v, cx),
            ),
            line(
                "code-face",
                IconName::Terminal,
                "Font for code",
                "Those on this computer whose letters are all equally wide.",
                self.face_menu("code-face", look.code_face, theme::MONO, code, |l, f| l.code_face = f, cx),
            ),
            head("Shape"),
            line(
                "corners",
                IconName::SlidersHorizontal,
                "Corners",
                "",
                self.look_menu("corners", look.corners, |l, v| l.corners = v, cx),
            ),
            line(
                "lines",
                IconName::ListFilter,
                "Lines of lists",
                "",
                self.look_menu("lines", look.lines, |l, v| l.lines = v, cx),
            ),
            line(
                "column",
                IconName::Columns2,
                "Width of conversations",
                "",
                self.look_menu("column", look.column, |l, v| l.column = v, cx),
            ),
            line(
                "motion",
                IconName::Activity,
                "Movement",
                "Whether things glide to their place or are there at once.",
                self.look_menu("motion", look.motion, |l, v| l.motion = v, cx),
            ),
        ]);
        let back = parts::text_button("plain-look", "Back to the usual look").icon(IconName::RotateCcw);
        let back = back.on_click(cx.listener(|this, _, _, cx| this.set_look(this.look.plain(), cx)));
        out.push((
            "back to the usual look reset".into(),
            div().flex().pt_4().ml(gpui_kit::px(-parts::INSET)).child(back).into_any_element(),
        ));
        out
    }

    /// What the window does, beside how it looks.
    pub(super) fn habit_lines(&self, cx: &mut Context<Self>) -> Vec<Line> {
        let look = self.look;
        let held = if cfg!(target_os = "macos") {
            "Off, Enter begins a new line, and Cmd with Enter sends."
        } else {
            "Off, Enter begins a new line, and Ctrl with Enter sends."
        };
        vec![
            line(
                "first",
                IconName::Rocket,
                "Opens with",
                "What you see first when Kinwire starts.",
                self.look_menu("first", look.first, |l, v| l.first = v, cx),
            ),
            line(
                "enter",
                IconName::Send,
                "Enter sends a message",
                held,
                self.look_switch("enter", "Enter sends", look.enter, |l, on| l.enter = on, cx),
            ),
            line(
                "tokens",
                IconName::Gauge,
                "Tokens in sessions",
                "How many each message and the whole session used, and what that costs with an API key.",
                self.look_switch("tokens", "Tokens in sessions", look.tokens, |l, on| l.tokens = on, cx),
            ),
            line(
                "total",
                IconName::ChartColumn,
                "Total usage in the overview",
                "Tokens, costs, time, lines, commits and pull requests, with a calendar. It is counted on this computer and stays here.",
                self.look_switch("total", "Total usage in the overview", look.total, |l, on| l.total = on, cx),
            ),
            line(
                "side-plans",
                IconName::CalendarClock,
                "Automations in the sidebar",
                "Off, they still run, and the search finds them.",
                self.look_switch("side-plans", "Automations in the sidebar", look.side_plans, |l, on| l.side_plans = on, cx),
            ),
            line(
                "side-earlier",
                IconName::Clock,
                "Earlier sessions in the sidebar",
                "A line below each environment. The search finds them as well.",
                self.look_switch(
                    "side-earlier",
                    "Earlier sessions in the sidebar",
                    look.side_earlier,
                    |l, on| l.side_earlier = on,
                    cx,
                ),
            ),
        ]
    }
}
