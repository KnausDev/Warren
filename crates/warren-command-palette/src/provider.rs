//! What Command Palette sees of us first.

use warren_ipc::Snapshot;
use windows::Foundation::{IClosable, IClosable_Impl};
use windows_core::{
    Array, ComObject, Event, HSTRING, IInspectable, IUnknownImpl, Ref, Result, implement,
};

use crate::{
    bindings::{
        ICommand, ICommandItem, ICommandItem_Impl, ICommandProvider, ICommandProvider_Impl,
        ICommandProvider2, ICommandProvider2_Impl, ICommandProvider3, ICommandProvider3_Impl,
        ICommandProvider4, ICommandProvider4_Impl, ICommandSettings, IContextItem, IExtensionHost,
        IFallbackCommandItem, IIconInfo, INotifyItemsChanged, INotifyItemsChanged_Impl,
        INotifyPropChanged, INotifyPropChanged_Impl,
    },
    item::{Action, ActionItem, Place},
    page::{self, ProjectPage},
    parts::{self, Icon, ItemsHandler, PropHandler},
};

const NAME: &str = "Warren Workspaces";

#[implement(
    ICommandProvider4,
    ICommandProvider3,
    ICommandProvider2,
    ICommandProvider,
    INotifyItemsChanged,
    IClosable
)]
pub struct Provider {
    palette: ComObject<ProjectPage>,
    dock: ComObject<ProjectPage>,
    changed: Event<ItemsHandler>,
}

impl Provider {
    pub fn new() -> Self {
        Self {
            palette: ProjectPage::new(Place::Palette),
            dock: ProjectPage::new(Place::Dock),
            changed: Event::new(),
        }
    }

    fn top_level(&self) -> Vec<ICommandItem> {
        vec![Shortcut::item(self.palette.to_interface(), NAME)]
    }

    /// The flyout of the app, every project in one strip, and the same
    /// projects one by one.
    fn bands(&self) -> Vec<ICommandItem> {
        let mut bands = vec![
            ActionItem(Action::ToggleAppHere).into(),
            Shortcut::item(self.dock.to_interface(), "All projects"),
        ];
        bands.extend(self.dock.items().iter().map(|item| item.to_interface()));
        bands
    }

    /// Everything that can be pinned, which Command Palette remembers by id.
    fn find(&self, id: &HSTRING) -> Option<ICommandItem> {
        let mut items = self.top_level();
        items.extend(self.bands());
        items.extend(self.palette.items().iter().map(|item| item.to_interface()));
        items.into_iter().find(|item| {
            let own = item.Command().and_then(|command| command.Id());
            own.is_ok_and(|own| &own == id)
        })
    }
}

impl Provider_Impl {
    pub fn update(&self, snapshot: &Snapshot) {
        self.palette.update(snapshot);
        if self.dock.update(snapshot) {
            // There is a band for every project.
            let sender: IInspectable = self.to_interface();
            parts::raise_items_changed(&self.changed, &sender);
        }
    }
}

impl ICommandProvider_Impl for Provider_Impl {
    fn Id(&self) -> Result<HSTRING> {
        Ok("KnausDev.Warren".into())
    }

    fn DisplayName(&self) -> Result<HSTRING> {
        Ok(NAME.into())
    }

    fn Icon(&self) -> Result<IIconInfo> {
        Ok(Icon::app())
    }

    fn Settings(&self) -> Result<ICommandSettings> {
        parts::none()
    }

    /// Our commands change, so Command Palette must not cache them.
    fn Frozen(&self) -> Result<bool> {
        Ok(false)
    }

    fn TopLevelCommands(&self) -> Result<Array<ICommandItem>> {
        Ok(parts::array(self.top_level()))
    }

    fn FallbackCommands(&self) -> Result<Array<IFallbackCommandItem>> {
        Ok(parts::array(vec![]))
    }

    fn GetCommand(&self, id: &HSTRING) -> Result<ICommand> {
        self.find(id)
            .map_or_else(parts::none, |item| item.Command())
    }

    fn InitializeWithHost(&self, _host: Ref<IExtensionHost>) -> Result<()> {
        Ok(())
    }
}

impl ICommandProvider2_Impl for Provider_Impl {
    fn GetApiExtensionStubs(&self) -> Result<Array<IInspectable>> {
        Ok(parts::array(vec![]))
    }
}

impl ICommandProvider3_Impl for Provider_Impl {
    fn GetDockBands(&self) -> Result<Array<ICommandItem>> {
        Ok(parts::array(self.bands()))
    }
}

