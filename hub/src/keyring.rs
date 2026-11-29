use wire::hub::auth::Secret;
use std::{io::{Read, Write}, process::{Command, Stdio}};
use zeroize::Zeroizing;

pub enum Action<'a> { Load, Save(&'a str), Forget }

pub fn request(name: &str, action: Action<'_>) -> Result<Secret, String> {
    let name: String = name.bytes().filter(|byte| byte.is_ascii_alphanumeric() || *byte == b'@')
        .map(|byte| byte.to_ascii_lowercase() as char).collect();
    let mut command = Command::new("secret-tool");
    match action {
        Action::Save(_) => { command.args(["store", "--label=BYOLD account password"]); }
        Action::Load => { command.arg("lookup"); }
        Action::Forget => { command.arg("clear"); }
    }
    command.args(["application", "byold", "account", &name]);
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
