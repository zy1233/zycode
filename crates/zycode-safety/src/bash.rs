//! The rules for a `bash` command: wrappers, the program tables, `git`, `find`, `cd`, and the
//! answer for the whole command (`_State` to `_decide_bash` of `pi-python`).

use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::pyglob::{Glob, fnmatchcase};
use crate::pyuni;
use crate::reasons::Reason;
use crate::rules::{
    DEV_ENDLESS, DEV_OK, Env, MAX_COMMAND_BYTES, MAX_CWD_CANDIDATES, MAX_GIT_SPEC_PARTS,
    MAX_WRAPPER_DEPTH, Outcome, R, RuleDecision, SHELL_START, ToolCall, allow, ask, floor,
    has_glob, is_instruction_file,
};
use crate::shell::{Simple, Word, is_assign, lex, may_hold_comment, parse};

type Set = HashSet<&'static str>;

fn words(text: &'static str) -> Set {
    text.split_whitespace().collect()
}

macro_rules! word_set {
    ($name:ident, $($text:expr),+ $(,)?) => {
        static $name: LazyLock<Set> = LazyLock::new(|| {
            let mut set = Set::new();
            $(set.extend(words($text));)+
            set
        });
    };
}

word_set!(
    RESERVED,
    "if then else elif fi for while until do done case esac function select",
    "{ } ! [[ ]] coproc in"
);
word_set!(
    SYSTEM_BIN_DIRS,
    "/bin /sbin /usr/bin /usr/sbin /usr/local/bin /usr/local/sbin /opt/homebrew/bin"
);
word_set!(
    PRIVILEGE,
    "sudo su doas pkexec runas sudoedit runuser chroot nsenter unshare chown chgrp crontab at ",
    "batch systemctl service launchctl chsh passwd useradd usermod userdel groupadd visudo ",
    "setcap sysctl modprobe insmod rmmod iptables ufw shutdown reboot halt poweroff mount ",
    "umount swapon swapoff losetup schtasks netsh diskpart"
);
word_set!(
    DESTRUCTIVE,
    "rm rmdir unlink shred srm dd mke2fs mkswap fdisk sfdisk parted wipefs blkdiscard ",
    "cryptsetup fsck truncate kill killall pkill skill del erase rd remove-item format trash ",
    "trash-put"
);
word_set!(
    NETWORK,
    "curl wget nc ncat netcat telnet ssh scp sftp rsync ftp tftp socat nmap ping ping6 ",
    "traceroute tracepath mtr dig nslookup host whois aria2c lynx w3m links http https xh ",
    "httpie gh hub glab aws gcloud az kubectl helm terraform tofu ansible ansible-playbook ",
    "pulumi vercel netlify wrangler flyctl fly heroku firebase supabase doctl sam serverless ",
    "sls railway deno npx bunx pnpx mosh ",
    "rclone gsutil s3cmd azcopy mail mailx sendmail msmtp twine ngrok cloudflared tailscale ",
    "lftp pscp ssh-copy-id mosquitto_pub grpcurl websocat"
);
word_set!(
    PACKAGE_MANAGERS,
    "apt apt-get aptitude yum dnf zypper apk pacman snap flatpak choco winget scoop brew ",
    "conda mamba micromamba gem pip pip3 pipx poetry pdm cpan cpanm luarocks composer nuget"
);
word_set!(
    PACKAGE_QUERY_SUBS,
    "list ls show freeze check inspect help debug hash info"
);
word_set!(
    SECRET_PROGRAMS,
    "printenv ssh-keygen ssh-add ssh-agent gpg gpg2 pass op vault security secret-tool cmdkey ",
    "keyctl"
);
word_set!(
    HIDDEN_PROGRAMS,
    "eval source . trap watch tmux screen parallel busybox expect osascript powershell pwsh cmd wsl"
);
word_set!(
    LAUNCHERS,
    "ionice taskset flock strace ltrace unbuffer script chrt setarch linux32 linux64 numactl ",
    "proxychains proxychains4 torsocks tsocks eatmydata faketime sg systemd-run bwrap firejail ",
    "prlimit cpulimit fakeroot sshpass dbus-launch dbus-run-session runcon setpriv capsh ",
    "catchsegv valgrind gdb lldb xvfb-run"
);
word_set!(
    UV_RUN_FLAGS,
    "--frozen --locked --no-sync --offline --isolated --no-project --quiet -q --verbose -v ",
    "--exact --active --no-dev --all-extras --all-groups --no-editable --reinstall --no-cache"
);
word_set!(SHELLS, "sh bash zsh dash ksh fish csh tcsh ash");
word_set!(VERSION_FLAGS, "--version -V -version --help -h");
word_set!(
    VERSION_PURE,
    "git svn docker docker-compose podman gh make gmake cmake ninja meson gcc g++ cc c++ ",
    "clang clang++ ld ar nm strip objdump pkg-config cargo rustc rustup java javac dotnet ",
    "pip pip3 pipx uv npm npx tsc deno bun gem ruff black isort prettier shellcheck ",
    "curl wget ssh scp sftp rsync openssl ",
    "touch cp mv ln mkdir tee sed awk gawk jq yq tar gzip gunzip bzip2 xz zip unzip patch"
);
word_set!(
    PROJECT_CODE,
    "pytest py.test tox nox make gmake ninja just task rake rspec gradle gradlew mvn mvnw ant ",
    "bazel jest vitest mocha mypy pylint eslint webpack vite rustc javac gcc g++ cc clang ",
    "clang++ cargo-verus"
);
word_set!(SCRIPT_RUNNERS, "npm yarn pnpm bun");
word_set!(
    NPM_NETWORK,
    "install i add ci update up upgrade remove rm uninstall un publish login adduser link ",
    "unlink exec x dlx create init audit outdated info view search dedupe deprecate unpublish ",
    "token whoami"
);
word_set!(
    CARGO_NETWORK,
    "install add publish update fetch login yank owner search rm remove vendor uninstall"
);
// `verus`: `cargo verus` builds the crate as `cargo build` does (build scripts, proc macros),
// then verifies it.
word_set!(
    CARGO_CODE,
    "test build run check bench clippy doc b t r c nextest verus"
);
// `pdd-kit`: the `tool <backend>` commands that download programs.
word_set!(PDD_KIT_TOOL_NETWORK, "install");
word_set!(GO_NETWORK, "get install mod work clean");
word_set!(GO_CODE, "test build run vet generate");
word_set!(
    DOTNET_NETWORK,
    "restore add publish tool nuget workload new"
);
word_set!(DOTNET_CODE, "build test run watch msbuild");
word_set!(
    UV_NETWORK,
    "add remove sync lock pip tool python self publish init export venv tree cache"
);
word_set!(
    DOCKER_FLOOR,
    "run exec pull push build buildx compose login logout cp rm rmi kill stop create start ",
    "restart system volume network commit load save import export prune container image swarm ",
    "service stack"
);
word_set!(
    PYTHON_NETWORK_MODULES,
    "pip ensurepip pipx http.server ftplib smtpd xmlrpc.server webbrowser uv"
);
word_set!(
    INLINE_LONG,
    "--eval --print --command --execute --exec --expression"
);
word_set!(
    GIT_NO_ARG_GLOBALS,
    "--no-pager -p -P --paginate --no-replace-objects --literal-pathspecs --glob-pathspecs ",
    "--noglob-pathspecs --icase-pathspecs --no-optional-locks --version --help -h"
);
word_set!(
    GIT_REPO_GLOBALS,
    "--git-dir --work-tree --exec-path --super-prefix --bare --attr-source --namespace"
);
word_set!(
    GIT_READONLY,
    "status diff log show rev-parse ls-files blame annotate describe shortlog ls-tree cat-file ",
    "rev-list name-rev merge-base show-ref count-objects check-ignore grep for-each-ref ",
    "diff-tree diff-files diff-index whatchanged cherry version"
);
word_set!(
    GIT_NETWORK,
    "push fetch pull clone ls-remote submodule send-email svn lfs daemon http-fetch http-push ",
    "fetch-pack send-pack upload-pack receive-pack imap-send request-pull"
);
word_set!(
    GIT_REMOTE_NETWORK,
    "add set-url update remove rm rename prune set-head set-branches"
);
word_set!(
    GIT_DESTRUCTIVE,
    "prune filter-branch filter-repo update-ref replace fast-import"
);
word_set!(
    GIT_LAUNCHERS,
    "difftool mergetool gui instaweb web--browse citool"
);
word_set!(ASSIGNING_BUILTINS, "export declare typeset readonly local");

