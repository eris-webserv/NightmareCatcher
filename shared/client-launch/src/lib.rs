use std::{io::{self, Read, Write}, net::SocketAddr};
pub use zeroize::Zeroizing as Secret;

const MAGIC: &[u8; 9] = b"NCLAUNCH\x03";
const KEY_LIMIT: usize = 60000;

pub struct Credentials {
    pub address: SocketAddr,
    pub name: String,
    pub identity: [u8; 16],
    pub key: Secret<Vec<u8>>,
    pub account_id: u32,
    pub account_key: Secret<u32>,
    pub passport: Secret<Vec<u8>>,
}

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidData, "Invalid client credential handoff.") }

pub fn device_identity() -> [u8; 16] {
    match machine_id() {
        Ok(id) if !id.trim().is_empty() => md5::compute(format!("nightmarecatcher:{}", id.trim())).0,
        _ => *b"WhereIsMySystemd",
    }
}

#[cfg(windows)]
fn machine_id() -> io::Result<String> {
    use windows::{core::w, Win32::System::Registry::*};
    let mut buffer = [0u16; 64];
    let mut length = size_of_val(&buffer) as u32;
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\Cryptography"), w!("MachineGuid"),
        RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY, None, Some(buffer.as_mut_ptr().cast()), Some(&mut length)) }.ok()?;
    Ok(String::from_utf16_lossy(&buffer[..(length as usize / 2).saturating_sub(1)]))
}

#[cfg(not(windows))]
fn machine_id() -> io::Result<String> {
    std::fs::read_to_string("/etc/machine-id").or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id"))
}

impl Credentials {
    pub fn write_to(&self, mut output: impl Write) -> io::Result<()> {
        if self.key.is_empty() || self.key.len() > KEY_LIMIT || self.address.port() == 0 || self.passport.len() > 65536 || self.passport.contains(&0)
            || self.name.len() > 64 { return Err(invalid()); }
        let address = self.address.to_string();
        output.write_all(MAGIC)?;
        output.write_all(&(address.len() as u16).to_le_bytes())?;
        output.write_all(address.as_bytes())?;
        output.write_all(&[self.name.len() as u8])?;
        output.write_all(self.name.as_bytes())?;
        output.write_all(&self.identity)?;
        output.write_all(&self.account_id.to_le_bytes())?;
        output.write_all(&self.account_key.to_le_bytes())?;
        output.write_all(&(self.passport.len() as u32).to_le_bytes())?;
        output.write_all(&self.passport)?;
        output.write_all(&(self.key.len() as u32).to_le_bytes())?;
        output.write_all(&self.key)
    }

    pub fn read_from(mut input: impl Read) -> io::Result<Self> {
        let mut magic = [0; 9]; input.read_exact(&mut magic)?;
        if &magic != MAGIC { return Err(invalid()); }
        let mut length = [0; 2]; input.read_exact(&mut length)?;
        let length = usize::from(u16::from_le_bytes(length));
        if !(3..=64).contains(&length) { return Err(invalid()); }
        let mut address = vec![0; length]; input.read_exact(&mut address)?;
        let address: SocketAddr = std::str::from_utf8(&address).map_err(|_| invalid())?.parse().map_err(|_| invalid())?;
        if address.port() == 0 { return Err(invalid()); }
        let mut length = [0]; input.read_exact(&mut length)?;
        if length[0] > 64 { return Err(invalid()); }
        let mut name = vec![0; usize::from(length[0])]; input.read_exact(&mut name)?;
        let name = String::from_utf8(name).map_err(|_| invalid())?;
        let mut identity = [0; 16]; input.read_exact(&mut identity)?;
        let mut word = [0;4]; input.read_exact(&mut word)?;
        let account_id = u32::from_le_bytes(word);
        input.read_exact(&mut word)?;
        let account_key = Secret::new(u32::from_le_bytes(word));
        input.read_exact(&mut word)?;
        let length = u32::from_le_bytes(word) as usize;
        if length > 65536 { return Err(invalid()); }
        let mut passport = Secret::new(vec![0;length]); input.read_exact(&mut passport)?;
        if passport.contains(&0) { return Err(invalid()); }
        let mut length = [0; 4]; input.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if length == 0 || length > KEY_LIMIT { return Err(invalid()); }
        let mut key = Secret::new(vec![0; length]); input.read_exact(&mut key)?;
        let mut trailing = [0];
        if input.read(&mut trailing)? != 0 { return Err(invalid()); }
        Ok(Self { address, name, identity, key, account_id, account_key, passport })
    }

    // a server may send the player on to another address, and the account key is good there too
    pub fn rebound(&self, address: SocketAddr) -> Self {
        Self { address, name: self.name.clone(), identity: self.identity, key: self.key.clone(), account_id: self.account_id,
            account_key: self.account_key.clone(), passport: self.passport.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_handoff() {
        let credentials = Credentials { address: "127.0.0.1:51517".parse().unwrap(), name: "Fixture".into(), identity: [0x5a; 16], key: Secret::new(vec![0, 1, 2, 3]), account_id: 123, account_key: Secret::new(456), passport: Secret::new(Vec::new()) };
        let mut encoded = Vec::new(); credentials.write_to(&mut encoded).unwrap();
        let received = Credentials::read_from(encoded.as_slice()).unwrap();
        assert_eq!(received.name, "Fixture");
        assert_eq!(*received.key, vec![0, 1, 2, 3]);
        assert!(Credentials::read_from(&encoded[..encoded.len()-1]).is_err());
        encoded.push(0); assert!(Credentials::read_from(encoded.as_slice()).is_err());
        assert!(Credentials::read_from(&b"NCLAUNCH\x02\xff\xff"[..]).is_err());
    }
}