impl ICommandProvider4_Impl for Provider_Impl {
    fn GetCommandItem(&self, id: &HSTRING) -> Result<ICommandItem> {
        self.find(id).map_or_else(parts::none, Ok)
    }
}

impl INotifyItemsChanged_Impl for Provider_Impl {
    fn ItemsChanged(&self, handler: Ref<ItemsHandler>) -> Result<i64> {
        self.changed.add(handler.ok()?)
    }

    fn RemoveItemsChanged(&self, token: i64) -> Result<()> {
        self.changed.remove(token);
        Ok(())
    }
}

impl IClosable_Impl for Provider_Impl {
    fn Close(&self) -> Result<()> {
        Ok(())
    }
}

/// Opens a page under our short name. Always looks the same.
#[implement(ICommandItem, INotifyPropChanged)]
struct Shortcut {
    command: ICommand,
    subtitle: &'static str,
}

impl Shortcut {
    fn item(command: ICommand, subtitle: &'static str) -> ICommandItem {
        Self { command, subtitle }.into()
    }
}

impl ICommandItem_Impl for Shortcut_Impl {
    fn Command(&self) -> Result<ICommand> {
        Ok(self.command.clone())
    }

    fn MoreCommands(&self) -> Result<Array<IContextItem>> {
        Ok(parts::array(vec![]))
    }

    fn Icon(&self) -> Result<IIconInfo> {
        Ok(Icon::app())
    }

    fn Title(&self) -> Result<HSTRING> {
        Ok(page::TITLE.into())
    }

    fn Subtitle(&self) -> Result<HSTRING> {
        Ok(self.subtitle.into())
    }
}

impl INotifyPropChanged_Impl for Shortcut_Impl {
    fn PropChanged(&self, _handler: Ref<PropHandler>) -> Result<i64> {
        Ok(0)
    }

    fn RemovePropChanged(&self, _token: i64) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use warren_ipc::{ProjectInfo, Status};
    use windows_core::Interface;

    use super::*;
    use crate::bindings::{IInvokableCommand, IListPage};

    fn project(id: &str, status: Status) -> ProjectInfo {
        ProjectInfo {
            id: id.into(),
            name: id.to_uppercase(),
            initials: "AB".into(),
            color: "#c2410c".into(),
            status,
            words: format!("{status:?}"),
        }
    }

    fn snapshot(projects: Vec<ProjectInfo>) -> Snapshot {
        Snapshot {
            projects,
            busy: None,
        }
    }

    fn titles(items: &Array<ICommandItem>) -> Vec<String> {
        let items = items.iter().flatten();
        items
            .map(|i| i.Title().map(|t| t.to_string()).unwrap_or_default())
            .collect()
    }

    #[test]
    fn command_palette_sees_the_projects() -> Result<()> {
        let provider = ComObject::new(Provider::new());
        let palette: ICommandProvider4 = provider.to_interface();
        provider.update(&snapshot(vec![
            project("my-app", Status::Here),
            project("gaming", Status::Stopped),
        ]));

        let top = palette.TopLevelCommands()?;
        assert_eq!(titles(&top), ["Warren"]);
        let bands = palette.GetDockBands()?;
        assert_eq!(titles(&bands), ["Warren", "Warren", "MY-APP", "GAMING"]);

        let first = top[0].as_ref().map(|item| item.Command());
        let page = first.unwrap_or_else(parts::none)?;
        let rows = page.cast::<IListPage>()?.GetItems()?;
        // Both projects and "Open Warren".
        assert_eq!(rows.len(), 3);
        Ok(())
    }

    #[test]
    fn a_pinned_project_follows_the_app() -> Result<()> {
        let provider = ComObject::new(Provider::new());
        let palette: ICommandProvider4 = provider.to_interface();
        provider.update(&snapshot(vec![project("my-app", Status::Stopped)]));
        let pinned = palette.GetCommandItem(&"warren.dock.my-app".into())?;
        let command = pinned.Command()?;
        assert!(command.cast::<IInvokableCommand>().is_ok());
        assert_eq!(command.Name()?, "Switch to it");

        let (sender, changes) = mpsc::channel();
        let handler = PropHandler::new(move |_, args| {
            let _ = sender.send(args.ok()?.PropertyName()?.to_string());
            Ok(())
        });
        pinned.PropChanged(&handler)?;
        provider.update(&snapshot(vec![
            project("my-app", Status::Here),
            project("new", Status::Stopped),
        ]));
        assert_eq!(
            changes.try_iter().collect::<Vec<_>>(),
            ["Title", "Subtitle", "Icon"]
        );
        assert_eq!(command.Name()?, "You are here");
        assert!(palette.GetCommandItem(&"unknown".into()).is_err());
        Ok(())
    }
}
