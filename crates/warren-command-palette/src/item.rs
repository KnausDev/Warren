//! Rows of the palette, buttons of the Dock, and the commands behind them.
//!
//! A row and its command must be two objects. Across processes, Windows only
//! offers the interfaces that it can reach from the first one in `implement`,
//! and there is no way from a row to [`IInvokableCommand`].

use std::sync::{PoisonError, RwLock};

use warren_ipc::{Command, ProjectInfo, Status};
use windows_core::{
    Array, ComObject, Event, HSTRING, IInspectable, IUnknownImpl, Ref, Result, implement,
};

use crate::{
    app,
    bindings::{
        ICommand, ICommand_Impl, ICommandContextItem, ICommandContextItem_Impl, ICommandItem,
        ICommandItem_Impl, ICommandResult, IContextItem, IContextItem_Impl, IDetails, IIconInfo,
        IInvokableCommand, IInvokableCommand_Impl, IListItem, IListItem_Impl, INotifyPropChanged,
        INotifyPropChanged_Impl, ITag, KeyChord,
    },
    parts::{self, Icon, Outcome, PropHandler},
};

/// The Dock has room for a few words only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Palette,
    Dock,
}

/// Switches to a project.
#[implement(IInvokableCommand, ICommand, INotifyPropChanged)]
struct Switch {
    place: Place,
    project: RwLock<ProjectInfo>,
    changed: Event<PropHandler>,
}

impl Switch {
    fn project(&self) -> ProjectInfo {
        self.project
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl ICommand_Impl for Switch_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(match self.project().status {
            Status::Here => "You are here",
            Status::Running | Status::NeedsAttention => "Go there",
            Status::Stopped => "Switch to it",
        }
        .into())
    }

    fn Id(&self) -> Result<HSTRING> {
        let place = match self.place {
            Place::Palette => "palette",
            Place::Dock => "dock",
        };
        Ok(format!("warren.{place}.{}", self.project().id).into())
    }

    fn Icon(&self) -> Result<IIconInfo> {
        Ok(Icon::status(self.project().status))
    }
}

impl IInvokableCommand_Impl for Switch_Impl {
    fn Invoke(&self, _sender: Ref<IInspectable>) -> Result<ICommandResult> {
        let project = self.project().id;
        // Switching desktops takes the focus anyway.
        Ok(run(Command::Switch { project }, Outcome::dismiss()))
    }
}

impl INotifyPropChanged_Impl for Switch_Impl {
    fn PropChanged(&self, handler: Ref<PropHandler>) -> Result<i64> {
        self.changed.add(handler.ok()?)
    }

    fn RemovePropChanged(&self, token: i64) -> Result<()> {
        self.changed.remove(token);
        Ok(())
    }
}

/// A project.
#[implement(IListItem, ICommandItem, INotifyPropChanged)]
pub struct ProjectItem {
    switch: ComObject<Switch>,
    changed: Event<PropHandler>,
}

impl ProjectItem {
    pub fn new(place: Place, project: ProjectInfo) -> ComObject<Self> {
        ComObject::new(Self {
            switch: ComObject::new(Switch {
                place,
                project: RwLock::new(project),
                changed: Event::new(),
            }),
            changed: Event::new(),
        })
    }

    pub fn project(&self) -> ProjectInfo {
        self.switch.project()
    }
}

impl ProjectItem_Impl {
    pub fn update(&self, project: &ProjectInfo) {
        if &self.project() == project {
            return;
        }
        let state = &self.switch.project;
        // The lock is free again before the handlers read the new state.
        *state.write().unwrap_or_else(PoisonError::into_inner) = project.clone();
        let switch: IInspectable = self.switch.to_interface();
        parts::raise_changed(&self.switch.changed, &switch, &["Name", "Icon"]);
        let row: IInspectable = self.to_interface();
        parts::raise_changed(&self.changed, &row, &["Title", "Subtitle", "Icon"]);
    }
}

impl ICommandItem_Impl for ProjectItem_Impl {
    fn Command(&self) -> Result<ICommand> {
        Ok(self.switch.to_interface())
    }

    fn MoreCommands(&self) -> Result<Array<IContextItem>> {
        let project = self.project();
        let mut items: Vec<IContextItem> = Vec::new();
        if project.status.is_open() {
            items.push(MenuItem(Action::Stop(project.id)).into());
        }
        items.push(MenuItem(Action::OpenApp).into());
        Ok(parts::array(items))
    }

    fn Icon(&self) -> Result<IIconInfo> {
        ICommand_Impl::Icon(&*self.switch)
    }

    fn Title(&self) -> Result<HSTRING> {
        Ok(self.project().name.into())
    }

    fn Subtitle(&self) -> Result<HSTRING> {
        let project = self.project();
        Ok(match (self.switch.place, project.status) {
            // There the icon says as much.
            (Place::Dock, Status::Stopped | Status::Running) => HSTRING::new(),
            _ => project.words.into(),
        })
    }
}

