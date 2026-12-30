//! `<home>/remote/`: the key of this computer as a device, and the computers that it paired with.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zycode_protocol::{device_key_path, paired_computers_path, remote_dir, write_private_file};
use zycode_remote::relay::{DeviceToken, RelayRoute, RelayUrl};
use zycode_remote::{Keypair, PairingLink, PublicKey};

use crate::ZycodeClient;
use crate::remote::{self, Computer, RemoteError};

/// The version of `computers.json`.
const FILE_VERSION: u32 = 1;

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

impl RelayRecord {
    fn of(route: &RelayRoute) -> Self {
        Self {
            url: route.relay.to_string(),
            token: route.token.text(),
        }
    }

    fn route(&self) -> Result<RelayRoute, String> {
        Ok(RelayRoute {
            relay: RelayUrl::parse(&self.url).map_err(|e| e.to_string())?,
            token: DeviceToken::parse(&self.token).map_err(|e| format!("the relay token: {e}"))?,
        })
    }
}

/// The files of a device that keeps its key in the home folder, as `zypi` does.
///
/// A file that cannot be read is an error, and nothing here writes over it: with a new key, every
/// computer would refuse this device, and the user would not know why.
#[derive(Debug, Clone)]
pub struct RemoteStore {
    home: PathBuf,
}

impl RemoteStore {
    /// `home` is the zycode home of this computer. Nothing is read or written yet.
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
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
            let relay = record.relay.as_ref().map(RelayRecord::route);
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
            Ok(text) => Keypair::parse_private(text.trim()).map_err(|e| {
                file_error(
                    &path,
                    format!("{e}. To start again with a new key, delete the file; then pair again with every computer"),
                )
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let device = Keypair::generate()?;
                let text = format!("{}\n", device.private_text());
                write_private_file(&path, text.as_bytes()).map_err(|e| file_error(&path, e))?;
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
        let record = |computer: &Computer| ComputerRecord {
            name: computer.name.clone(),
            public_key: computer.key.to_string(),
            addresses: computer.addresses.clone(),
            relay: computer.relay.as_ref().map(RelayRecord::of),
        };
        let file = ComputersFile {
            version: FILE_VERSION,
            computers: computers.iter().map(record).collect(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| file_error(&path, e))?;
        write_private_file(&path, &bytes).map_err(|e| file_error(&path, e))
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
            file.lock()?;
            Ok(file)
        };
        open().map_err(|e: io::Error| file_error(&path, e))
    }
}

fn file_error(path: &Path, why: impl ToString) -> RemoteError {
    RemoteError::File {
        path: path.to_path_buf(),
        why: why.to_string(),
    }
}