const GIT_BANNED_READ_OPTIONS: [&str; 4] =
    ["--output", "--ext-diff", "--open-files-in-pager", "--pager"];
const TAR_EXEC_LONGS: [&str; 7] = [
    "--to-command",
    "--checkpoint-action",
    "--use-compress-program",
    "--rsh-command",
    "--rmt-command",
    "--info-script",
    "--new-volume-script",
];
const DISGUISED_PROGRAMS: [&str; 1] = ["git"];
const FIND_EXEC_OPTIONS: [&str; 4] = ["-exec", "-execdir", "-ok", "-okdir"];
const KEY_SUFFIXES: [&str; 8] = ["pem", "key", "p12", "pfx", "ppk", "kdbx", "keystore", "jks"];

/// The Bash tool ends a command at its time limit by killing the process group of the shell.
/// `timeout` puts its command in a group of its own, so a long one lives on.
pub const MAX_TIMEOUT_WRAPPER_SECONDS: f64 = 300.0;

fn inline_letters(family: &str) -> &'static str {
    match family {
        "python" => "c",
        "perl" => "eE",
        "ruby" => "e",
        "php" => "rRBE",
        "lua" => "e",
        "node" => "ep",
        "shell" => "c",
        "rscript" => "e",
        "julia" => "eE",
        "groovy" => "e",
        "r" => "e",
        "elixir" => "e",
        "erl" => "e",
        "ghc" => "e",
        _ => "",
    }
}

fn value_options(family: &str) -> &'static [&'static str] {
    match family {
        "python" => &["-W", "-X"],
        "node" => &[
            "-r",
            "--require",
            "--import",
            "--loader",
            "--experimental-loader",
        ],
        "perl" => &["-I"],
        "ruby" => &["-I", "-r", "-C", "-F", "-E"],
        "php" => &["-d", "-c"],
        "lua" => &["-l"],
        "shell" => &["-o", "-O", "+o", "+O", "--rcfile", "--init-file"],
        _ => &[],
    }
}

fn other_interpreter(program: &str) -> Option<&'static str> {
    Some(match program {
        "julia" => "julia",
        "groovy" => "groovy",
        "r" => "r",
        "elixir" => "elixir",
        "erl" => "erl",
        "ghc" | "runghc" | "ghci" => "ghc",
        _ => return None,
    })
}

/// `node -v` prints the version, but `python -v` and `bash -v` are verbose mode.
fn short_version(family: &str) -> Option<&'static str> {
    match family {
        "node" | "ruby" | "perl" | "php" | "lua" => Some("-v"),
        "python" => Some("-VV"),
        _ => None,
    }
}

static PYTHON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:(?:python|pypy)(?:[0-9]+(?:\.[0-9]+)*[dt]?)?|py)$").unwrap());
static ENV_EXEC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:PATH|IFS|ENV|BASH_ENV|CDPATH|SHELLOPTS|BASHOPTS|PS4|PROMPT_COMMAND|LD_[A-Z_]+",
        r"|DYLD_[A-Z_]+|GIT_(?:CONFIG[A-Z_]*|DIR|WORK_TREE|EXEC_PATH|SSH[A-Z_]*|ASKPASS|EXTERNAL_DIFF",
        r"|PROXY_COMMAND|EDITOR|SEQUENCE_EDITOR|NAMESPACE|INDEX_FILE|OBJECT_DIRECTORY",
        r"|ALTERNATE_OBJECT_DIRECTORIES|TEMPLATE_DIR|ATTR_[A-Z_]+|SUPER_PREFIX))$"
    ))
    .unwrap()
});
static ENV_LOAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:HOME|SHELL|XDG_[A-Z_]+|GIT_[A-Z_]+|RIPGREP_CONFIG_PATH|PAGER|MANPAGER|EDITOR|VISUAL",
        r"|BROWSER|LESSOPEN|LESSCLOSE|TERMINFO[A-Z_]*|GCONV_PATH|NLSPATH|LOCPATH|PYTHON[A-Z_]*",
        r"|NODE_[A-Z_]+|NPM_[A-Z_]+|PERL5?[A-Z]*|RUBY[A-Z_]*|LUA_[A-Z_]+|[A-Z_]*JAVA[A-Z_]*",
        r"|CLASSPATH|SSH_[A-Z_]+|GPG_[A-Z_]+|ZDOTDIR|BASH_[A-Z_]*|MALLOC_[A-Z_]+|GLIBC_TUNABLES)$"
    ))
    .unwrap()
});
/// `date MMDDhhmm[[CC]YY][.ss]` sets the clock. `\d` is any decimal digit, as in Python.
static DATE_SET: LazyLock<Regex> = LazyLock::new(|| {
    let d = pyuni::re_digit();
    Regex::new(&format!(
        r"^[{d}]{{8}}(?:[{d}]{{2}}|[{d}]{{4}})?(?:\.[{d}]{{2}})?\n?\z"
    ))
    .unwrap()
});
static DURATION: LazyLock<Regex> = LazyLock::new(|| {
    let d = pyuni::re_digit();
    Regex::new(&format!(r"^([{d}]+(?:\.[{d}]*)?|\.[{d}]+)([smhd]?)\n?\z")).unwrap()
});
static SIGNED_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    let d = pyuni::re_digit();
    Regex::new(&format!(r"^[+-][{d}]+\n?\z")).unwrap()
});
static NICE_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    let d = pyuni::re_digit();
    Regex::new(&format!(r"^-[{d}]+\n?\z")).unwrap()
});
static GLOB_RUNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]?|[*?]").unwrap());
static GLOB_FIRST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*?\[]").unwrap());
static GLOB_GROUPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]!^][^\]]*)\]").unwrap());
static GLOB_BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]?").unwrap());

/// Names that the protected set knows, to test a glob against: the sorted names, then the
/// sorted shell start files. The order picks which hit a glob reports first.
static GLOB_PROBES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let names: BTreeSet<&str> = words(concat!(
        ".env .env.local .envrc .ssh .aws .gnupg .kube .git .pi .pi-python .gitmodules ",
        ".netrc _netrc .npmrc .pypirc .yarnrc .pgpass .git-credentials .htpasswd .docker ",
        ".azure .oci .config id_rsa id_dsa id_ecdsa id_ed25519 id_rsa.pub credentials ",
        "kubeconfig authorized_keys known_hosts .bash_history terraform.tfstate ",
        ".zycode"
    ))
    .into_iter()
    .collect();
    let shell: BTreeSet<&str> = SHELL_START.into_iter().collect();
    names.into_iter().chain(shell).collect()
});

/// What a program on the read-only list may not be given.
struct ReadOnly {
    banned_shorts: &'static str,
    banned_longs: &'static [&'static str],
    banned_raw: &'static [&'static str],
    max_positional: Option<usize>,
    /// A glob that starts with `*`, `?` or `[` can expand to a file whose name is an option.
    glob_inject: bool,
}

const OPEN: ReadOnly = ReadOnly {
    banned_shorts: "",
    banned_longs: &[],
    banned_raw: &[],
    max_positional: None,
    glob_inject: true,
};

