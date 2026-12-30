// Kerberos sign-in (HTTP Negotiate) through the system's GSSAPI, loaded when first asked.
// shortcut: Linux's MIT library only; macOS's GSS framework and Windows' SSPI fall back to NTLM.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use libloading::Library;

type Handle = *mut c_void;

#[repr(C)]
struct Buffer {
    length: usize,
    value: *mut c_void,
}

#[repr(C)]
struct Oid {
    length: u32,
    elements: *mut c_void,
}

#[repr(C)]
struct Bindings {
    initiator_type: u32,
    initiator: Buffer,
    acceptor_type: u32,
    acceptor: Buffer,
    application: Buffer,
}

type ImportName = unsafe extern "C" fn(*mut u32, *const Buffer, *const Oid, *mut Handle) -> u32;
type InitContext = unsafe extern "C" fn(
    *mut u32,
    Handle,
    *mut Handle,
    Handle,
    *const Oid,
    u32,
    u32,
    *const Bindings,
    *const Buffer,
    *mut *const Oid,
    *mut Buffer,
    *mut u32,
    *mut u32,
) -> u32;
type AcquireWithPassword = unsafe extern "C" fn(
    *mut u32,
    Handle,
    *const Buffer,
    u32,
    *const c_void,
    i32,
    *mut Handle,
    *mut *mut c_void,
    *mut u32,
) -> u32;
type Release = unsafe extern "C" fn(*mut u32, *mut Handle) -> u32;
type ReleaseBuffer = unsafe extern "C" fn(*mut u32, *mut Buffer) -> u32;
type DeleteContext = unsafe extern "C" fn(*mut u32, *mut Handle, *mut Buffer) -> u32;
type DisplayStatus = unsafe extern "C" fn(*mut u32, u32, i32, *const Oid, *mut u32, *mut Buffer) -> u32;

struct Gss {
    _library: Library,
    import_name: ImportName,
    init_context: InitContext,
    acquire_with_password: AcquireWithPassword,
    release_name: Release,
    release_cred: Release,
    release_buffer: ReleaseBuffer,
    delete_context: DeleteContext,
    display_status: DisplayStatus,
}

fn gss() -> Option<&'static Gss> {
    static GSS: OnceLock<Option<Gss>> = OnceLock::new();
    GSS.get_or_init(|| {
        if !cfg!(target_os = "linux") {
            return None;
        }
        // SAFETY: the system's GSSAPI, its functions as RFC 2744 and MIT's extension declare them.
        unsafe {
            let library = Library::new("libgssapi_krb5.so.2").ok()?;
            Some(Gss {
                import_name: *library.get(b"gss_import_name\0").ok()?,
                init_context: *library.get(b"gss_init_sec_context\0").ok()?,
                acquire_with_password: *library.get(b"gss_acquire_cred_with_password\0").ok()?,
                release_name: *library.get(b"gss_release_name\0").ok()?,
                release_cred: *library.get(b"gss_release_cred\0").ok()?,
                release_buffer: *library.get(b"gss_release_buffer\0").ok()?,
                delete_context: *library.get(b"gss_delete_sec_context\0").ok()?,
                display_status: *library.get(b"gss_display_status\0").ok()?,
                _library: library,
            })
        }
    })
    .as_ref()
}

const HOST_SERVICE: &[u8] = b"\x2a\x86\x48\x86\xf7\x12\x01\x02\x01\x04";
const USER_NAME: &[u8] = b"\x2a\x86\x48\x86\xf7\x12\x01\x02\x01\x01";
// A UPN, whose suffix need not be the realm.
const ENTERPRISE_NAME: &[u8] = b"\x2a\x86\x48\x86\xf7\x12\x01\x02\x02\x06";
const KRB5: &[u8] = b"\x2a\x86\x48\x86\xf7\x12\x01\x02\x02";

#[repr(C)]
struct OidSet {
    count: usize,
    elements: *mut Oid,
}
const CONTINUE_NEEDED: u32 = 1;

fn oid(bytes: &'static [u8]) -> Oid {
    Oid { length: bytes.len() as u32, elements: bytes.as_ptr() as *mut c_void }
}

fn buffer(bytes: &[u8]) -> Buffer {
    Buffer { length: bytes.len(), value: bytes.as_ptr() as *mut c_void }
}

fn failed(gss: &Gss, major: u32, minor: u32) -> String {
    let mut text = Vec::new();
    for (status, kind) in [(major, 1), (minor, 2)] {
        let (mut context, mut minor, mut out) = (0, 0, Buffer { length: 0, value: null_mut() });
        // SAFETY: out is released below; a null mech is the default.
        unsafe {
            (gss.display_status)(&mut minor, status, kind, std::ptr::null(), &mut context, &mut out);
            if !out.value.is_null() {
                text.push(
                    String::from_utf8_lossy(std::slice::from_raw_parts(out.value as *const u8, out.length))
                        .into_owned(),
                );
                (gss.release_buffer)(&mut minor, &mut out);
            }
        }
    }
    text.join(": ")
}

