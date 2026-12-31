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
        Set::Room(_) => IconName::Folder,
        Set::AddRoom => IconName::FolderPlus,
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
            Layer::Rooms { .. } => IconName::Users,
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
