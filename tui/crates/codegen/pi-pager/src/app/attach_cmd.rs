//! Where `zypi attach` finds its daemon, and `zypi attach --pair` (Phase 4, step C3).

use std::path::PathBuf;

use super::cli::AttachArgs;

/// The daemon of `zypi attach`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachTarget {
    /// The one of this computer.
    Local,
    /// The one of another computer.
    Remote(RemoteTarget),
}

/// A paired computer, and where a new session starts on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTarget {
    pub computer: String,
    /// None: the folder that has the path of the current one.
    pub directory: Option<PathBuf>,
}

impl AttachTarget {
    pub fn remote(&self) -> Option<&RemoteTarget> {
        match self {
            Self::Local => None,
            Self::Remote(remote) => Some(remote),
        }
    }

    /// The arguments of `zypi` that attach to `session_id` again.
    pub fn args(&self, session_id: &str) -> Vec<String> {
        let mut args = vec!["attach".to_owned()];
        if let Some(remote) = self.remote() {
            args.extend(["--remote".to_owned(), remote.computer.clone()]);
            if let Some(directory) = &remote.directory {
                args.extend(["--cwd".to_owned(), directory.display().to_string()]);
            }
        }
        args.push(session_id.to_owned());
        args
    }
}

/// What `zypi attach` attaches to. With `--pair`, it pairs with the other computer first and tells
/// the user the command for the next time. The pager is not up yet.
pub fn attach_target(args: AttachArgs) -> anyhow::Result<AttachTarget> {
    let computer = match (args.remote, args.pair) {
        (Some(computer), _) => computer,
        (None, Some(link)) => {
            let computer = pair(&link)?;
            let command = crate::backend::daemon::attach_command(Some(&computer), "");
            eprintln!(
                "Paired with {computer}. The next time, run `{}`.",
                command.trim_end()
            );
            computer
        }
        (None, None) => return Ok(AttachTarget::Local),
    };
    Ok(AttachTarget::Remote(RemoteTarget {
        computer,
        directory: args.cwd.map(PathBuf::from),
    }))
}

/// Pair with the computer that made `link`. The link is a secret: no message has it.
fn pair(link: &str) -> anyhow::Result<String> {
    let store = crate::backend::daemon::paired_computers()?;
    let name = gethostname::gethostname().to_string_lossy().into_owned();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let computer = runtime
        .block_on(store.pair(link, &name))
        .map_err(|error| anyhow::anyhow!("cannot pair: {error}"))?;
    Ok(computer.name)
}

/// A folder of another computer: its path must be complete there, on Unix or on Windows.
pub fn folder_elsewhere(path: &str) -> Result<String, String> {
    let drive = |path: &str| {
        let mut chars = path.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.next() == Some(':')
            && chars.next().is_some_and(|c| c == '\\' || c == '/')
    };
    if path.starts_with('/') || path.starts_with(r"\\") || drive(path) {
        return Ok(path.to_owned());
    }
    Err("give the complete path of a folder on the other computer".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_elsewhere_has_a_complete_path() {
        for path in ["/", "/srv/app", r"C:\src\app", "d:/src", r"\\nas\src"] {
            assert_eq!(folder_elsewhere(path).as_deref(), Ok(path));
        }
        for path in ["", "app", "./app", "../app", "~/app", "C:", "C:app", "é:/x"] {
            assert!(folder_elsewhere(path).is_err(), "{path:?} was accepted");
        }
    }

    #[test]
    fn a_target_gives_the_arguments_that_attach_again() {
        let desk = |directory: Option<&str>| {
            AttachTarget::Remote(RemoteTarget {
                computer: "Ann's Mac".to_owned(),
                directory: directory.map(PathBuf::from),
            })
        };
        assert_eq!(AttachTarget::Local.args("s-1"), ["attach", "s-1"]);
        assert_eq!(
            desk(None).args("s-1"),
            ["attach", "--remote", "Ann's Mac", "s-1"]
        );
        assert_eq!(
            desk(Some("/srv/app")).args("s-1"),
            [
                "attach",
                "--remote",
                "Ann's Mac",
                "--cwd",
                "/srv/app",
                "s-1"
            ]
        );
    }
}