impl IListItem_Impl for ProjectItem_Impl {
    fn Tags(&self) -> Result<Array<ITag>> {
        Ok(parts::array(vec![]))
    }

    fn Details(&self) -> Result<IDetails> {
        parts::none()
    }

    fn Section(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }

    fn TextToSuggest(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
}

impl INotifyPropChanged_Impl for ProjectItem_Impl {
    fn PropChanged(&self, handler: Ref<PropHandler>) -> Result<i64> {
        self.changed.add(handler.ok()?)
    }

    fn RemovePropChanged(&self, token: i64) -> Result<()> {
        self.changed.remove(token);
        Ok(())
    }
}

/// Something that always looks the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    OpenApp,
    /// Open the flyout where the mouse is, which is at the button in the Dock.
    ToggleAppHere,
    Stop(String),
}

impl Action {
    fn name(&self) -> HSTRING {
        match self {
            Self::OpenApp => "Open Warren",
            Self::ToggleAppHere => "Warren",
            Self::Stop(_) => "Stop project",
        }
        .into()
    }

    fn icon(&self) -> IIconInfo {
        match self {
            Self::OpenApp | Self::ToggleAppHere => Icon::app(),
            // Stop
            Self::Stop(_) => Icon::symbol("\u{E71A}"),
        }
    }
}

#[implement(IInvokableCommand, ICommand, INotifyPropChanged)]
struct ActionCommand(Action);

impl ICommand_Impl for ActionCommand_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.0.name())
    }

    fn Id(&self) -> Result<HSTRING> {
        Ok(match &self.0 {
            // One command that behaves differently once it is in the Dock.
            Action::OpenApp | Action::ToggleAppHere => "warren.open".to_owned(),
            Action::Stop(project) => format!("warren.stop.{project}"),
        }
        .into())
    }

    fn Icon(&self) -> Result<IIconInfo> {
        Ok(self.0.icon())
    }
}

impl IInvokableCommand_Impl for ActionCommand_Impl {
    fn Invoke(&self, _sender: Ref<IInspectable>) -> Result<ICommandResult> {
        Ok(match &self.0 {
            Action::OpenApp => run(Command::Show, Outcome::dismiss()),
            // Dismissing would give the focus to another window, which closes ours.
            Action::ToggleAppHere => run(Command::ToggleAtPointer, Outcome::stay()),
            Action::Stop(project) => run(
                Command::Stop {
                    project: project.clone(),
                },
                Outcome::stay(),
            ),
        })
    }
}

/// An action as a row.
#[implement(IListItem, ICommandItem, INotifyPropChanged)]
pub struct ActionItem(pub Action);

impl IListItem_Impl for ActionItem_Impl {
    fn Tags(&self) -> Result<Array<ITag>> {
        Ok(parts::array(vec![]))
    }

    fn Details(&self) -> Result<IDetails> {
        parts::none()
    }

    fn Section(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }

    fn TextToSuggest(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
}

/// An action in the menu of a project.
#[implement(ICommandContextItem, IContextItem, ICommandItem, INotifyPropChanged)]
struct MenuItem(Action);

impl IContextItem_Impl for MenuItem_Impl {}

impl ICommandContextItem_Impl for MenuItem_Impl {
    fn IsCritical(&self) -> Result<bool> {
        Ok(matches!(self.0, Action::Stop(_)))
    }

    fn RequestedShortcut(&self) -> Result<KeyChord> {
        Ok(KeyChord::default())
    }
}

macro_rules! show_action {
    ($($item:ident),*) => {$(
        impl ICommandItem_Impl for $item {
            fn Command(&self) -> Result<ICommand> {
                Ok(ActionCommand(self.0.clone()).into())
            }

            fn MoreCommands(&self) -> Result<Array<IContextItem>> {
                Ok(parts::array(vec![]))
            }

            fn Icon(&self) -> Result<IIconInfo> {
                Ok(self.0.icon())
            }

            fn Title(&self) -> Result<HSTRING> {
                Ok(self.0.name())
            }

            fn Subtitle(&self) -> Result<HSTRING> {
                Ok(HSTRING::new())
            }
        }
    )*};
}

show_action!(ActionItem_Impl, MenuItem_Impl);

macro_rules! never_changes {
    ($($item:ident),*) => {$(
        impl INotifyPropChanged_Impl for $item {
            fn PropChanged(&self, _handler: Ref<PropHandler>) -> Result<i64> {
                Ok(0)
            }

            fn RemovePropChanged(&self, _token: i64) -> Result<()> {
                Ok(())
            }
        }
    )*};
}

never_changes!(ActionCommand_Impl, ActionItem_Impl, MenuItem_Impl);

fn run(command: Command, outcome: ICommandResult) -> ICommandResult {
    match app::send(command) {
        Ok(()) => outcome,
        Err(e) => Outcome::message(&format!("{e:#}")),
    }
}