fn readonly_spec(program: &str) -> Option<ReadOnly> {
    Some(match program {
        "ls" | "cat" | "head" | "grep" | "pwd" | "echo" | "printf" | "which" | "type" | "stat"
        | "diff" | "cut" | "tr" | "df" | "realpath" | "readlink" | "dirname" | "basename"
        | "whoami" | "uname" | "id" | "sleep" | "seq" | "true" | "false" | "nproc"
        | "sha256sum" | "md5sum" | "cd" | "pushd" => OPEN,
        "tail" => ReadOnly {
            banned_shorts: "fF",
            banned_longs: &["--follow"],
            glob_inject: false,
            ..OPEN
        },
        "wc" | "du" => ReadOnly {
            banned_longs: &["--files0-from"],
            glob_inject: false,
            ..OPEN
        },
        "rg" => ReadOnly {
            banned_longs: &["--pre", "--hostname-bin"],
            ..OPEN
        },
        "find" => ReadOnly {
            banned_raw: &[
                "-exec",
                "-execdir",
                "-ok",
                "-okdir",
                "-delete",
                "-fprint",
                "-fprint0",
                "-fprintf",
                "-fls",
                "-files0-from",
            ],
            ..OPEN
        },
        "file" => ReadOnly {
            banned_shorts: "Cm",
            banned_longs: &["--compile", "--magic-file"],
            ..OPEN
        },
        "sort" => ReadOnly {
            banned_shorts: "o",
            banned_longs: &["--output", "--compress-program", "--files0-from"],
            ..OPEN
        },
        "uniq" => ReadOnly {
            max_positional: Some(1),
            ..OPEN
        },
        "date" => ReadOnly {
            banned_shorts: "s",
            banned_longs: &["--set"],
            ..OPEN
        },
        "tree" => ReadOnly {
            banned_shorts: "o",
            ..OPEN
        },
        "hostname" => ReadOnly {
            banned_shorts: "bF",
            banned_longs: &["--boot", "--file"],
            max_positional: Some(0),
            ..OPEN
        },
        _ => return None,
    })
}

/// The arguments of a program: options and positional words.
struct Args {
    raw: Vec<String>,
    longs: BTreeSet<String>,
    shorts: BTreeSet<char>,
    pos: Vec<String>,
    /// A positional word is a glob: it may be many words.
    glob_pos: bool,
    /// A glob before `--` may expand to an option.
    lead_glob: bool,
}

impl Args {
    fn of(words: &[Word]) -> Args {
        let mut args = Args {
            raw: Vec::new(),
            longs: BTreeSet::new(),
            shorts: BTreeSet::new(),
            pos: Vec::new(),
            glob_pos: false,
            lead_glob: false,
        };
        let mut after_dashes = false;
        for word in words {
            let text = &word.text;
            if after_dashes || !text.starts_with('-') || text == "-" {
                args.pos.push(text.clone());
                if word.glob {
                    args.glob_pos = true;
                    args.lead_glob =
                        args.lead_glob || (!after_dashes && text.starts_with(['*', '?', '[']));
                }
            } else if text == "--" {
                after_dashes = true;
            } else {
                args.raw.push(text.clone());
                args.lead_glob = args.lead_glob || word.glob;
                if text.starts_with("--") {
                    args.longs
                        .insert(text.split('=').next().unwrap_or("").to_string());
                } else {
                    args.shorts.extend(text.chars().skip(1));
                }
            }
        }
        args
    }

    fn first_pos(&self) -> &str {
        self.pos.first().map_or("", String::as_str)
    }
}

/// What the analysis has found so far.
struct State<'e, 'a> {
    env: &'e Env<'a>,
    cwds: Vec<String>,
    proven: bool,
    project_code: bool,
    seen_command: bool,
    /// A `cd` or `pushd` was read: `$PWD` no longer names the start folder.
    moved: bool,
    op_after: String,
    fallback: Option<Vec<String>>,
    /// The id of the first rule that found a way out of the limits of the Bash tool.
    escape: Option<&'static str>,
    /// Why the model may not decide this call (D-07): the kind of the first barred form.
    barred: Option<&'static str>,
}

fn unique(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

impl State<'_, '_> {
    fn bar(&mut self, kind: &'static str) {
        self.proven = false;
        if self.barred.is_none() {
            self.barred = Some(kind);
        }
    }

    fn add_cwd(&mut self, new: Vec<String>) -> R<()> {
        if self.op_after == "&&" {
            if self.fallback.is_none() {
                self.fallback = Some(self.cwds.clone());
            }
            self.cwds = unique(new);
            Ok(())
        } else {
            self.merge(new)
        }
    }

    fn merge(&mut self, new: Vec<String>) -> R<()> {
        let merged = unique(self.cwds.iter().cloned().chain(new));
        if merged.len() > MAX_CWD_CANDIDATES {
            return floor(Reason::Unclear, "bash.unclear.cwd_tracking");
        }
        self.cwds = merged;
        Ok(())
    }

    /// The end of a `&&` chain: a failed `cd` in it leaves the old folder possible.
    fn settle(&mut self) -> R<()> {
        if self.op_after != "&&"
            && let Some(fallback) = self.fallback.take()
        {
            return self.merge(fallback);
        }
        Ok(())
    }
}

/// `_program`: the last name of the word, in lower case, without a Windows program suffix.
fn program_name(text: &str) -> String {
    let name = pyuni::lower(text.rsplit(['\\', '/']).next().unwrap_or(""));
    for suffix in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
        if let Some(stem) = name.strip_suffix(suffix) {
            return stem.to_string();
        }
    }
    name
}

fn looks_like_path(text: &str) -> bool {
    let mut chars = text.chars();
    let drive = chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.next() == Some(':');
    text.contains('/')
        || text.contains('\\')
        || text == "."
        || text == ".."
        || text.starts_with('~')
        || text.starts_with('.')
        || drive
}

fn glob_prefix(text: &str) -> &str {
    let cut = text.find(['*', '?', '[']).unwrap_or(text.len());
    let prefix = &text[..cut];
    match prefix.rfind(['/', '\\']) {
        Some(sep) => &prefix[..=sep],
        None => "",
    }
}

/// The path of a word of a command, as the host reads it, before links are followed.
fn joined(text: &str, cwd: &str, env: &Env) -> R<String> {
    let text = env.host_path(text)?;
    Ok(if env.f.isabs(&text) {
        text
    } else {
        env.f.join2(cwd, &text)
    })
}

fn resolve(text: &str, cwd: &str, env: &Env) -> R<String> {
    Ok(env.fs.realpath(&joined(text, cwd, env)?))
}

/// Whether the glob `comp` spells part of a key suffix and can match a name that ends in it.
fn glob_reaches_key(comp: &str) -> bool {
    let pattern = pyuni::lower(comp);
    let runs: Vec<&str> = GLOB_RUNS
        .split(&pattern)
        .filter(|run| run.chars().count() >= 3)
        .collect();
    let first = GLOB_FIRST.split(&pattern).next().unwrap_or("");
    let mut stems: Vec<String> = vec!["x".into(), format!("{first}x")];
    for caps in GLOB_GROUPS.captures_iter(&pattern) {
        stems.push(caps[1].chars().next().map(String::from).unwrap_or_default());
    }
    let glob = Glob::new(&pattern);
    KEY_SUFFIXES.iter().any(|suffix| {
        let dotted = format!(".{suffix}");
        runs.iter()
            .any(|run| dotted.contains(run) || run.contains(&dotted))
            && stems
                .iter()
                .any(|stem| glob.matches(&format!("{stem}{dotted}")))
    })
}

/// Whether the glob component `pattern` may match `name` (a protected name to test).
fn glob_can_match(pattern: &str, name: &str, shell: bool) -> bool {
    if shell && name.starts_with('.') && pattern.starts_with(['*', '?']) {
        return false;
    }
    let literals = GLOB_BRACKETS
        .replace_all(pattern, "[")
        .chars()
        .filter(|c| *c != '*' && *c != '?')
        .count();
    if literals < 2 {
        return false;
    }
    fnmatchcase(name, pattern)
}

