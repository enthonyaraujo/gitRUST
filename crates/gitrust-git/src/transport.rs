use std::{
    ffi::{OsStr, OsString},
    fmt, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use gitrust_core::remotes::{Auth, Credential, RemoteNotice};
use url::Url;

use crate::{GitError, ssh_prompt};

/// A credential-free Git endpoint with a supported transport.
#[derive(Clone, Eq, PartialEq)]
pub struct RemoteEndpoint {
    value: String,
    ssh: Option<SshTarget>,
}

#[derive(Clone, Eq, PartialEq)]
struct SshTarget {
    host: String,
    port: Option<u16>,
    path: String,
}

impl fmt::Debug for RemoteEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RemoteEndpoint(<private URL>)")
    }
}

impl RemoteEndpoint {
    /// Validate an HTTPS, SSH URL or SCP-like SSH address.
    ///
    /// # Errors
    /// Rejects user information on HTTPS, passwords, and unsupported schemes or syntax.
    pub fn new(value: &str) -> Result<Self, GitError> {
        let invalid = || GitError::InvalidArgument("remote endpoint");
        if value.is_empty()
            || value.len() > 4096
            || value
                .bytes()
                .any(|b| b <= b' ' || b == 127 || b"\\?#".contains(&b))
        {
            return Err(invalid());
        }
        let ssh = if let Some((scheme, remainder)) = value.split_once("://") {
            let url = Url::parse(value).map_err(|_| invalid())?;
            let host = url.host_str().ok_or_else(invalid)?;
            if url.password().is_some() || url.path().is_empty() || url.path() == "/" {
                return Err(invalid());
            }
            match scheme {
                "https"
                    if !remainder
                        .split('/')
                        .next()
                        .is_some_and(|authority| authority.contains('@')) =>
                {
                    None
                }
                "ssh" => {
                    let host = host.trim_start_matches('[').trim_end_matches(']');
                    Some(SshTarget {
                        host: ssh_host(url.username(), host)?,
                        port: url.port(),
                        path: ssh_path(url.path())?,
                    })
                }
                _ => return Err(invalid()),
            }
        } else {
            let (authority, path) = value.split_once(':').ok_or_else(invalid)?;
            let (user, host) = authority.split_once('@').ok_or_else(invalid)?;
            if user.is_empty() || host.contains(':') {
                return Err(invalid());
            }
            Some(SshTarget {
                host: ssh_host(user, host)?,
                port: None,
                path: ssh_path(path)?,
            })
        };
        Ok(Self {
            value: value.to_owned(),
            ssh,
        })
    }

    /// Validated, credential-free endpoint used in Git arguments.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.value
    }

    /// Whether this endpoint uses OpenSSH.
    #[must_use]
    pub const fn is_ssh(&self) -> bool {
        self.ssh.is_some()
    }

    /// Derive a directory suggestion from the endpoint path.
    #[must_use]
    pub fn directory(&self) -> Option<&str> {
        self.value
            .rsplit(['/', ':'])
            .next()
            .map(|name| name.strip_suffix(".git").unwrap_or(name))
            .filter(|name| {
                !name.is_empty()
                    && *name != "."
                    && *name != ".."
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
    }
}

fn ssh_host(user: &str, host: &str) -> Result<String, GitError> {
    if (!user.is_empty()
        && (user.starts_with('-')
            || !user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))))
        || host.is_empty()
        || host.starts_with('-')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:-".contains(&b))
    {
        return Err(GitError::InvalidArgument("SSH host"));
    }
    Ok(if user.is_empty() {
        host.to_owned()
    } else {
        format!("{user}@{host}")
    })
}

fn ssh_path(path: &str) -> Result<String, GitError> {
    if path.is_empty()
        || path.starts_with('-')
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
    {
        return Err(GitError::InvalidArgument("SSH repository path"));
    }
    Ok(path.to_owned())
}

