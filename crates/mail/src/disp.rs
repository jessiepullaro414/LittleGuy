//! Late-bound COM calls (`IDispatch`): Outlook's object model by name.

use std::time::Duration;
use windows::core::{BSTR, GUID, PCWSTR};
use windows::Win32::System::Com::{
    IDispatch, DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT,
    DISPPARAMS, EXCEPINFO,
};
use windows::Win32::System::Ole::DISPID_PROPERTYPUT;
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_DATE, VT_EMPTY, VT_NULL};

const LOCALE_USER_DEFAULT: u32 = 0x0400;
/// Outlook is busy (a dialog is open, or it is starting): try again.
const BUSY: [u32; 2] = [0x8001_0001, 0x8001_010A];
const DISP_E_EXCEPTION: u32 = 0x8002_0009;

#[derive(Clone)]
pub struct Disp(pub IDispatch);

/// Why a call failed, in words, and whether Outlook went away.
#[derive(Debug)]
pub struct Fail {
    pub text: String,
    pub code: u32,
}

impl Fail {
    /// Outlook was closed (or crashed) since we connected.
    pub fn gone(&self) -> bool {
        matches!(
            self.code,
            0x8007_06BA | 0x8007_06BE | 0x8001_0108 | 0x8001_0114
        )
    }
}

pub type Res<T> = Result<T, Fail>;

fn fail(e: windows::core::Error) -> Fail {
    Fail {
        text: e.message().trim().to_string(),
        code: e.code().0 as u32,
    }
}

impl Disp {
    fn id(&self, name: &str) -> Res<i32> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let names = [PCWSTR(wide.as_ptr())];
        let mut id = 0i32;
        unsafe {
            self.0
                .GetIDsOfNames(
                    &GUID::zeroed(),
                    names.as_ptr(),
                    1,
                    LOCALE_USER_DEFAULT,
                    &mut id,
                )
                .map_err(|e| Fail {
                    text: format!("Outlook has no {name}: {}", e.message().trim()),
                    code: e.code().0 as u32,
                })?;
        }
        Ok(id)
    }

    fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, args: &[VARIANT]) -> Res<VARIANT> {
        let id = self.id(name)?;
        // COM wants the arguments last first.
        let mut rev: Vec<VARIANT> = args.iter().rev().cloned().collect();
        // Setting a property names its one argument as the new value.
        let mut put = DISPID_PROPERTYPUT;
        let putting = flags == DISPATCH_PROPERTYPUT;
        let params = DISPPARAMS {
            rgvarg: if rev.is_empty() {
                std::ptr::null_mut()
            } else {
                rev.as_mut_ptr()
            },
            rgdispidNamedArgs: if putting {
                &mut put
            } else {
                std::ptr::null_mut()
            },
            cArgs: rev.len() as u32,
            cNamedArgs: putting as u32,
        };
        let mut tries = 0;
        loop {
            let mut out = VARIANT::default();
            let mut info = EXCEPINFO::default();
            let r = unsafe {
                self.0.Invoke(
                    id,
                    &GUID::zeroed(),
                    LOCALE_USER_DEFAULT,
                    flags,
                    &params,
                    Some(&mut out),
                    Some(&mut info),
                    None,
                )
            };
            match r {
                Ok(()) => return Ok(out),
                Err(e) => {
                    let code = e.code().0 as u32;
                    if BUSY.contains(&code) && tries < 25 {
                        tries += 1;
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                    let said = String::from_utf16_lossy(&info.bstrDescription);
                    // EXCEPINFO's strings are ours to free.
                    unsafe {
                        std::mem::ManuallyDrop::drop(&mut info.bstrSource);
                        std::mem::ManuallyDrop::drop(&mut info.bstrDescription);
                        std::mem::ManuallyDrop::drop(&mut info.bstrHelpFile);
                    }
                    let text = if code == DISP_E_EXCEPTION && !said.trim().is_empty() {
                        said.trim().to_string()
                    } else {
                        fail(e).text
                    };
                    return Err(Fail {
                        text: format!("{name}: {text}"),
                        code: match code {
                            DISP_E_EXCEPTION if info.scode != 0 => info.scode as u32,
                            c => c,
                        },
                    });
                }
            }
        }
    }

    /// A property or a method with no arguments.
    pub fn get(&self, name: &str) -> Res<VARIANT> {
        self.invoke(name, DISPATCH_PROPERTYGET | DISPATCH_METHOD, &[])
    }

    pub fn call(&self, name: &str, args: &[VARIANT]) -> Res<VARIANT> {
        self.invoke(name, DISPATCH_METHOD | DISPATCH_PROPERTYGET, args)
    }

    /// Set a property.
    pub fn put(&self, name: &str, value: VARIANT) -> Res<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, &[value])
            .map(|_| ())
    }

    /// A property or method that gives an object.
    pub fn obj(&self, name: &str, args: &[VARIANT]) -> Res<Disp> {
        let v = self.call(name, args)?;
        IDispatch::try_from(&v).map(Disp).map_err(|_| Fail {
            text: format!("{name} gave nothing"),
            code: 0,
        })
    }

    /// An object, or `None` when the property is empty (end of a list).
    pub fn maybe(&self, name: &str) -> Res<Option<Disp>> {
        let v = self.call(name, &[])?;
        Ok(IDispatch::try_from(&v).ok().map(Disp))
    }

    pub fn text(&self, name: &str) -> Res<String> {
        Ok(text_of(&self.get(name)?))
    }

    pub fn int(&self, name: &str) -> Res<i32> {
        let v = self.get(name)?;
        Ok(i32::try_from(&v).unwrap_or(0))
    }

    pub fn flag(&self, name: &str) -> Res<bool> {
        let v = self.get(name)?;
        Ok(v.vt() == VT_BOOL && bool::try_from(&v).unwrap_or(false))
    }

    /// A date, as an OLE date (0 when there is none).
    pub fn date(&self, name: &str) -> Res<f64> {
        let v = self.get(name)?;
        if v.vt() != VT_DATE {
            return Ok(0.0);
        }
        Ok(unsafe { v.Anonymous.Anonymous.Anonymous.date })
    }
}

/// A string argument.
pub fn s(text: &str) -> VARIANT {
    VARIANT::from(BSTR::from(text))
}

/// A date argument (an OLE date).
pub fn date(v: f64) -> VARIANT {
    use std::mem::ManuallyDrop;
    use windows::Win32::System::Variant::{VARIANT_0, VARIANT_0_0, VARIANT_0_0_0};
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_DATE,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { date: v },
            }),
        },
    }
}

/// A date as Outlook's filters want it: written the way this computer's
/// settings write dates (so `12/14/2026 9:00:00 AM` here, `14.12.2026
/// 09:00:00` elsewhere).
pub fn filter_date(v: f64) -> Res<String> {
    let b = unsafe { windows::Win32::System::Ole::VarBstrFromDate(v, LOCALE_USER_DEFAULT, 0) }
        .map_err(fail)?;
    Ok(String::from_utf16_lossy(&b))
}

pub fn n(v: i32) -> VARIANT {
    VARIANT::from(v)
}

pub fn b(v: bool) -> VARIANT {
    VARIANT::from(v)
}

fn text_of(v: &VARIANT) -> String {
    let vt = v.vt();
    if vt == VT_EMPTY || vt == VT_NULL {
        return String::new();
    }
    if vt == VT_BSTR {
        return unsafe { String::from_utf16_lossy(&v.Anonymous.Anonymous.Anonymous.bstrVal) };
    }
    match i64::try_from(v) {
        Ok(n) => n.to_string(),
        Err(_) => String::new(),
    }
}