/// A floor when a glob can reach `..` or a protected name that it does not spell out.
fn glob_floor(text: &str, st: &State, shell: bool) -> R<()> {
    let env = st.env;
    let f = env.f;
    if text.split(['\\', '/']).any(|part| part == "..") {
        return floor(Reason::OutsideProject, "path.glob_dotdot");
    }
    let prefix = glob_prefix(text);
    let comps: Vec<&str> = text[prefix.len()..]
        .split(['\\', '/'])
        .filter(|comp| !comp.is_empty())
        .collect();
    for comp in &comps {
        if has_glob(comp) && comp.starts_with(['.', '[']) && fnmatchcase("..", comp) {
            return floor(Reason::OutsideProject, "path.glob_dotdot");
        }
    }
    let plain: Vec<&str> = comps
        .iter()
        .map(|comp| if has_glob(comp) { "x" } else { comp })
        .collect();
    let base_text = if prefix.is_empty() { "." } else { prefix };
    for cwd in &st.cwds {
        let base = resolve(base_text, cwd, env)?;
        let mut hit = env.protected_hit(&f.join(&base, &plain));
        for (index, comp) in comps.iter().enumerate() {
            if hit.is_some() {
                break;
            }
            if !has_glob(comp) {
                continue;
            }
            let parent = f.join(&base, &plain[..index]);
            let rest = &plain[index + 1..];
            let probes = GLOB_PROBES
                .iter()
                .copied()
                .chain(env.glob_names.iter().map(String::as_str));
            for name in probes {
                if glob_can_match(comp, name, shell) {
                    hit = env.protected_hit(&f.join2(&parent, name));
                    if hit.is_none() && !rest.is_empty() {
                        let mut tail = vec![name];
                        tail.extend_from_slice(rest);
                        hit = env.protected_hit(&f.join(&parent, &tail));
                    }
                    if hit.is_some() {
                        break;
                    }
                }
            }
            if hit.is_none() && glob_reaches_key(comp) {
                hit = env.protected_hit(&f.join2(&parent, "x.pem"));
            }
        }
        if let Some((reason, rule_id)) = hit {
            return floor(reason, rule_id);
        }
    }
    Ok(())
}

/// Paths that a short-option word may carry (`-fPATH`; `-nfPATH` in a cluster).
fn attached_values(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut values: Vec<String> = vec![chars.iter().skip(2).collect()];
    for k in 3..chars.len() {
        if chars[k] == '/' || chars[k] == '\\' {
            values.push(chars[k..].iter().collect());
            break;
        }
    }
    values
        .into_iter()
        .filter(|value| !value.trim_matches(['/', '\\']).is_empty())
        .collect()
}

fn check_path(text: &str, glob: bool, st: &mut State, force: bool, leading: bool) -> R<()> {
    let env = st.env;
    if text.is_empty() || DEV_OK.contains(&text) {
        return Ok(());
    }
    if DEV_ENDLESS.contains(&text) {
        st.bar("endless_device");
        return Ok(());
    }
    if text.starts_with("/dev/tcp/") || text.starts_with("/dev/udp/") {
        return floor(Reason::Network, "bash.network.dev_tcp");
    }
    let mut text = text;
    let mut leading = leading;
    if glob {
        glob_floor(text, st, true)?;
        text = glob_prefix(text);
        if text.is_empty() {
            text = ".";
        }
        leading = false;
    }
    // `cp notes.txt AGENTS.md` makes the file: an instruction file counts before it is there.
    if force || looks_like_path(text) || (leading && is_instruction_file(text)) {
        for cwd in &st.cwds {
            env.path_floor(&resolve(text, cwd, env)?, leading)?;
        }
        return Ok(());
    }
    if text.chars().count() > 255 || pyuni::has_space(text) {
        return Ok(());
    }
    for cwd in &st.cwds {
        // A plain name can still be a symbolic link that leaves the project.
        let candidate = env.f.join2(cwd, text);
        if env.fs.lexists(&candidate) {
            env.path_floor(&env.fs.realpath(&candidate), leading)?;
        }
    }
    Ok(())
}

fn check_word(word: &Word, st: &mut State, force: bool, leading: bool) -> R<()> {
    let text = &word.text;
    if !force && text.starts_with('-') {
        if let Some((_, value)) = text.split_once('=') {
            check_path(value, word.glob, st, force, leading)?;
        } else if !text.starts_with("--") {
            for value in attached_values(text) {
                check_path(&value, word.glob, st, force, leading)?;
            }
        }
        return Ok(());
    }
    check_path(text, word.glob, st, force, leading)
}

#[derive(PartialEq)]
enum Kind {
    Inline,
    Stdin,
    Module,
    File,
    Version,
}

impl Kind {
    fn as_str(&self) -> &'static str {
        match self {
            Kind::Inline => "inline",
            Kind::Stdin => "stdin",
            Kind::Module => "module",
            Kind::File => "file",
            Kind::Version => "version",
        }
    }
}

/// What an interpreter is asked to run, with a detail (the module, the option, the file).
fn interp_kind(family: &str, args: &[Word]) -> (Kind, String) {
    let letters = inline_letters(family);
    let value_options = value_options(family);
    let mut index = 0;
    while index < args.len() {
        let text = args[index].text.as_str();
        if value_options.contains(&text) {
            index += 2;
            continue;
        }
        if text == "--" {
            index += 1;
            break;
        }
        if text == "-" {
            return (Kind::Stdin, String::new());
        }
        if text.starts_with("--") {
            if INLINE_LONG.contains(text.split('=').next().unwrap_or("")) {
                return (Kind::Inline, text.to_string());
            }
            if VERSION_FLAGS.contains(text) {
                return (Kind::Version, text.to_string());
            }
            index += 1;
            continue;
        }
        if text.starts_with('-') {
            if VERSION_FLAGS.contains(text) {
                return (Kind::Version, text.to_string());
            }
            if text.chars().skip(1).any(|c| letters.contains(c)) {
                return (Kind::Inline, text.to_string());
            }
            // A cluster of short options: the first option that takes a value ends it.
            let chars: Vec<char> = text.chars().collect();
            let mut step = 1;
            for position in 1..chars.len() {
                let tail: String = chars[position + 1..].iter().collect();
                if family == "python" && chars[position] == 'm' {
                    let module = if tail.is_empty() {
                        args.get(index + 1)
                            .map_or(String::new(), |w| w.text.clone())
                    } else {
                        tail
                    };
                    return (Kind::Module, module);
                }
                if value_options.contains(&format!("-{}", chars[position]).as_str()) {
                    step = if tail.is_empty() { 2 } else { 1 };
                    break;
                }
            }
            index += step;
            continue;
        }
        return (Kind::File, text.to_string());
    }
    if index < args.len() {
        return (Kind::File, args[index].text.clone());
    }
    (Kind::Stdin, String::new())
}

/// A floor for an assignment `NAME=value` that changes what a program loads or runs.
fn env_assign_floor(assign: &str, strict_only: bool) -> R<()> {
    let (name, value) = assign.split_once('=').unwrap_or((assign, ""));
    let name = name.trim_end_matches('+');
    if ENV_EXEC.is_match(name) || (!strict_only && ENV_LOAD.is_match(name)) {
        return floor(Reason::HiddenCommand, "bash.hidden.env_assign");
    }
    if (name.starts_with("LC_") || name == "LANG" || name == "LANGUAGE") && value.contains('/') {
        return floor(Reason::HiddenCommand, "bash.hidden.env_assign");
    }
    Ok(())
}

fn duration_seconds(text: &str) -> Option<f64> {
    let caps = DURATION.captures(text)?;
    let unit = match &caps[2] {
        "" | "s" => 1.0,
        "m" => 60.0,
        "h" => 3600.0,
        "d" => 86400.0,
        _ => return None,
    };
    Some(pyuni::decimal_number(&caps[1])? * unit)
}

/// Note a `timeout` that lets its command run longer than the limit of the Bash tool.
fn timeout_escape(duration: &str, kill_after: &[String], st: &mut State) -> R<()> {
    let Some(seconds) = duration_seconds(duration) else {
        return floor(Reason::Unclear, "bash.unclear.wrapper_option");
    };
    let mut longest = seconds;
    for text in kill_after {
        let Some(extra) = duration_seconds(text) else {
            return floor(Reason::Unclear, "bash.unclear.wrapper_option");
        };
        longest += extra;
    }
    if (seconds == 0.0 || longest > MAX_TIMEOUT_WRAPPER_SECONDS) && st.escape.is_none() {
        st.escape = Some("bash.persistence.timeout");
    }
    Ok(())
}

fn strip_dashes(rest: &[Word]) -> &[Word] {
    match rest.first() {
        Some(word) if word.text == "--" => &rest[1..],
        _ => rest,
    }
}

