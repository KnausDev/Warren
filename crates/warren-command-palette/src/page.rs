//! The list of projects: a page in the palette, a strip of buttons in the Dock.

use std::sync::{PoisonError, RwLock};

use warren_ipc::Snapshot;
use windows_core::{
    Array, ComObject, Event, HSTRING, IInspectable, IUnknownImpl, Ref, Result, implement,
};

use crate::{
    bindings::{
        ICommand, ICommand_Impl, ICommandItem, IFilters, IGridProperties, IIconInfo, IListItem,
        IListPage, IListPage_Impl, INotifyItemsChanged, INotifyItemsChanged_Impl,
        INotifyPropChanged, INotifyPropChanged_Impl, IPage, IPage_Impl, OptionalColor,
    },
    item::{Action, ActionItem, Place, ProjectItem},
    parts::{self, Icon, ItemsHandler, PropHandler},
};

pub const TITLE: &str = "Warren";

#[implement(IListPage, IPage, ICommand, INotifyPropChanged, INotifyItemsChanged)]
pub struct ProjectPage {
    place: Place,
    items: RwLock<Vec<ComObject<ProjectItem>>>,
    changed: Event<ItemsHandler>,
}

impl ProjectPage {
    pub fn new(place: Place) -> ComObject<Self> {
        ComObject::new(Self {
            place,
            items: RwLock::default(),
            changed: Event::new(),
        })
    }

    pub fn items(&self) -> Vec<ComObject<ProjectItem>> {
        self.items
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl ProjectPage_Impl {
    /// Returns whether projects were added, removed or moved.
    pub fn update(&self, snapshot: &Snapshot) -> bool {
        let old = self.items();
        // A project that stays keeps its item, because the palette holds on to it.
        let new: Vec<_> = snapshot
            .projects
            .iter()
            .map(|project| {
                let same = old.iter().find(|item| item.project().id == project.id);
                same.cloned()
                    .unwrap_or_else(|| ProjectItem::new(self.place, project.clone()))
            })
            .collect();
        for (item, project) in new.iter().zip(&snapshot.projects) {
            item.update(project);
        }
        let names = |items: &[ComObject<ProjectItem>]| -> Vec<String> {
            items.iter().map(|item| item.project().id).collect()
        };
        if names(&old) == names(&new) {
            return false;
        }
        *self.items.write().unwrap_or_else(PoisonError::into_inner) = new;
        let sender: IInspectable = self.to_interface();
        parts::raise_items_changed(&self.changed, &sender);
        true
    }
}

impl ICommand_Impl for ProjectPage_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(TITLE.into())
    }

    fn Id(&self) -> Result<HSTRING> {
        Ok(match self.place {
            Place::Palette => "warren.palette",
            Place::Dock => "warren.dock",
        }
        .into())
    }

    fn Icon(&self) -> Result<IIconInfo> {
        Ok(Icon::app())
    }
}

impl IPage_Impl for ProjectPage_Impl {
    fn Title(&self) -> Result<HSTRING> {
        self.Name()
    }

    fn IsLoading(&self) -> Result<bool> {
        Ok(false)
    }

    fn AccentColor(&self) -> Result<OptionalColor> {
        Ok(OptionalColor::default())
    }
}

impl IListPage_Impl for ProjectPage_Impl {
    fn SearchText(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }

    fn PlaceholderText(&self) -> Result<HSTRING> {
        Ok("Switch to a project".into())
    }

    fn ShowDetails(&self) -> Result<bool> {
        Ok(false)
    }

    fn Filters(&self) -> Result<IFilters> {
        parts::none()
    }

    fn GridProperties(&self) -> Result<IGridProperties> {
        parts::none()
    }

    fn HasMoreItems(&self) -> Result<bool> {
        Ok(false)
    }

    fn EmptyContent(&self) -> Result<ICommandItem> {
        parts::none()
    }

    fn GetItems(&self) -> Result<Array<IListItem>> {
        let mut items: Vec<IListItem> = self
            .items()
            .iter()
            .map(|item| item.to_interface())
            .collect();
        if self.place == Place::Palette {
            items.push(ActionItem(Action::OpenApp).into());
        }
        Ok(parts::array(items))
    }

    fn LoadMore(&self) -> Result<()> {
        Ok(())
    }
}

impl INotifyItemsChanged_Impl for ProjectPage_Impl {
    fn ItemsChanged(&self, handler: Ref<ItemsHandler>) -> Result<i64> {
        self.changed.add(handler.ok()?)
    }

    fn RemoveItemsChanged(&self, token: i64) -> Result<()> {
        self.changed.remove(token);
        Ok(())
    }
}

/// Only the items change.
impl INotifyPropChanged_Impl for ProjectPage_Impl {
    fn PropChanged(&self, _handler: Ref<PropHandler>) -> Result<i64> {
        Ok(0)
    }

    fn RemovePropChanged(&self, _token: i64) -> Result<()> {
        Ok(())
    }
}