pub(crate) struct Network {
    pub(crate) protocol: &'static str,
    pub(crate) env: Vec<(&'static str, OsString)>,
    pub(crate) options: Vec<OsString>,
    pub(crate) http_auth: Option<zeroize::Zeroizing<String>>,
    ssh_launcher: Option<tempfile::TempDir>,
    ssh_prompt: Option<ssh_prompt::Broker>,
    ssh_nonce: Option<zeroize::Zeroizing<String>>,
}

impl Network {
    pub(crate) fn prepare(
        endpoint: &RemoteEndpoint,
        auth: &Auth,
        bridge: Option<&Path>,
    ) -> Result<Self, GitError> {
        let ssh = endpoint.is_ssh();
        let protocol = if ssh { "ssh" } else { "https" };
        let mut network = Self {
            protocol,
            env: Vec::new(),
            options: Vec::new(),
            http_auth: None,
            ssh_launcher: None,
            ssh_prompt: None,
            ssh_nonce: None,
        };
        network.option(format!("protocol.{protocol}.allow=always"));
        for setting in [
            "credential.helper=",
            "http.sslVerify=true",
            "http.followRedirects=false",
            "http.extraHeader=",
            "maintenance.auto=false",
            "gc.auto=0",
            "fetch.recurseSubmodules=false",
            "push.recurseSubmodules=no",
        ] {
            network.option(setting);
        }
        if ssh {
            network.ssh(endpoint, auth, bridge)?;
        } else {
            network.https(endpoint, auth)?;
        }
        Ok(network)
    }

    fn option(&mut self, option: impl Into<OsString>) {
        self.options.push("-c".into());
        self.options.push(option.into());
    }

    fn https(&mut self, endpoint: &RemoteEndpoint, auth: &Auth) -> Result<(), GitError> {
        if let Some(ca) = &auth.ca {
            // Schannel normally ignores custom bundles in favor of the system store.
            self.option("http.schannelUseSSLCAInfo=true");
            self.env
                .push(("GIT_SSL_CAINFO", regular(ca)?.into_os_string()));
        }
        match &auth.credential {
            Credential::Anonymous => {}
            Credential::MemoryCache | Credential::SecretService => {
                self.credential_helper(matches!(auth.credential, Credential::MemoryCache))?;
            }
            Credential::LinkedAccount => {
                return Err(GitError::Remote(RemoteNotice::Authentication));
            }
            Credential::ScopedToken {
                method,
                endpoint: approved,
                secret,
            } => {
                if auth.ca.is_some() || approved != endpoint.as_str() {
                    return Err(GitError::Remote(RemoteNotice::Authentication));
                }
                match method {
                    gitrust_core::github::AuthMethod::Device
                    | gitrust_core::github::AuthMethod::Pat => {
                        self.basic_auth(endpoint, "x-access-token", secret)?;
                    }
                    gitrust_core::github::AuthMethod::Browser => {
                        self.basic_auth(endpoint, secret, "x-oauth-basic")?;
                    }
                }
            }
            Credential::Password { user, secret } => self.basic_auth(endpoint, user, secret)?,
        }
        Ok(())
    }

    fn basic_auth(
        &mut self,
        endpoint: &RemoteEndpoint,
        user: &str,
        secret: &str,
    ) -> Result<(), GitError> {
        if user.is_empty()
            || user.contains(':')
            || secret.is_empty()
            || user.len() + secret.len() > 8192
            || user.chars().chain(secret.chars()).any(char::is_control)
        {
            return Err(GitError::InvalidArgument("HTTPS credentials"));
        }
        // Git receives only the variable name in argv. Redirects remain disabled.
        let value = zeroize::Zeroizing::new(format!("{user}:{secret}"));
        let encoded = zeroize::Zeroizing::new(base64(value.as_bytes()));
        self.http_auth = Some(zeroize::Zeroizing::new(format!(
            "Authorization: Basic {}",
            encoded.as_str()
        )));
        let origin = Url::parse(endpoint.as_str())
            .map_err(|_| GitError::InvalidArgument("remote endpoint"))?
            .origin()
            .ascii_serialization();
        self.options
            .push(format!("--config-env=http.{origin}/.extraHeader=GITRUST_HTTP_AUTH").into());
        Ok(())
    }

    fn credential_helper(&mut self, memory: bool) -> Result<(), GitError> {
        let (name, executable) =
            credential_helper(memory).ok_or(GitError::Remote(RemoteNotice::Authentication))?;
        // Git dispatches this constant subcommand using its executable directory and a
        // PATH containing only verified system locations. Repository config cannot select it.
        self.option(format!("credential.helper={name}"));
        if let Some(directory) = executable.parent() {
            self.env.push(("PATH", directory.as_os_str().to_owned()));
        }
        #[cfg(windows)]
        self.env.extend([
            ("NoDefaultCurrentDirectoryInExePath", "1".into()),
            ("GCM_INTERACTIVE", "Never".into()),
            ("GCM_CREDENTIAL_STORE", "wincredman".into()),
        ]);
        for key in [
            "HOME",
            "USERPROFILE",
            "LOCALAPPDATA",
            "APPDATA",
            "XDG_RUNTIME_DIR",
        ] {
            if let Some(value) =
                std::env::var_os(key).filter(|value| Path::new(value).is_absolute())
            {
                self.env.push((key, value));
            }
        }
        if name == "libsecret"
            && let Some(bus) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS")
        {
            self.env.push(("DBUS_SESSION_BUS_ADDRESS", bus));
        }
        Ok(())
    }