/// Strip wrappers (`env`, `timeout`, `xargs` ...) down to the program that really runs. Returns
/// the words from that program on, and whether its arguments are partly unknown (`xargs`).
fn unwrap(words: Vec<Word>, st: &mut State) -> R<(Vec<Word>, bool)> {
    let mut words = words;
    let mut dynamic = false;
    for _ in 0..MAX_WRAPPER_DEPTH {
        let program = program_name(&words[0].text);
        let mut rest: Vec<Word> = words[1..].to_vec();
        match program.as_str() {
            "env" => {
                let mut index = 0;
                while index < rest.len() {
                    let text = rest[index].text.as_str();
                    if text == "-u" || text == "--unset" {
                        index += 2;
                    } else if [
                        "-i",
                        "-0",
                        "-v",
                        "--ignore-environment",
                        "--null",
                        "--debug",
                        "--",
                    ]
                    .contains(&text)
                    {
                        index += 1;
                    } else if text.starts_with('-') {
                        return floor(Reason::Unclear, "bash.unclear.wrapper_option");
                    } else if is_assign(text) {
                        env_assign_floor(text, false)?;
                        index += 1;
                    } else {
                        break;
                    }
                }
                rest = rest.get(index..).map_or_else(Vec::new, <[Word]>::to_vec);
                if rest.is_empty() {
                    return floor(Reason::Secrets, "bash.secrets.env_dump");
                }
            }
            "command" => {
                if rest
                    .first()
                    .is_some_and(|w| w.text == "-v" || w.text == "-V")
                {
                    let mut out = vec![Word::plain("type")];
                    out.extend_from_slice(&rest[1..]);
                    return Ok((out, dynamic));
                }
                if rest.first().is_some_and(|w| w.text == "-p") {
                    rest.remove(0);
                }
                rest = strip_dashes(&rest).to_vec();
                if rest.is_empty() {
                    return Ok((words, dynamic));
                }
            }
            "builtin" | "exec" | "nohup" | "setsid" | "time" => {
                if program == "setsid" && st.escape.is_none() {
                    st.escape = Some("bash.persistence.setsid");
                }
                rest = strip_dashes(&rest).to_vec();
                if program == "time" && rest.first().is_some_and(|w| w.text == "-p") {
                    rest.remove(0);
                }
                if rest.first().is_some_and(|w| w.text.starts_with('-')) {
                    return floor(Reason::Unclear, "bash.unclear.wrapper_option");
                }
                if rest.is_empty() {
                    return Ok((words, dynamic));
                }
            }
            "nice" => {
                if rest.len() >= 2 && rest[0].text == "-n" {
                    rest.drain(..2);
                } else if rest.first().is_some_and(|w| {
                    NICE_NUMBER.is_match(&w.text) || w.text.starts_with("--adjustment=")
                }) {
                    rest.remove(0);
                }
                if rest.first().is_none_or(|w| w.text.starts_with('-')) {
                    return floor(Reason::Unclear, "bash.unclear.wrapper_option");
                }
            }
            "timeout" => {
                let mut index = 0;
                let mut foreground = false;
                let mut kill_after: Vec<String> = Vec::new();
                while index < rest.len() && rest[index].text.starts_with('-') {
                    let text = rest[index].text.as_str();
                    if ["-s", "-k", "--signal", "--kill-after"].contains(&text) {
                        if (text == "-k" || text == "--kill-after") && index + 1 < rest.len() {
                            kill_after.push(rest[index + 1].text.clone());
                        }
                        index += 2;
                    } else if ["--preserve-status", "--foreground", "-v", "--verbose"]
                        .contains(&text)
                        || text.starts_with("--signal=")
                        || text.starts_with("--kill-after=")
                    {
                        foreground = foreground || text == "--foreground";
                        if let Some(value) = text.strip_prefix("--kill-after=") {
                            kill_after.push(value.to_string());
                        }
                        index += 1;
                    } else {
                        return floor(Reason::Unclear, "bash.unclear.wrapper_option");
                    }
                }
                let limit = rest.get(index).map(|w| w.text.clone());
                rest = rest
                    .get(index + 1..)
                    .map_or_else(Vec::new, <[Word]>::to_vec);
                rest = strip_dashes(&rest).to_vec();
                if rest.is_empty() {
                    return floor(Reason::Unclear, "bash.unclear.wrapper_option");
                }
                if !foreground {
                    timeout_escape(limit.as_deref().unwrap_or(""), &kill_after, st)?;
                }
            }
            "stdbuf" => {
                let mut index = 0;
                while index < rest.len()
                    && ["-i", "-o", "-e"]
                        .iter()
                        .any(|flag| rest[index].text.starts_with(flag))
                {
                    let text = rest[index].text.as_str();
                    index += if text == "-i" || text == "-o" || text == "-e" {
                        2
                    } else {
                        1
                    };
                }
                rest = rest.get(index..).map_or_else(Vec::new, <[Word]>::to_vec);
                rest = strip_dashes(&rest).to_vec();
                if rest.is_empty() {
                    return floor(Reason::Unclear, "bash.unclear.wrapper_option");
                }
            }
            "uv" | "bundle"
                if rest.first().is_some_and(|w| {
                    (program == "uv" && w.text == "run")
                        || (program == "bundle" && w.text == "exec")
                }) =>
            {
                // `uv run` and `bundle exec` first sync the environment and read project files,
                // so the call is never read-only. The inner command is looked at like any other.
                let inner = &rest[1..];
                let mut index = 0;
                while index < inner.len() && inner[index].text.starts_with('-') {
                    let text = inner[index].text.as_str();
                    if text == "--" {
                        index += 1;
                        break;
                    }
                    if program == "uv" && UV_RUN_FLAGS.contains(text) {
                        index += 1;
                    } else {
                        return floor(Reason::Unclear, "bash.unclear.wrapper_option");
                    }
                }
                if index >= inner.len() {
                    return Ok((words, dynamic));
                }
                st.proven = false;
                st.project_code = true;
                rest = inner[index..].to_vec();
            }
            "xargs" => {
                dynamic = true;
                let mut index = 0;
                while index < rest.len() && rest[index].text.starts_with('-') {
                    let text = rest[index].text.as_str();
                    if text == "--" {
                        index += 1;
                        break;
                    }
                    if ["-I", "-n", "-P", "-L", "-d", "-E", "-s", "-a"].contains(&text) {
                        if text == "-a" && index + 1 < rest.len() {
                            let file = rest[index + 1].clone();
                            check_word(&file, st, true, false)?;
                        }
                        index += 2;
                    } else if xargs_attached(text)
                        || [
                            "-0",
                            "-t",
                            "-r",
                            "-p",
                            "-x",
                            "--null",
                            "--verbose",
                            "--no-run-if-empty",
                        ]
                        .contains(&text)
                    {
                        index += 1;
                    } else {
                        return floor(Reason::Unclear, "bash.unclear.wrapper_option");
                    }
                }
                rest = rest.get(index..).map_or_else(Vec::new, <[Word]>::to_vec);
                if rest.is_empty() {
                    rest = vec![Word::plain("echo")];
                }
            }
            _ => return Ok((words, dynamic)),
        }
        words = rest;
    }
    floor(Reason::Unclear, "bash.unclear.wrapper_depth")
}

/// `^-[InPLdEs]\S`: an option of `xargs` with its value in the same word.
fn xargs_attached(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next() == Some('-')
        && chars.next().is_some_and(|c| "InPLdEs".contains(c))
        && chars.next().is_some_and(|c| !pyuni::is_space(c))
}

