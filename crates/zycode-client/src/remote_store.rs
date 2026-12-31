//! `<home>/remote/`: the key of this computer as a device, and the computers that it paired with.

use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use zycode_protocol::{device_key_path, paired_computers_path, remote_dir, write_private_file};
use zycode_remote::relay::{DeviceToken, RelayRoute, RelayUrl};
use zycode_remote::{Keypair, PairingLink, PublicKey};

use crate::ZycodeClient;
use crate::remote::{self, Computer, RemoteError};

/// The version of `computers.json`.
const FILE_VERSION: u32 = 1;
/// Before a secret that a [`KeyVault`] sealed.
const SEALED: &str = "sealed:";

/// The key store of a phone. It seals the secrets of the files, so that a copy of the files is
/// worth nothing on another device.
pub trait KeyVault: fmt::Debug + Send + Sync {
    /// `secret` in a form that only [`Self::open`] of the same key store reads.
    fn seal(&self, secret: &[u8]) -> Result<Vec<u8>, String>;
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, String>;
}

#[derive(Serialize, Deserialize)]
struct ComputersFile {
    version: u32,
    computers: Vec<ComputerRecord>,
}

#[derive(Serialize, Deserialize)]
struct ComputerRecord {
    name: String,
    public_key: String,
    addresses: Vec<String>,
    /// A version before this field reads the file, and drops the relay when it writes it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relay: Option<RelayRecord>,
}

/// How to reach the computer through a relay. The token is a secret, as the key of this device is.
#[derive(Serialize, Deserialize)]
struct RelayRecord {
    url: String,
    token: String,
}

/// The files of a device that keeps its key in the home folder, as `zypi` does, or sealed by the
/// key store of a phone.
///
/// A file that cannot be read is an error, and nothing here writes over it: with a new key, every
/// computer would refuse this device, and the user would not know why.
#[derive(Debug, Clone)]
pub struct RemoteStore {
    home: PathBuf,
    vault: Option<Arc<dyn KeyVault>>,
}

