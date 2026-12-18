//! Small objects that Command Palette asks for.

use std::env;

use warren_ipc::Status;
use windows::{Foundation::TypedEventHandler, Storage::Streams::IRandomAccessStreamReference};
use windows_core::{Array, Error, Event, HSTRING, IInspectable, Result, Type, implement};

use crate::bindings::{
    CommandResultKind, ICommandResult, ICommandResult_Impl, ICommandResultArgs,
    ICommandResultArgs_Impl, IIconData, IIconData_Impl, IIconInfo, IIconInfo_Impl,
    IItemsChangedEventArgs, IItemsChangedEventArgs_Impl, IPropChangedEventArgs,
    IPropChangedEventArgs_Impl, IToastArgs, IToastArgs_Impl,
};

/// How WinRT says "null".
pub fn none<T>() -> Result<T> {
    Err(Error::empty())
}

/// Use it for empty arrays too: `Array::new` gives a null pointer, which
/// Command Palette does not expect.
pub fn array<T: Type<T, Default = Option<T>>>(items: Vec<T>) -> Array<T> {
    let mut array = Array::with_len(items.len());
    for (slot, item) in array.iter_mut().zip(items) {
        *slot = Some(item);
    }
    array
}

/// A symbol of the Windows icon font, or a picture from the package.
#[implement(IIconInfo, IIconData)]
pub struct Icon(HSTRING);

impl Icon {
    pub fn symbol(symbol: &str) -> IIconInfo {
        Self(symbol.into()).into()
    }

    pub fn app() -> IIconInfo {
        Self::picture("app.png")
    }

    /// Where a project is, as a symbol of the Windows icon font.
    pub fn status(status: Status) -> IIconInfo {
        Self::symbol(match status {
            // CheckMark
            Status::Here => "\u{E73E}",
            // Play
            Status::Running => "\u{E768}",
            // Warning
            Status::NeedsAttention => "\u{E7BA}",
            // TaskView, a desktop not open yet
            Status::Stopped => "\u{E7C4}",
        })
    }

    fn picture(name: &str) -> IIconInfo {
        let exe = env::current_exe().unwrap_or_default();
        let path = exe.with_file_name("Assets").join(name);
        Self(path.as_os_str().into()).into()
    }
}

impl IIconInfo_Impl for Icon_Impl {
    fn Light(&self) -> Result<IIconData> {
        Ok(Icon(self.0.clone()).into())
    }

    fn Dark(&self) -> Result<IIconData> {
        self.Light()
    }
}

impl IIconData_Impl for Icon_Impl {
    fn Icon(&self) -> Result<HSTRING> {
        Ok(self.0.clone())
    }

    fn Data(&self) -> Result<IRandomAccessStreamReference> {
        none()
    }
}

/// What happens to the palette after a command.
#[implement(ICommandResult)]
pub struct Outcome {
    kind: CommandResultKind,
    args: Option<ICommandResultArgs>,
}

impl Outcome {
    pub fn stay() -> ICommandResult {
        Self::simple(CommandResultKind::KeepOpen)
    }

    pub fn dismiss() -> ICommandResult {
        Self::simple(CommandResultKind::Dismiss)
    }

    pub fn message(text: &str) -> ICommandResult {
        Self {
            kind: CommandResultKind::ShowToast,
            args: Some(Toast(text.into()).into()),
        }
        .into()
    }

    fn simple(kind: CommandResultKind) -> ICommandResult {
        Self { kind, args: None }.into()
    }
}

impl ICommandResult_Impl for Outcome_Impl {
    fn Kind(&self) -> Result<CommandResultKind> {
        Ok(self.kind)
    }

    fn Args(&self) -> Result<ICommandResultArgs> {
        self.args.clone().ok_or_else(Error::empty)
    }
}

#[implement(IToastArgs, ICommandResultArgs)]
struct Toast(HSTRING);

impl ICommandResultArgs_Impl for Toast_Impl {}

impl IToastArgs_Impl for Toast_Impl {
    fn Message(&self) -> Result<HSTRING> {
        Ok(self.0.clone())
    }

    fn Result(&self) -> Result<ICommandResult> {
        Ok(Outcome::stay())
    }
}

#[implement(IPropChangedEventArgs)]
struct PropChanged(HSTRING);

impl IPropChangedEventArgs_Impl for PropChanged_Impl {
    fn PropertyName(&self) -> Result<HSTRING> {
        Ok(self.0.clone())
    }
}

#[implement(IItemsChangedEventArgs)]
struct ItemsChanged;

impl IItemsChangedEventArgs_Impl for ItemsChanged_Impl {
    /// Unknown, so Command Palette reads them again.
    fn TotalItems(&self) -> Result<i32> {
        Ok(-1)
    }
}

pub type PropHandler = TypedEventHandler<IInspectable, IPropChangedEventArgs>;
pub type ItemsHandler = TypedEventHandler<IInspectable, IItemsChangedEventArgs>;

pub fn raise_changed(event: &Event<PropHandler>, sender: &IInspectable, properties: &[&str]) {
    for property in properties {
        let args: IPropChangedEventArgs = PropChanged((*property).into()).into();
        event.call(|handler| handler.Invoke(sender, &args));
    }
}

pub fn raise_items_changed(event: &Event<ItemsHandler>, sender: &IInspectable) {
    let args: IItemsChangedEventArgs = ItemsChanged.into();
    event.call(|handler| handler.Invoke(sender, &args));
}