    pub(crate) fn set_local_secrets(&self, command: &mut Command) {
        if let Some(nonce) = &self.ssh_nonce {
            command.env(ssh_prompt::NONCE, nonce.as_str());
        }
    }

    fn ssh(
        &mut self,
        endpoint: &RemoteEndpoint,
        auth: &Auth,
        bridge: Option<&Path>,
    ) -> Result<(), GitError> {
        if !matches!(auth.credential, Credential::Anonymous) || auth.ca.is_some() {
            return Err(GitError::InvalidArgument(
                "HTTPS authentication on SSH endpoint",
            ));
        }
        let bridge = regular(bridge.ok_or(GitError::UnsupportedRepositoryFeature(
            "native SSH bridge unavailable",
        ))?)?;
        if openssh().is_none() {
            return Err(GitError::UnsupportedRepositoryFeature(
                "OpenSSH unavailable",
            ));
        }
        let launcher = self.ssh_launcher(&bridge)?;
        self.env.extend([
            ("GIT_SSH", launcher.as_os_str().to_owned()),
            ("GIT_SSH_VARIANT", "ssh".into()),
            ("GITRUST_SSH_ENDPOINT", endpoint.as_str().into()),
        ]);
        for (key, path) in [
            ("GITRUST_SSH_KNOWN_HOSTS", &auth.known_hosts),
            ("GITRUST_SSH_IDENTITY", &auth.identity),
        ] {
            if let Some(path) = path {
                self.env.push((key, regular(path)?.into_os_string()));
            }
        }
        if let Some(socket) = agent_socket() {
            self.env.push(("SSH_AUTH_SOCK", socket));
        }
        if let (Some(target), Some(interaction)) = (&endpoint.ssh, &auth.ssh_interaction) {
            let host = target.port.map_or_else(
                || target.host.clone(),
                |port| format!("{} (port {port})", target.host),
            );
            let (broker, port, nonce) =
                ssh_prompt::Broker::start(host, interaction.clone(), auth.identity.is_some())
                    .map_err(GitError::io)?;
            let askpass = launcher.with_file_name(SSH_ASKPASS);
            link_launcher(&bridge, &askpass)?;
            self.env.extend([
                ("GITRUST_SSH_ASKPASS", askpass.into_os_string()),
                (ssh_prompt::PORT, port.to_string().into()),
            ]);
            self.ssh_prompt = Some(broker);
            self.ssh_nonce = Some(nonce);
        }
        Ok(())
    }

    fn ssh_launcher(&mut self, bridge: &Path) -> Result<PathBuf, GitError> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("gitrust-ssh-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir().map_err(GitError::io)?;
        let launcher = directory.path().join(SSH_LAUNCHER);
        link_launcher(bridge, &launcher)?;
        self.ssh_launcher = Some(directory);
        Ok(launcher)
    }
}

fn link_launcher(bridge: &Path, launcher: &Path) -> Result<(), GitError> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(bridge, launcher).map_err(GitError::io);
    #[cfg(not(unix))]
    fs::copy(bridge, launcher).map(|_| ()).map_err(GitError::io)
}

#[cfg(windows)]
fn windows_system_tools(variable: &str, path: &str) -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os(variable)?);
    if !root.is_absolute() {
        return None;
    }
    let root = fs::canonicalize(root).ok()?;
    let executable = fs::canonicalize(root.join(path)).ok()?;
    (executable.starts_with(root) && executable.is_file()).then_some(executable)
}

fn openssh() -> Option<PathBuf> {
    #[cfg(windows)]
    return windows_system_tools("SystemRoot", "System32/OpenSSH/ssh.exe")
        .or_else(|| windows_system_tools("ProgramFiles", "Git/usr/bin/ssh.exe"));
    #[cfg(not(windows))]
    {
        let path = PathBuf::from("/usr/bin/ssh");
        system_executable(&path).then_some(path)
    }
}