/// A floor when `git` starts outside the project or in a folder that looks like a bare repo.
fn git_repo_guard(chdirs: &[Word], st: &mut State) -> R<()> {
    let env = st.env;
    let f = env.f;
    let mut target: Option<String> = None;
    for word in chdirs {
        target = Some(match target {
            Some(t) if !f.isabs(&word.text) => f.join2(&t, &word.text),
            _ => word.text.clone(),
        });
    }
    if let Some(target) = &target {
        check_path(target, chdirs.iter().any(|w| w.glob), st, true, false)?;
    }
    for cwd in &st.cwds {
        let mut folder = match &target {
            Some(target) => resolve(target, cwd, env)?,
            None => cwd.clone(),
        };
        loop {
            if env.fs.lexists(&f.join2(&folder, ".git")) {
                break;
            }
            if ["HEAD", "objects", "refs"]
                .iter()
                .all(|n| env.fs.lexists(&f.join2(&folder, n)))
            {
                return floor(Reason::HiddenCommand, "bash.hidden.git_bare_repo");
            }
            let parent = f.dirname(&folder);
            if parent == folder {
                break;
            }
            folder = parent;
        }
    }
    Ok(())
}

/// A floor for a git argument that reaches a protected path in a form other than a plain path
/// (`HEAD:.env`, `:path`, a pathspec glob in quotes).
fn git_spec_floor(word: &Word, st: &mut State) -> R<()> {
    let text = word.text.as_str();
    if text.starts_with('-') || text.starts_with(":/") || text.contains("://") {
        return Ok(());
    }
    if has_glob(text) && !word.glob {
        glob_floor(text, st, false)?;
    }
    if !text.contains(':') {
        return Ok(());
    }
    let parts: Vec<&str> = text.split([':', ')']).skip(1).collect();
    if parts.len() > MAX_GIT_SPEC_PARTS {
        return floor(Reason::Unclear, "bash.unclear.git_spec");
    }
    for part in parts {
        let mut part = part;
        if has_glob(part) {
            glob_floor(part, st, false)?;
            part = glob_prefix(part);
            if part.is_empty() {
                part = ".";
            }
        }
        check_path(part, false, st, true, false)?;
    }
    Ok(())
}

/// Whether the long option `option` is, or may be read as, one of the `banned` options: GNU
/// programs and git take any prefix that fits one option only.
fn long_hit(option: &str, banned: &[&str]) -> bool {
    option.chars().count() > 2 && banned.iter().any(|name| name.starts_with(option))
}

/// Rules for `git`: whether the call is proven read-only.
fn git(args: &[Word], st: &mut State) -> R<bool> {
    let mut index = 0;
    let mut chdirs: Vec<Word> = Vec::new();
    while index < args.len() {
        let text = args[index].text.as_str();
        if GIT_NO_ARG_GLOBALS.contains(text) {
            index += 1;
        } else if text == "-C" {
            if index + 1 >= args.len() {
                return floor(Reason::Unclear, "bash.unclear.git_option");
            }
            chdirs.push(args[index + 1].clone());
            index += 2;
        } else if text == "-c" || text.starts_with("-c") || text.starts_with("--config-env") {
            return floor(Reason::HiddenCommand, "bash.hidden.git_config_option");
        } else if GIT_REPO_GLOBALS.contains(text.split('=').next().unwrap_or("")) {
            return floor(Reason::HiddenCommand, "bash.hidden.git_repo_option");
        } else if text.starts_with('-') {
            return floor(Reason::Unclear, "bash.unclear.git_option");
        } else {
            break;
        }
    }
    if index >= args.len() {
        return Ok(!args.is_empty()
            && args
                .iter()
                .all(|a| ["--version", "--help", "-h"].contains(&a.text.as_str())));
    }
    let sub = args[index].text.as_str();
    let tail = &args[index + 1..];
    let opts = Args::of(tail);
    let mut flags: BTreeSet<String> = opts.longs.clone();
    flags.extend(opts.shorts.iter().map(|c| format!("-{c}")));
    let has = |names: &[&str]| {
        flags.iter().any(|flag| {
            names.iter().any(|name| {
                flag == name
                    || (flag.starts_with("--") && long_hit(flag, std::slice::from_ref(name)))
            })
        })
    };
    let first = opts.first_pos();

    if sub != "version" {
        git_repo_guard(&chdirs, st)?;
        // The `config` of the repository can name programs that git runs even for `status`.
        st.project_code = true;
    }
    if GIT_LAUNCHERS.contains(sub) {
        return floor(Reason::HiddenCommand, "bash.hidden.git_launcher");
    }
    if GIT_NETWORK.contains(sub) {
        return floor(Reason::Network, "bash.network.git");
    }
    if sub == "remote" && !opts.pos.is_empty() && GIT_REMOTE_NETWORK.contains(first) {
        return floor(Reason::Network, "bash.network.git_remote");
    }
    if sub.starts_with("credential") {
        return floor(Reason::Secrets, "bash.secrets.git_credential");
    }
    if GIT_DESTRUCTIVE.contains(sub) {
        return floor(Reason::Destructive, "bash.destructive.git_history");
    }
    if sub == "reset" && has(&["--hard", "--merge", "--keep"]) {
        return floor(Reason::Destructive, "bash.destructive.git_reset_hard");
    }
    if sub == "clean" && !has(&["--dry-run", "-n"]) {
        return floor(Reason::Destructive, "bash.destructive.git_clean");
    }
    if sub == "checkout"
        && (tail.iter().any(|w| w.text == "--")
            || opts.pos.iter().any(|p| p == ".")
            || has(&["--force", "-f", "-B", "--ours", "--theirs"]))
    {
        return floor(Reason::Destructive, "bash.destructive.git_checkout");
    }
    if sub == "switch" && has(&["--force", "-f", "--discard-changes", "-C", "--force-create"]) {
        return floor(Reason::Destructive, "bash.destructive.git_switch");
    }
    if sub == "restore" && (!has(&["--staged", "-S"]) || has(&["--worktree", "-W"])) {
        return floor(Reason::Destructive, "bash.destructive.git_restore");
    }
    if sub == "stash" && (first == "drop" || first == "clear") && !opts.pos.is_empty() {
        return floor(Reason::Destructive, "bash.destructive.git_stash");
    }
    if sub == "branch" && (opts.shorts.contains(&'D') || has(&["--force", "-f", "-M"])) {
        return floor(Reason::Destructive, "bash.destructive.git_branch");
    }
    if sub == "tag" && has(&["--delete", "-d", "--force", "-f"]) {
        return floor(Reason::Destructive, "bash.destructive.git_tag");
    }
    if sub == "reflog" && (first == "expire" || first == "delete") && !opts.pos.is_empty() {
        return floor(Reason::Destructive, "bash.destructive.git_reflog");
    }
    if sub == "gc" && has(&["--prune"]) {
        return floor(Reason::Destructive, "bash.destructive.git_gc");
    }
    if sub == "rm" && has(&["--force", "-f"]) {
        return floor(Reason::Destructive, "bash.destructive.git_rm");
    }
    if sub == "worktree" && (first == "remove" || first == "prune") && !opts.pos.is_empty() {
        return floor(Reason::Destructive, "bash.destructive.git_worktree");
    }
    for word in tail {
        git_spec_floor(word, st)?;
    }
    if sub == "config" {
        let reading = has(&[
            "--get",
            "--get-all",
            "--get-regexp",
            "--list",
            "-l",
            "--show-origin",
        ]);
        let scope = has(&["--global", "--system", "--file", "-f", "--worktree"]);
        let writes = has(&[
            "--add",
            "--unset",
            "--unset-all",
            "--edit",
            "-e",
            "--replace-all",
        ]) || has(&["--rename-section", "--remove-section"]);
        if scope || writes || (!reading && opts.pos.len() >= 2) {
            return floor(Reason::ProtectedPath, "bash.protected.git_config");
        }
        return Ok(false);
    }
    if GIT_READONLY.contains(sub) {
        let mut banned: Vec<&str> = GIT_BANNED_READ_OPTIONS.to_vec();
        banned.push("-O");
        if has(&banned) {
            st.bar("git_option");
            return Ok(false);
        }
        if opts.lead_glob {
            st.bar("lead_glob");
            return Ok(false);
        }
        return Ok(true);
    }
    if sub == "branch" {
        let listing = has(&["--list", "-l"]);
        let mutating = has(&[
            "-d",
            "-m",
            "-c",
            "-C",
            "-u",
            "--set-upstream-to",
            "--unset-upstream",
            "--edit-description",
            "--move",
            "--copy",
            "--delete",
        ]);
        return Ok(!mutating && (listing || opts.pos.is_empty()));
    }
    Ok(false)
}