impl RemoteStore {
    /// `home` is the zycode home of this computer. Nothing is read or written yet.
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            vault: None,
        }
    }

    /// As [`Self::new`], and `vault` seals the key of this device and the relay tokens.
    pub fn sealed(home: &Path, vault: Arc<dyn KeyVault>) -> Self {
        Self {
            home: home.to_path_buf(),
            vault: Some(vault),
        }
    }

    /// Pair with the computer that shows `link`, and keep it. `device_name` is what that computer
    /// shows for this one.
    pub async fn pair(&self, link: &str, device_name: &str) -> Result<Computer, RemoteError> {
        let link = PairingLink::parse(link)?;
        // Before the link is used up: a device that cannot use its files cannot keep the result.
        let device = self.device()?;
        self.computers()?;
        remote::pair(&link, &device, device_name).await?;
        self.remember(&link)
    }

    /// Connect to the daemon of the paired computer `name`. This starts no daemon.
    pub async fn connect(
        &self,
        name: &str,
        client_name: &str,
    ) -> Result<ZycodeClient, RemoteError> {
        let computers = self.computers()?;
        let Some(computer) = computers.iter().find(|c| c.name == name) else {
            return Err(RemoteError::NotPaired {
                name: name.to_owned(),
                known: computers.into_iter().map(|c| c.name).collect(),
            });
        };
        remote::connect(computer, &self.device()?, client_name).await
    }

    /// The computers that this one paired with, the newest last; no file: none.
    pub fn computers(&self) -> Result<Vec<Computer>, RemoteError> {
        let path = paired_computers_path(&self.home);
        let raw = match fs::read(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(file_error(&path, e)),
        };
        let file: ComputersFile = serde_json::from_slice(&raw).map_err(|e| file_error(&path, e))?;
        if file.version != FILE_VERSION {
            let why = format!("version {} is not {FILE_VERSION}", file.version);
            return Err(file_error(&path, why));
        }
        let read = |record: ComputerRecord| {
            let wrong = |why: String| file_error(&path, format!("{:?}: {why}", record.name));
            let key = PublicKey::parse(&record.public_key).map_err(|e| wrong(e.to_string()))?;
            let relay = record.relay.as_ref().map(|relay| self.route(relay));
            let relay = relay.transpose().map_err(wrong)?;
            Ok(Computer {
                name: record.name,
                key,
                addresses: record.addresses,
                relay,
            })
        };
        file.computers.into_iter().map(read).collect()
    }

    /// Forget a computer. That computer still knows this device until the user revokes it there.
    /// `false`: no computer has this name.
    pub fn forget(&self, name: &str) -> Result<bool, RemoteError> {
        let _lock = self.lock()?;
        let mut computers = self.computers()?;
        let before = computers.len();
        computers.retain(|c| c.name != name);
        if computers.len() == before {
            return Ok(false);
        }
        self.write_computers(&computers)?;
        Ok(true)
    }

    /// The key of this computer as a device. The first call makes it.
    fn device(&self) -> Result<Keypair, RemoteError> {
        let _lock = self.lock()?;
        let path = device_key_path(&self.home);
        match fs::read_to_string(&path) {
            Ok(text) => self.secret(text.trim()).and_then(|text| {
                Keypair::parse_private(&text).map_err(|e| e.to_string())
            }).map_err(|e| {
                file_error(
                    &path,
                    format!("{e}. To start again with a new key, delete the file; then pair again with every computer"),
                )
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let device = Keypair::generate()?;
                let kept = self.kept(&device.private_text());
                let kept = kept.map_err(|e| file_error(&path, e))?;
                write_private_file(&path, format!("{kept}\n").as_bytes())
                    .map_err(|e| file_error(&path, e))?;
                Ok(device)
            }
            Err(e) => Err(file_error(&path, e)),
        }
    }

    /// Keep the computer of `link`. A computer is its key: the same one gets its new addresses and
    /// relay, and keeps the name that it has here. Another one with the same name gets a name of
    /// its own, so that a name never leads to another computer than before.
    fn remember(&self, link: &PairingLink) -> Result<Computer, RemoteError> {
        let _lock = self.lock()?;
        let mut computers = self.computers()?;
        let known = computers.iter().position(|c| c.key == link.daemon);
        let name = match known {
            Some(at) => computers.remove(at).name,
            None => {
                let mut name = link.computer.clone();
                let mut number = 2;
                while computers.iter().any(|c| c.name == name) {
                    name = format!("{}-{number}", link.computer);
                    number += 1;
                }
                name
            }
        };
        let computer = Computer {
            name,
            key: link.daemon,
            addresses: link.addresses.clone(),
            relay: link.relay.clone(),
        };
        computers.push(computer.clone());
        self.write_computers(&computers)?;
        Ok(computer)
    }

    fn write_computers(&self, computers: &[Computer]) -> Result<(), RemoteError> {
        let path = paired_computers_path(&self.home);
        let record = |computer: &Computer| {
            let relay = computer.relay.as_ref().map(|route| {
                let token = self.kept(&route.token.text())?;
                let url = route.relay.to_string();
                Ok::<_, String>(RelayRecord { url, token })
            });
            Ok(ComputerRecord {
                name: computer.name.clone(),
                public_key: computer.key.to_string(),
                addresses: computer.addresses.clone(),
                relay: relay.transpose()?,
            })
        };
        let records = computers.iter().map(record).collect::<Result<_, String>>();
        let file = ComputersFile {
            version: FILE_VERSION,
            computers: records.map_err(|e| file_error(&path, e))?,
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| file_error(&path, e))?;
        write_private_file(&path, &bytes).map_err(|e| file_error(&path, e))
    }

    /// `secret` as it stands in a file.
    fn kept(&self, secret: &str) -> Result<String, String> {
        let Some(vault) = &self.vault else {
            return Ok(secret.to_owned());
        };
        let sealed = vault.seal(secret.as_bytes());
        let sealed = sealed.map_err(|e| format!("the key store of this device: {e}"))?;
        Ok(format!("{SEALED}{}", URL_SAFE_NO_PAD.encode(sealed)))
    }

    /// The secret that [`Self::kept`] wrote.
    fn secret(&self, kept: &str) -> Result<String, String> {
        match (&self.vault, kept.strip_prefix(SEALED)) {
            (None, None) => Ok(kept.to_owned()),
            (None, Some(_)) => Err("only the key store of a phone can open it".to_owned()),
            (Some(_), None) => Err("the key store of this device did not seal it".to_owned()),
            (Some(vault), Some(sealed)) => {
                let sealed = URL_SAFE_NO_PAD.decode(sealed);
                let sealed = sealed.map_err(|_| "it is damaged".to_owned())?;
                let secret = vault.open(&sealed);
                let secret = secret.map_err(|e| format!("the key store of this device: {e}"))?;
                String::from_utf8(secret).map_err(|_| "it is damaged".to_owned())
            }
        }
    }

    fn route(&self, relay: &RelayRecord) -> Result<RelayRoute, String> {
        let token = self.secret(&relay.token);
        let token = token.and_then(|t| DeviceToken::parse(&t).map_err(|e| e.to_string()));
        Ok(RelayRoute {
            relay: RelayUrl::parse(&relay.url).map_err(|e| e.to_string())?,
            token: token.map_err(|e| format!("the relay token: {e}"))?,
        })
    }

    /// One program at a time changes the files: two that make the key at the same moment would
    /// each pair with their own, and only one of the two stays. The system frees the lock when the
    /// file closes.
    fn lock(&self) -> Result<File, RemoteError> {
        let dir = remote_dir(&self.home);
        let path = dir.join("lock");
        let open = || {
            fs::create_dir_all(&dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
            }
            let file = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)?;
            lock_alone(&file)?;
            Ok(file)
        };
        open().map_err(|e: io::Error| file_error(&path, e))
    }
}

#[cfg(not(target_os = "android"))]
fn lock_alone(file: &File) -> io::Result<()> {
    file.lock()
}

/// The standard library has no locks for files on Android ("lock() not supported").
#[cfg(target_os = "android")]
fn lock_alone(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: the file is open during the call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn file_error(path: &Path, why: impl ToString) -> RemoteError {
    RemoteError::File {
        path: path.to_path_buf(),
        why: why.to_string(),
    }
}