fn credential_helper(memory: bool) -> Option<(&'static str, PathBuf)> {
    #[cfg(windows)]
    {
        if memory {
            return None;
        }
        ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .into_iter()
            .find_map(|root| {
                windows_system_tools(root, "Git/mingw64/bin/git-credential-manager.exe").or_else(
                    || windows_system_tools(root, "Git/mingw32/bin/git-credential-manager.exe"),
                )
            })
            .map(|path| ("manager", path))
    }
    #[cfg(not(windows))]
    {
        let name = if memory {
            "cache"
        } else if cfg!(target_os = "macos") {
            "osxkeychain"
        } else {
            "libsecret"
        };
        [
            "/usr/libexec/git-core",
            "/usr/lib/git-core",
            "/usr/bin",
            "/Library/Developer/CommandLineTools/usr/bin",
            "/Applications/Xcode.app/Contents/Developer/usr/bin",
            "/usr/local/bin",
        ]
        .into_iter()
        .map(|prefix| PathBuf::from(format!("{prefix}/git-credential-{name}")))
        .find(|candidate| system_executable(candidate))
        .map(|candidate| (name, candidate))
    }
}

#[cfg(not(windows))]
fn system_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        fs::canonicalize(path).is_ok_and(|resolved| {
            resolved.is_file()
                && fs::metadata(&resolved).is_ok_and(|meta| meta.mode() & 0o111 != 0)
                && resolved.ancestors().all(|part| {
                    fs::metadata(part)
                        .is_ok_and(|metadata| metadata.uid() == 0 && metadata.mode() & 0o022 == 0)
                })
        })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

fn agent_socket() -> Option<OsString> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        std::env::var_os("SSH_AUTH_SOCK").filter(|socket| {
            Path::new(socket).is_absolute()
                && fs::metadata(socket).is_ok_and(|data| data.file_type().is_socket())
        })
    }
    #[cfg(not(unix))]
    None
}

fn regular(path: &Path) -> Result<PathBuf, GitError> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(GitError::InvalidArgument("authentication path"));
    }
    let path = fs::canonicalize(path).map_err(GitError::io)?;
    if !path.is_file() {
        return Err(GitError::InvalidArgument("authentication path"));
    }
    Ok(path)
}

/// Run the private SSH entrypoint of the native application.
/// Returns None when the regular application should start.
#[must_use]
pub fn ssh_bridge() -> Option<ExitCode> {
    let mut args = std::env::args_os();
    let program = args.next()?;
    let basename = Path::new(&program).file_name();
    if basename == Some(OsStr::new(SSH_ASKPASS)) {
        return Some(
            args.next()
                .and_then(|value| value.into_string().ok())
                .map_or(ExitCode::FAILURE, |prompt| ssh_prompt::askpass(&prompt)),
        );
    }
    if basename != Some(OsStr::new(SSH_LAUNCHER))
        && args.next().as_deref() != Some(OsStr::new(SSH_BRIDGE_FLAG))
    {
        return None;
    }
    let result = std::env::var("GITRUST_SSH_ENDPOINT")
        .ok()
        .as_deref()
        .and_then(|endpoint| RemoteEndpoint::new(endpoint).ok())
        .and_then(|endpoint| endpoint.ssh)
        .and_then(|target| execute_ssh(&target, args.last().as_deref()));
    Some(result.unwrap_or(ExitCode::FAILURE))
}

const SSH_BRIDGE_FLAG: &str = "--internal-ssh-bridge";
#[cfg(not(windows))]
const SSH_LAUNCHER: &str = "gitrust-ssh-launcher";
#[cfg(windows)]
const SSH_LAUNCHER: &str = "gitrust-ssh-launcher.exe";
#[cfg(not(windows))]
const SSH_ASKPASS: &str = "gitrust-ssh-askpass";
#[cfg(windows)]
const SSH_ASKPASS: &str = "gitrust-ssh-askpass.exe";