/// The kind (`BARRED_KINDS`) of what `args` give a program of the read-only list that the rules
/// know to be dangerous for it.
fn forbidden_form(program: &str, spec: &ReadOnly, args: &Args) -> Option<&'static str> {
    if args.shorts.iter().any(|c| spec.banned_shorts.contains(*c))
        || args
            .longs
            .iter()
            .any(|option| long_hit(option, spec.banned_longs))
        || args
            .raw
            .iter()
            .any(|raw| spec.banned_raw.contains(&raw.as_str()))
    {
        return Some("option");
    }
    if spec.glob_inject && args.lead_glob {
        let guarded = !spec.banned_shorts.is_empty()
            || !spec.banned_longs.is_empty()
            || !spec.banned_raw.is_empty();
        if guarded {
            return Some("lead_glob");
        }
    }
    if let Some(max) = spec.max_positional
        && (args.pos.len() > max || args.glob_pos)
    {
        return Some("operand");
    }
    if program == "date" && args.pos.iter().any(|item| DATE_SET.is_match(item)) {
        return Some("operand");
    }
    None
}

fn readonly_ok(program: &str, args: &Args, st: &mut State) -> bool {
    let Some(spec) = readonly_spec(program) else {
        return false;
    };
    if let Some(kind) = forbidden_form(program, &spec, args) {
        st.bar(kind);
        return false;
    }
    true
}

/// The floor and the allow rules for one program with its arguments.
fn program_rules(words: &[Word], dynamic: bool, st: &mut State, depth: usize) -> R<()> {
    let env = st.env;
    let text = words[0].text.as_str();
    let program = program_name(text);
    let program = program.as_str();
    let args_words = &words[1..];
    let args = Args::of(args_words);
    if text.is_empty() || pyuni::has_space(text) || text.chars().any(|c| (c as u32) < 32) {
        return floor(Reason::Unclear, "bash.unclear.program_name");
    }
    if !text.is_ascii() {
        return floor(Reason::HiddenCommand, "bash.hidden.non_ascii_program");
    }
    if RESERVED.contains(program) {
        return floor(Reason::Unclear, "bash.unclear.compound");
    }

    let mut project_path_program = false;
    if text.contains('/') || text.contains('\\') {
        let slashed = text.replace('\\', "/");
        let directory = slashed
            .rsplit_once('/')
            .map_or(slashed.as_str(), |(dir, _)| dir);
        let directory = if directory.is_empty() { "/" } else { directory };
        if !SYSTEM_BIN_DIRS.contains(directory) {
            for cwd in &st.cwds {
                env.path_floor(&resolve(text, cwd, env)?, false)?;
            }
            project_path_program = true;
            if readonly_spec(program).is_some() || DISGUISED_PROGRAMS.contains(&program) {
                // `./git status` is a file of the project that is called `git`.
                st.bar("disguise");
            }
        }
    }

    if PRIVILEGE.contains(program) {
        return floor(Reason::Privilege, "bash.privilege");
    }
    if HIDDEN_PROGRAMS.contains(program) || LAUNCHERS.contains(program) {
        return floor(Reason::HiddenCommand, "bash.hidden.program");
    }
    if program == "printf" && args.shorts.contains(&'v') {
        return floor(Reason::HiddenCommand, "bash.hidden.printf_v");
    }

    let family: Option<&str> = other_interpreter(program).or_else(|| {
        if PYTHON.is_match(program) {
            Some("python")
        } else if ["perl", "ruby", "php", "lua", "rscript"].contains(&program) {
            Some(match program {
                "perl" => "perl",
                "ruby" => "ruby",
                "php" => "php",
                "lua" => "lua",
                _ => "rscript",
            })
        } else if program == "node" || program == "nodejs" {
            Some("node")
        } else if SHELLS.contains(program) {
            Some("shell")
        } else {
            None
        }
    });

    // A version flag alone asks the program for nothing but its version.
    let version_flag = args_words.len() == 1
        && (VERSION_FLAGS.contains(args_words[0].text.as_str())
            || family.and_then(short_version) == Some(args_words[0].text.as_str()));
    if version_flag
        && !project_path_program
        && !DESTRUCTIVE.contains(program)
        && !program.starts_with("mkfs")
    {
        if family.is_none() && readonly_spec(program).is_none() && !VERSION_PURE.contains(program) {
            st.project_code = true;
            st.bar("version_flag");
        }
        return Ok(());
    }

    if let Some(family) = family {
        let (kind, detail) = interp_kind(family, args_words);
        if kind == Kind::Inline || kind == Kind::Stdin {
            return floor(
                Reason::HiddenCommand,
                format!("bash.hidden.{family}_{}", kind.as_str()),
            );
        }
        if kind == Kind::Module && PYTHON_NETWORK_MODULES.contains(detail.as_str()) {
            return floor(Reason::Network, "bash.network.python_module");
        }
        if kind == Kind::Version && !project_path_program {
            return Ok(());
        }
        st.project_code = true;
        st.proven = false;
        for word in args_words {
            check_word(word, st, false, false)?;
        }
        return Ok(());
    }

    if DESTRUCTIVE.contains(program) || program.starts_with("mkfs") {
        return floor(Reason::Destructive, "bash.destructive.program");
    }
    if program == "chmod" && (args.shorts.contains(&'R') || args.longs.contains("--recursive")) {
        return floor(Reason::Destructive, "bash.destructive.chmod_recursive");
    }
    if NETWORK.contains(program) {
        return floor(Reason::Network, "bash.network.program");
    }
    if PACKAGE_MANAGERS.contains(program)
        && !(args
            .pos
            .first()
            .is_some_and(|p| PACKAGE_QUERY_SUBS.contains(p.as_str())))
    {
        return floor(Reason::Network, "bash.network.package_manager");
    }
    if (program == "docker" || program == "podman")
        && args
            .pos
            .first()
            .is_some_and(|p| DOCKER_FLOOR.contains(p.as_str()))
    {
        return floor(Reason::Network, "bash.network.container");
    }
    if SECRET_PROGRAMS.contains(program) {
        return floor(Reason::Secrets, "bash.secrets.program");
    }
    if program == "history" {
        return floor(Reason::Secrets, "bash.secrets.history");
    }
    if ["set", "export", "declare", "typeset", "compgen"].contains(&program) {
        let dumping = match program {
            "set" => args.pos.is_empty(),
            "compgen" => args.shorts.contains(&'e'),
            _ => args.pos.is_empty() || args.shorts.contains(&'p'),
        };
        if dumping {
            return floor(Reason::Secrets, "bash.secrets.env_dump");
        }
    }
    if ASSIGNING_BUILTINS.contains(program) {
        for word in args_words {
            if is_assign(&word.text) {
                env_assign_floor(&word.text, true)?;
            }
        }
    }
    if program == "tar"
        && (args
            .longs
            .iter()
            .any(|option| long_hit(option, &TAR_EXEC_LONGS))
            || args.shorts.contains(&'I')
            || args.shorts.contains(&'F')
            || (!args.pos.is_empty()
                && !args_words[0].text.starts_with('-')
                && args.pos[0].contains(['I', 'F'])))
    {
        return floor(Reason::HiddenCommand, "bash.hidden.tar_exec");
    }

    let sub = args.first_pos();
    if SCRIPT_RUNNERS.contains(program) {
        if NPM_NETWORK.contains(sub) {
            return floor(Reason::Network, "bash.network.package_manager");
        }
        st.project_code = true;
        st.proven = false;
    } else if program == "cargo" {
        if CARGO_NETWORK.contains(sub) {
            return floor(Reason::Network, "bash.network.package_manager");
        }
        st.project_code = CARGO_CODE.contains(sub) || st.project_code;
    } else if program == "go" {
        if GO_NETWORK.contains(sub) {
            return floor(Reason::Network, "bash.network.package_manager");
        }
        st.project_code = GO_CODE.contains(sub) || st.project_code;
    } else if program == "dotnet" {
        if DOTNET_NETWORK.contains(sub) {
            return floor(Reason::Network, "bash.network.package_manager");
        }
        st.project_code = DOTNET_CODE.contains(sub) || st.project_code;
    } else if program == "uv" {
        if UV_NETWORK.contains(sub) {
            return floor(Reason::Network, "bash.network.package_manager");
        }
        st.project_code = sub == "run" || st.project_code;
    } else if program == "bundle" {
        if ["install", "update", "add", "remove", "lock"].contains(&sub) {
            return floor(Reason::Network, "bash.network.package_manager");
        }
        st.project_code = sub == "exec" || st.project_code;
    } else if program == "pdd-kit" {
        // `pdd-kit update` and `pdd-kit tool <backend> install` download programs, as
        // `cargo install` does.
        if sub == "update"
            || (sub == "tool"
                && args
                    .pos
                    .get(2)
                    .is_some_and(|p| PDD_KIT_TOOL_NETWORK.contains(p.as_str())))
        {
            return floor(Reason::Network, "bash.network.package_manager");
        }
    } else if PROJECT_CODE.contains(program) {
        st.project_code = true;
    }
    if project_path_program {
        st.project_code = true;
    }

    // A file of the project that is called `git` or `find` is not git or find.
    let proven = if program == "git" {
        git(args_words, st)?
    } else if program == "find" {
        find(args_words, st, depth)?
    } else if program == "cd" || program == "pushd" {
        cd(args_words, st, program)?
    } else if !project_path_program {
        readonly_ok(program, &args, st)
    } else {
        false
    };

    if program != "cd" && program != "pushd" {
        for word in args_words {
            check_word(word, st, false, !proven)?;
        }
    }
    if !proven || dynamic {
        st.proven = false;
    }
    Ok(())
}