fn name(gss: &Gss, text: &str, kind: &'static [u8]) -> Result<Handle, String> {
    let (mut minor, mut handle) = (0, null_mut());
    // SAFETY: the text and the OID outlive the call; the handle is released by the caller.
    let major = unsafe { (gss.import_name)(&mut minor, &buffer(text.as_bytes()), &oid(kind), &mut handle) };
    if major != 0 {
        return Err(failed(gss, major, minor));
    }
    Ok(handle)
}

struct Cred(Handle);

// SAFETY: used only under the Mutex, one call at a time.
unsafe impl Send for Cred {}

impl Drop for Cred {
    fn drop(&mut self) {
        if let Some(gss) = gss() {
            // SAFETY: acquired by gss_acquire_cred_with_password and not yet released.
            unsafe { (gss.release_cred)(&mut 0, &mut self.0) };
        }
    }
}

// The ticket comes from the system's cache (a domain login, kinit), else from the password.
#[derive(Default)]
pub struct Kerberos {
    off: AtomicBool,
    certificate: Mutex<Option<Vec<u8>>>,
    password_cred: Mutex<Option<Cred>>,
}

impl Kerberos {
    pub fn on(&self) -> bool {
        !self.off.load(Ordering::Relaxed)
    }

    pub fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::Relaxed) {
            eprintln!("EWS: Kerberos not used ({why}); NTLM instead");
        }
    }

    // The server's certificate, for Extended Protection's channel binding.
    pub fn saw(&self, certificate: Option<&[u8]>) {
        if let Some(certificate) = certificate {
            *self.certificate.lock().unwrap_or_else(PoisonError::into_inner) = Some(certificate.to_vec());
        }
    }

    // A Kerberos token for HTTP@host, which IIS takes as Negotiate; blocks while the KDC is asked.
    pub fn token(&self, host: &str, username: &str, password: &str) -> Result<Vec<u8>, String> {
        let gss = gss().ok_or("the system has no Kerberos library")?;
        let target = name(gss, &format!("HTTP@{host}"), HOST_SERVICE)?;
        let certificate = self.certificate.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let mut cred = self.password_cred.lock().unwrap_or_else(PoisonError::into_inner);
        let result = match cred.as_ref() {
            Some(found) => init(gss, found.0, target, certificate.as_deref()),
            None => init(gss, null_mut(), target, certificate.as_deref()).or_else(|cache| {
                let acquired = acquire(gss, username, password).map_err(|why| format!("{cache}; {why}"))?;
                let token = init(gss, acquired.0, target, certificate.as_deref());
                *cred = Some(acquired);
                token
            }),
        };
        // SAFETY: imported above.
        unsafe { (gss.release_name)(&mut 0, &mut { target }) };
        result
    }
}

// A UPN as it is, its suffix need not be the realm; `DOMAIN\user` in the default realm.
fn acquire(gss: &Gss, username: &str, password: &str) -> Result<Cred, String> {
    let user = username.split_once('\\').map_or(username, |(_, user)| user);
    let user = name(gss, user, if user.contains('@') { ENTERPRISE_NAME } else { USER_NAME })?;
    let mut krb5 = oid(KRB5);
    let mechs = OidSet { count: 1, elements: &mut krb5 };
    let (mut minor, mut cred) = (0, null_mut());
    // SAFETY: the name is released below; 1 is GSS_C_INITIATE.
    let major = unsafe {
        let major = (gss.acquire_with_password)(
            &mut minor,
            user,
            &buffer(password.as_bytes()),
            0,
            &mechs as *const OidSet as *const c_void,
            1,
            &mut cred,
            null_mut(),
            null_mut(),
        );
        (gss.release_name)(&mut 0, &mut { user });
        major
    };
    match major {
        0 => Ok(Cred(cred)),
        _ => Err(failed(gss, major, minor)),
    }
}

fn init(gss: &Gss, cred: Handle, target: Handle, certificate: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let empty = || Buffer { length: 0, value: null_mut() };
    let data = certificate
        .map(|certificate| [b"tls-server-end-point:".as_slice(), &crate::ntlm::end_point(certificate)].concat());
    let bindings = data.as_ref().map(|data| Bindings {
        initiator_type: 0,
        initiator: empty(),
        acceptor_type: 0,
        acceptor: empty(),
        application: buffer(data),
    });
    let bindings = bindings.as_ref().map_or(std::ptr::null(), |bindings| bindings as *const Bindings);
    let (mut minor, mut context, mut out) = (0, null_mut(), empty());
    let mech = oid(KRB5);
    // SAFETY: every pointer outlives the call; the context and the token are released below.
    unsafe {
        let major = (gss.init_context)(
            &mut minor,
            cred,
            &mut context,
            target,
            &mech,
            0,
            0,
            bindings,
            std::ptr::null(),
            null_mut(),
            &mut out,
            null_mut(),
            null_mut(),
        );
        let token = match out.value.is_null() {
            true => Vec::new(),
            false => std::slice::from_raw_parts(out.value as *const u8, out.length).to_vec(),
        };
        (gss.release_buffer)(&mut 0, &mut out);
        if !context.is_null() {
            (gss.delete_context)(&mut 0, &mut context, null_mut());
        }
        match major {
            0 | CONTINUE_NEEDED if !token.is_empty() => Ok(token),
            _ => Err(failed(gss, major, minor)),
        }
    }
}