fn execute_ssh(target: &SshTarget, command: Option<&OsStr>) -> Option<ExitCode> {
    let service = ["git-upload-pack", "git-receive-pack"]
        .into_iter()
        .find(|service| command == Some(OsStr::new(&format!("{service} '{}'", target.path))))?;
    let mut command = Command::new(openssh()?);
    command.env_clear().env("LC_ALL", "C");
    #[cfg(windows)]
    for key in [
        "SystemRoot",
        "USERPROFILE",
        "ProgramData",
        "ProgramFiles",
        "ComSpec",
    ] {
        if let Some(value) = std::env::var_os(key).filter(|value| Path::new(value).is_absolute()) {
            command.env(key, value);
        }
    }
    if let Some(socket) = agent_socket() {
        command.env("SSH_AUTH_SOCK", socket);
    }
    if std::env::var_os("GIT_PROTOCOL").as_deref() == Some(OsStr::new("version=2")) {
        command.env("GIT_PROTOCOL", "version=2");
    }
    if let Some(askpass) = std::env::var_os("GITRUST_SSH_ASKPASS") {
        regular(Path::new(&askpass)).ok()?;
        // Preserve the entrypoint name when the file is a symlink.
        command.env("SSH_ASKPASS", askpass);
        command.env("SSH_ASKPASS_REQUIRE", "force");
        for key in [ssh_prompt::PORT, ssh_prompt::NONCE] {
            command.env(key, std::env::var_os(key)?);
        }
        command.args(["-o", "StrictHostKeyChecking=ask", "-o", "BatchMode=no"]);
    } else {
        command.args(["-o", "StrictHostKeyChecking=yes", "-o", "BatchMode=yes"]);
    }
    command.args([
        "-F",
        "none",
        "-o",
        "PasswordAuthentication=no",
        "-o",
        "KbdInteractiveAuthentication=no",
        "-o",
        "NumberOfPasswordPrompts=1",
        "-o",
        "FingerprintHash=sha256",
        "-o",
        "UpdateHostKeys=no",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "SendEnv=GIT_PROTOCOL",
    ]);
    if let Some(port) = target.port {
        command.arg("-p").arg(port.to_string());
    }
    if let Some(path) = std::env::var_os("GITRUST_SSH_KNOWN_HOSTS") {
        command.arg("-o").arg(host_file(Path::new(&path))?);
    }
    if let Some(path) = std::env::var_os("GITRUST_SSH_IDENTITY") {
        command.args(["-o", "IdentitiesOnly=yes"]);
        command.arg("-i").arg(regular(Path::new(&path)).ok()?);
    }
    command
        .args([OsStr::new("--"), OsStr::new(&target.host)])
        .arg(format!("{service} '{}'", target.path));
    let code = command.status().ok()?.code()?;
    u8::try_from(code).ok().map(ExitCode::from)
}