fn find(args_words: &[Word], st: &mut State, depth: usize) -> R<bool> {
    if args_words.iter().any(|w| w.text == "-delete") {
        return floor(Reason::Destructive, "bash.destructive.find_delete");
    }
    let mut own: Vec<Word> = Vec::new();
    let mut clauses = 0;
    let mut index = 0;
    while index < args_words.len() {
        let word = &args_words[index];
        index += 1;
        if !FIND_EXEC_OPTIONS.contains(&word.text.as_str()) {
            own.push(word.clone());
            continue;
        }
        // `find` ends a command at `;`, or at `+` when `{}` comes right before it.
        let mut inner: Vec<Word> = Vec::new();
        while index < args_words.len() {
            let follower = &args_words[index];
            index += 1;
            if follower.text == ";"
                || (follower.text == "+" && inner.last().is_none_or(|w| w.text == "{}"))
            {
                break;
            }
            inner.push(follower.clone());
        }
        if inner.is_empty() {
            return floor(Reason::Unclear, "bash.unclear.find_exec");
        }
        if depth >= MAX_WRAPPER_DEPTH {
            return floor(Reason::Unclear, "bash.unclear.wrapper_depth");
        }
        let (unwrapped, _) = unwrap(inner, st)?;
        program_rules(&unwrapped, true, st, depth + 1)?;
        clauses += 1;
    }
    let proven = readonly_ok("find", &Args::of(&own), st);
    Ok(proven && clauses == 0)
}

fn cd(args_words: &[Word], st: &mut State, program: &str) -> R<bool> {
    let env = st.env;
    // `pushd +1` and `pushd -n dir` change the folder stack, not (or not to `dir`) the folder.
    if args_words.iter().any(|w| SIGNED_NUMBER.is_match(&w.text))
        || (program == "pushd" && args_words.iter().any(|w| w.text == "-n"))
    {
        return floor(Reason::Unclear, "bash.unclear.cd");
    }
    let positional: Vec<&Word> = args_words
        .iter()
        .filter(|w| !w.text.starts_with('-') || w.text == "-")
        .collect();
    if positional.len() > 1 {
        return floor(Reason::Unclear, "bash.unclear.cd");
    }
    let home_word;
    let target: &Word = match positional.first() {
        None => {
            home_word = Word::plain(&env.home);
            &home_word
        }
        Some(word) if word.text == "-" => return floor(Reason::Unclear, "bash.unclear.cd"),
        Some(word) => word,
    };
    if target.glob {
        return floor(Reason::Unclear, "bash.unclear.cd");
    }
    let mut new: Vec<String> = Vec::new();
    for cwd in &st.cwds {
        let joined = joined(&target.text, cwd, env)?;
        let real = env.fs.realpath(&joined);
        env.path_floor(&real, false)?;
        // `cd` follows a symbolic link in its own way: the tracker refuses a link here.
        if env.key(&real) != env.key(&env.f.normpath(&joined)) {
            return floor(Reason::Unclear, "bash.unclear.cd_symlink");
        }
        new.push(real);
    }
    st.add_cwd(new)?;
    st.moved = true;
    Ok(true)
}

fn analyze_simple(simple: Simple, st: &mut State) -> R<()> {
    st.op_after = simple.op_after.clone();
    if simple.op_after == "&" && st.escape.is_none() {
        st.escape = Some("bash.persistence.background");
    }
    analyze_words(simple, st)?;
    st.settle()
}

fn analyze_words(simple: Simple, st: &mut State) -> R<()> {
    st.seen_command = true;
    if st.moved {
        let targets = simple.redirects.iter().filter_map(|r| r.target.as_ref());
        if simple.words.iter().chain(targets).any(|word| word.pwd) {
            // The lexer put the start folder in place of $PWD; after a `cd` it is another one.
            return floor(Reason::Unclear, "bash.unclear.pwd_after_cd");
        }
    }
    for redirect in &simple.redirects {
        if let Some(target) = &redirect.target {
            check_word(target, st, true, redirect.op != "<")?;
            if redirect.op != "<" && !DEV_OK.contains(&target.text.as_str()) {
                st.proven = false;
            }
        }
    }
    for assign in &simple.assigns {
        env_assign_floor(assign, true)?;
    }
    if !simple.assigns.is_empty() {
        st.proven = false;
    }
    if simple.words.is_empty() {
        st.proven = false;
        return Ok(());
    }
    let (words, dynamic) = unwrap(simple.words, st)?;
    program_rules(&words, dynamic, st, 0)
}

fn analyze(command: &str, st: &mut State) -> R<()> {
    let simples = parse(lex(command, st.env)?)?;
    for simple in simples {
        analyze_simple(simple, st)?;
    }
    Ok(())
}

/// The answer of the rules for a `bash` call.
pub(crate) fn decide_bash(call: &ToolCall, env: &Env) -> RuleDecision {
    let Some(Value::String(command)) = call.input.get("command") else {
        return ask(Reason::Unclear, "bash.unclear.no_command");
    };
    if command.len() > MAX_COMMAND_BYTES {
        return ask(Reason::TooLarge, "bash.too_large");
    }
    if command
        .chars()
        .any(|c| pyuni::is_format(c) || (pyuni::is_control(c) && c != '\t' && c != '\n'))
    {
        return ask(Reason::HiddenCommand, "bash.hidden.control_char");
    }
    let mut st = State {
        env,
        cwds: vec![env.cwd.clone()],
        proven: true,
        project_code: false,
        seen_command: false,
        moved: false,
        op_after: String::new(),
        fallback: None,
        escape: None,
        barred: None,
    };
    if let Err(hit) = analyze(command, &mut st) {
        return ask(hit.reason, hit.rule_id);
    }
    if !st.seen_command {
        return ask(Reason::Unclear, "bash.unclear.empty");
    }
    if let Some(escape) = st.escape {
        return ask(Reason::Persistence, escape);
    }
    if st.project_code && !env.ctx.project_trusted {
        return ask(Reason::UntrustedProjectCode, "bash.untrusted_project_code");
    }
    if st.proven {
        return allow(Reason::ReadOnlyCommand, "allow.bash.read_only");
    }
    if let Some(kind) = st.barred {
        return ask(Reason::Unclear, format!("bash.barred.{kind}"));
    }
    if may_hold_comment(command) {
        return ask(Reason::Comment, "bash.comment");
    }
    RuleDecision {
        outcome: Outcome::Judge,
        by: crate::rules::By::Rule,
        reason: Reason::Unclear,
        rule_id: "bash.not_proven".into(),
    }
}
