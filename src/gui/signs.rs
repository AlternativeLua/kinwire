//! Which icon stands for what. The same thing has the same icon everywhere.

use super::talk::{Mode, Step};
use crate::ipc::Request;
use crate::net::PeerChange;
use crate::tui::{Act, Choice, Form, Layer, Set};
use gpui_kit::assets::IconName;

pub fn of_step(step: &Step) -> IconName {
    match step.verb.as_str() {
        "Ran" => IconName::Terminal,
        "Read" if step.what.contains("://") => IconName::Globe,
        "Opened" | "Read the page" | "Clicked" | "Typed" | "Pressed" | "Scrolled" | "Looked at the page" | "Waited for"
        | "Ran in the page" | "Read the console" | "Resized the page" | "Used the browser" => IconName::Globe,
        "Read" => IconName::FileText,
        "Edited" => IconName::Pencil,
        "Wrote" => IconName::FilePlus,
        "Searched for" => IconName::Search,
        "Searched the web for" => IconName::Globe,
        "Asked" => IconName::MessageCircleQuestionMark,
        "Asked a helper:" => IconName::Bot,
        "Used the skill" => IconName::Sparkles,
        "Made a plan" => IconName::ListTodo,
        _ => IconName::Wrench,
    }
}

/// By the name of its family, which is a part of every name a model has.
pub fn of_model(name: &str) -> IconName {
    let name = name.to_lowercase();
    let families = [
        ("fable", IconName::BookOpen),
        ("opus", IconName::Gem),
        ("sonnet", IconName::Feather),
        ("haiku", IconName::Leaf),
        ("mini", IconName::Zap),
        ("codex", IconName::Terminal),
        ("gpt", IconName::Sparkles),
        ("grok", IconName::Rocket),
        ("gemini", IconName::Sparkles),
        ("coder", IconName::Terminal),
    ];
    let local = ["llama", "qwen", "gemma", "mistral", "deepseek", "phi"];
    match families.into_iter().find(|(family, _)| name.contains(family)) {
        Some((_, icon)) => icon,
        None if local.iter().any(|family| name.contains(family)) => IconName::Brain,
        None => IconName::Cpu,
    }
}

pub fn of_effort(effort: &str) -> IconName {
    match effort {
        "low" => IconName::Zap,
        "high" | "xhigh" | "max" => IconName::Brain,
        _ => IconName::Gauge,
    }
}

pub fn of_mode(mode: Mode) -> IconName {
    match mode {
        Mode::Supervised => IconName::Hand,
        Mode::Edits => IconName::FilePen,
        Mode::Auto => IconName::WandSparkles,
        Mode::Plan => IconName::ListTodo,
        Mode::Full => IconName::LockOpen,
    }
}

pub fn of_setting(set: &Set) -> IconName {
    match set {
        Set::Device => IconName::Laptop,
        Set::Person => IconName::User,
        Set::Network => IconName::Globe,
        Set::Remote => IconName::Radio,
        Set::Limits => IconName::Gauge,
        Set::AccountSwitch => IconName::Repeat,
        Set::AccountSpares => IconName::Users,
        Set::AccountModels => IconName::SortAscending,
        Set::Room(_) => IconName::Folder,
        Set::AddRoom => IconName::FolderPlus,
        Set::Help => IconName::HandHelping,
        Set::HelpAfter => IconName::Moon,
        Set::Level => IconName::Crown,
        Set::Locks => IconName::Lock,
        Set::LockMinutes => IconName::Timer,
        Set::LockScope => IconName::GitBranch,
        Set::Quiet => IconName::BellOff,
        Set::Receipts => IconName::CheckCheck,
        Set::KeepDays => IconName::CalendarDays,
        Set::Forget => IconName::Trash,
        Set::Coauthor => IconName::GitCommitHorizontal,
        Set::CoauthorHours => IconName::Clock,
        Set::Me => IconName::IdCard,
        Set::Credit(_) => IconName::UserRound,
    }
}

fn of_act(act: &Act) -> Option<IconName> {
    Some(match act {
        Act::Invite { .. } => IconName::Laptop,
        Act::Browse(_) => IconName::ExternalLink,
        Act::RemoveRoom(_) => IconName::Unlink,
        Act::Say { .. } => IconName::Send,
        Act::RunAgain { .. } => IconName::RotateCcw,
        Act::Forget(_) => IconName::Trash,
        Act::Network(_) => IconName::Globe,
        Act::Report { state: "pass", .. } => IconName::Check,
        Act::Report { .. } => IconName::Undo2,
        Act::Call(Request::BreakLock { .. }, _) => IconName::LockOpen,
        Act::Call(Request::Quiet { minutes: Some(_), .. }, _) => IconName::BellOff,
        Act::Call(Request::Quiet { .. }, _) => IconName::Bell,
        Act::Call(Request::RemoveRun { .. }, _) => IconName::Trash,
        Act::Call(Request::ChangePeer { change, .. }, _) => match change {
            PeerChange::Pause => IconName::Pause,
            PeerChange::Resume => IconName::Play,
            PeerChange::Remove => IconName::Unlink,
            _ => return None,
        },
        _ => return None,
    })
}

/// None for what is only one value of several.
pub fn of_choice(choice: &Choice) -> Option<IconName> {
    Some(match choice {
        Choice::Close | Choice::Filter(_) => return None,
        Choice::View(_) => IconName::BookOpen,
        Choice::Write(_) => IconName::PenLine,
        Choice::Do(act) => return of_act(act),
        Choice::Open(layer) => match &**layer {
            Layer::Rooms { .. } | Layer::Spares { .. } => IconName::Users,
            Layer::Ask { form: Form::Join, .. } => IconName::KeyRound,
            Layer::Ask { form: Form::Rename(_), .. } => IconName::Pencil,
            Layer::Ask { form: Form::Failed { .. }, .. } => IconName::X,
            Layer::Ask { .. } => IconName::Plus,
            Layer::Menu { chosen: Some(_), .. } => IconName::SlidersHorizontal,
            // It asks once more, or its values all do the same.
            Layer::Menu { items, .. } => {
                return items.iter().find_map(|(_, choice)| if let Choice::Do(act) = choice { of_act(act) } else { None });
            }
            _ => return None,
        },
    })
}