fn host_file(path: &Path) -> Option<OsString> {
    let path = regular(path).ok()?;
    #[cfg(windows)]
    let path = PathBuf::from(path.to_str()?.strip_prefix(r"\\?\")?.replace('\\', "/"));
    if path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .any(|&b| b < b' ' || b"%$~\\\"".contains(&b))
    {
        return None;
    }
    let mut option = OsString::from("UserKnownHostsFile=\"");
    option.push(path);
    option.push("\"");
    Some(option)
}

fn base64(bytes: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        text.push(char::from(CHARS[usize::from(a >> 2)]));
        text.push(char::from(CHARS[usize::from((a & 3) << 4 | b >> 4)]));
        text.push(if chunk.len() > 1 {
            char::from(CHARS[usize::from((b & 15) << 2 | c >> 6)])
        } else {
            '='
        });
        text.push(if chunk.len() > 2 {
            char::from(CHARS[usize::from(c & 63)])
        } else {
            '='
        });
    }
    text
}

pub(crate) fn network_notice(bytes: &[u8], writing: bool) -> RemoteNotice {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if text.contains("host identification has changed") {
        RemoteNotice::ChangedHostKey
    } else if text.contains("host key verification failed") || text.contains("no host key is known")
    {
        RemoteNotice::HostKey
    } else if text.contains("saml")
        || text.contains("single sign-on")
        || text.contains("x-github-sso: required")
    {
        RemoteNotice::SsoRequired
    } else if text.contains("certificate") || text.contains("ssl peer") {
        RemoteNotice::Certificate
    } else if text.contains("permission denied (publickey") {
        if agent_socket().is_none() {
            RemoteNotice::Agent
        } else {
            RemoteNotice::Authentication
        }
    } else if text.contains("stale info") {
        RemoteNotice::Stale
    } else if text.contains("non-fast-forward") || text.contains("fetch first") {
        RemoteNotice::NonFastForward
    } else if writing && (text.contains("returned error: 403") || text.contains("http 403")) {
        RemoteNotice::Rejected
    } else if [
        "authentication failed",
        "could not read username",
        "could not read password",
        "returned error: 401",
        "returned error: 403",
        "http 401",
        "http 403",
    ]
    .iter()
    .any(|cause| text.contains(cause))
    {
        RemoteNotice::Authentication
    } else if text.contains("[remote rejected]") || text.contains("pre-receive hook declined") {
        RemoteNotice::Rejected
    } else if [
        "resolve host",
        "could not resolve",
        "connection refused",
        "network is unreachable",
        "connection timed out",
    ]
    .iter()
    .any(|cause| text.contains(cause))
    {
        RemoteNotice::Offline
    } else if writing {
        RemoteNotice::Uncertain
    } else {
        RemoteNotice::Failed
    }
}

#[cfg(test)]
mod scoped_token_tests {
    use super::*;

    #[test]
    fn transport_errors_have_actionable_precedence() {
        for (writing, stderr, notice) in [
            (
                true,
                "remote: SAML SSO required; HTTP 403",
                RemoteNotice::SsoRequired,
            ),
            (
                true,
                "non-fast-forward; HTTP 403",
                RemoteNotice::NonFastForward,
            ),
            (true, "stale info", RemoteNotice::Stale),
            (true, "HTTP 403", RemoteNotice::Rejected),
            (false, "HTTP 403", RemoteNotice::Authentication),
            (false, "authentication failed", RemoteNotice::Authentication),
            (false, "host key verification failed", RemoteNotice::HostKey),
            (
                false,
                "REMOTE HOST IDENTIFICATION HAS CHANGED",
                RemoteNotice::ChangedHostKey,
            ),
            (false, "SSL certificate problem", RemoteNotice::Certificate),
            (false, "could not resolve host", RemoteNotice::Offline),
            (
                true,
                "unexpected transfer termination",
                RemoteNotice::Uncertain,
            ),
        ] {
            assert_eq!(
                network_notice(stderr.as_bytes(), writing),
                notice,
                "{stderr}"
            );
        }
    }

    #[test]
    fn browser_oauth_uses_token_as_basic_user_for_approved_git_endpoint() {
        let url = "https://github.com/example/test.git";
        let endpoint = RemoteEndpoint::new(url).expect("authorized HTTPS");
        let auth = Auth {
            credential: Credential::ScopedToken {
                method: gitrust_core::github::AuthMethod::Browser,
                endpoint: url.into(),
                secret: "fixture-oauth-token".into(),
            },
            ..Auth::default()
        };
        let prepared = Network::prepare(&endpoint, &auth, None).expect("scoped transport");
        let header = format!(
            "Authorization: Basic {}",
            base64(b"fixture-oauth-token:x-oauth-basic")
        );
        assert_eq!(
            prepared.http_auth.as_ref().map(|value| value.as_str()),
            Some(header.as_str())
        );
        assert!(!format!("{auth:?}").contains("fixture-oauth-token"));
        assert!(
            prepared
                .options
                .iter()
                .all(|value| !value.to_string_lossy().contains("fixture-oauth-token"))
        );
        assert!(
            Network::prepare(
                &RemoteEndpoint::new("https://github.com/example/other.git")
                    .expect("other repository"),
                &auth,
                None
            )
            .is_err()
        );
    }

    #[test]
    fn provider_header_is_scoped_and_its_value_never_enters_arguments() {
        let url = "https://github.com/example/test.git";
        let endpoint = RemoteEndpoint::new(url).expect("authorized HTTPS");
        let auth = Auth {
            credential: Credential::ScopedToken {
                method: gitrust_core::github::AuthMethod::Device,
                endpoint: url.into(),
                secret: "fixture-only".into(),
            },
            ..Auth::default()
        };
        let prepared = Network::prepare(&endpoint, &auth, None).expect("approved endpoint");
        assert!(
            prepared.options.iter().any(|value| value
                == "--config-env=http.https://github.com/.extraHeader=GITRUST_HTTP_AUTH")
        );
        assert!(
            prepared
                .options
                .iter()
                .all(|value| !value.to_string_lossy().contains("fixture-only"))
        );
        for different in [
            "https://example.invalid/test.git",
            "https://github.com/example/other.git",
        ] {
            let different = RemoteEndpoint::new(different).expect("valid HTTPS");
            assert!(matches!(
                Network::prepare(&different, &auth, None),
                Err(GitError::Remote(RemoteNotice::Authentication))
            ));
        }
    }
}
