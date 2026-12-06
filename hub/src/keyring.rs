use wire::hub::auth::Secret;

pub enum Action<'a> { Load, Save(&'a str), Forget }

pub fn request(name: &str, action: Action<'_>) -> Result<Secret, String> {
    let name: String = name.bytes().filter(|byte| byte.is_ascii_alphanumeric() || *byte == b'@')
        .map(|byte| byte.to_ascii_lowercase() as char).collect();
    store(&name, action)
}

// macOS keychain, shows up in Keychain Access as a "byold" password for <account>
#[cfg(target_os = "macos")]
fn store(name: &str, action: Action<'_>) -> Result<Secret, String> {
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};
    use zeroize::Zeroizing;
    const NOT_FOUND: i32 = -25300; // errSecItemNotFound
    match action {
        Action::Save(password) => set_generic_password("byold", name, password.as_bytes()).map(|()| Secret::default())
            .map_err(|_| "Could not save the password in the macOS keychain.".to_owned()),
        Action::Load => {
            let bytes = Zeroizing::new(get_generic_password("byold", name).map_err(|_| "The macOS keychain has no saved password.".to_owned())?);
            std::str::from_utf8(&bytes).map(|text| Secret::new(text.to_owned())).map_err(|_| "Invalid saved password encoding.".to_owned())
        }
        Action::Forget => match delete_generic_password("byold", name) {
            Ok(()) => Ok(Secret::default()),
            // nothing saved means it's already forgotten
            Err(error) if error.code() == NOT_FOUND => Ok(Secret::default()),
            Err(_) => Err("Could not remove the password from the macOS keychain.".to_owned()),
        },
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn store(name: &str, action: Action<'_>) -> Result<Secret, String> {
    use std::{io::{Read, Write}, process::{Command, Stdio}};
    use zeroize::Zeroizing;
    let mut command = Command::new("secret-tool");
    match action {
        Action::Save(_) => { command.args(["store", "--label=BYOLD account password"]); }
        Action::Load => { command.arg("lookup"); }
        Action::Forget => { command.arg("clear"); }
    }
    command.args(["application", "byold", "account", name]);
    let mut child = command.stdin(if matches!(action, Action::Save(_)) { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
        .map_err(|_| "Desktop keyring unavailable.".to_owned())?;
    if let Action::Save(password) = action
        && child.stdin.take().unwrap().write_all(password.as_bytes()).is_err() {
        let _ = child.kill(); let _ = child.wait();
        return Err("Could not save the password in the desktop keyring.".to_owned());
    }
    let mut output = Zeroizing::new(Vec::new());
    let read = child.stdout.take().unwrap().take(1025).read_to_end(&mut output);
    if read.is_err() || output.len() > 1024 {
        let _ = child.kill(); let _ = child.wait();
        return Err("Invalid desktop keyring response.".to_owned());
    }
    let status = child.wait().map_err(|_| "Desktop keyring request failed.".to_owned())?;
    if !status.success() { return Err("Desktop keyring is locked, unavailable, or has no saved password.".to_owned()); }
    if !matches!(action, Action::Load) { return Ok(Secret::default()); }
    if output.last() == Some(&b'\n') { output.pop(); }
    let text = std::str::from_utf8(&output).map_err(|_| "Invalid saved password encoding.".to_owned())?;
    Ok(Secret::new(text.to_owned()))
}

// windows credential manager, shows up under "Generic Credentials" as byold:<account>
#[cfg(windows)]
fn store(name: &str, action: Action<'_>) -> Result<Secret, String> {
    use windows::{core::{PCWSTR, PWSTR}, Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*}};
    use zeroize::Zeroizing;
    let mut target: Vec<u16> = format!("byold:{name}").encode_utf16().chain([0]).collect();
    match action {
        Action::Save(password) => {
            let mut blob = Zeroizing::new(password.as_bytes().to_vec());
            let credential = CREDENTIALW { Type: CRED_TYPE_GENERIC, TargetName: PWSTR(target.as_mut_ptr()), CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(), Persist: CRED_PERSIST_LOCAL_MACHINE, ..Default::default() };
            unsafe { CredWriteW(&credential, 0) }.map_err(|_| "Could not save the password in Windows Credential Manager.".to_owned())?;
            Ok(Secret::default())
        }
        Action::Load => {
            let mut credential = std::ptr::null_mut();
            unsafe { CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut credential) }
                .map_err(|_| "Windows Credential Manager has no saved password.".to_owned())?;
            let (blob, size) = unsafe { ((*credential).CredentialBlob, (*credential).CredentialBlobSize as usize) };
            // anything can write a generic credential with this name, so don't trust the blob blindly
            let bytes = if blob.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(blob, size) } };
            let text = std::str::from_utf8(bytes).map(|text| Secret::new(text.to_owned()));
            // CredFree doesn't wipe the buffer for us
            unsafe {
                if !blob.is_null() { std::ptr::write_bytes(blob, 0, size); }
                CredFree(credential.cast());
            }
            text.map_err(|_| "Invalid saved password encoding.".to_owned())
        }
        Action::Forget => match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(Secret::default()),
            // nothing saved means it's already forgotten
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(Secret::default()),
            Err(_) => Err("Could not remove the password from Windows Credential Manager.".to_owned()),
        },
    }
}
