//! Hands the extension over to Command Palette, through COM.

use std::{
    ffi::c_void,
    sync::mpsc::{self, Sender},
    thread,
};

use windows::Win32::{
    Foundation::{CLASS_E_NOAGGREGATION, E_NOTIMPL, E_POINTER},
    System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject,
        IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE,
    },
};
use windows_core::{BOOL, ComObject, GUID, IInspectable, IUnknown, Interface, Ref, implement};

use crate::{
    app,
    bindings::{IExtension, IExtension_Impl, ProviderType},
    provider::Provider,
};

/// Also in `packaging/AppxManifest.xml`.
const CLASS: GUID = GUID::from_u128(0x2bd53410_4766_4d77_a4ff_d5da7fcd902e);

/// Returns when Command Palette no longer needs us.
pub fn run() -> windows_core::Result<()> {
    // SAFETY: the first COM call of this process, undone by its end.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let (done, until_done) = mpsc::channel();
    let provider = ComObject::new(Provider::new());
    let extension = Extension {
        provider: provider.clone(),
        done,
    };
    let factory: IClassFactory = Factory(extension.into()).into();
    // SAFETY: COM is initialized, and `factory` is a valid class factory.
    unsafe { CoRegisterClassObject(&CLASS, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)? };
    thread::spawn(move || app::follow(|snapshot| provider.update(snapshot)));
    // `factory` holds the other end, so this waits for `Dispose`.
    let _ = until_done.recv();
    Ok(())
}

#[implement(IClassFactory)]
struct Factory(IExtension);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> windows_core::Result<()> {
        if iid.is_null() || object.is_null() {
            return Err(E_POINTER.into());
        }
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        // SAFETY: COM passes valid pointers, and they are not null.
        unsafe { self.0.query(iid, object).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> windows_core::Result<()> {
        Ok(())
    }
}

#[implement(IExtension)]
struct Extension {
    provider: ComObject<Provider>,
    done: Sender<()>,
}

impl IExtension_Impl for Extension_Impl {
    fn GetProvider(&self, kind: ProviderType) -> windows_core::Result<IInspectable> {
        match kind {
            ProviderType::Commands => Ok(self.provider.to_interface()),
            _ => Err(E_NOTIMPL.into()),
        }
    }

    fn Dispose(&self) -> windows_core::Result<()> {
        // Fails only if we are already ending.
        let _ = self.done.send(());
        Ok(())
    }
}
