use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use gitrust_core::remotes::{SshInteraction, SshPromptKind};
use zeroize::Zeroizing;

pub(super) const PORT: &str = "GITRUST_SSH_PROMPT_PORT";
pub(super) const NONCE: &str = "GITRUST_SSH_PROMPT_NONCE";
const INTERVAL: Duration = Duration::from_millis(25);
const SOCKET_TIMEOUT: Duration = Duration::from_secs(2);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) struct Broker {
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Broker {
    pub(super) fn start(
        host: String,
        interaction: SshInteraction,
        allow_passphrase: bool,
    ) -> io::Result<(Self, u16, Zeroizing<String>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let mut random = Zeroizing::new([0; 32]);
        getrandom::fill(random.as_mut()).map_err(io::Error::other)?;
        let mut nonce = Zeroizing::new(String::with_capacity(64));
        for byte in random.iter() {
            write!(nonce, "{byte:02x}").map_err(io::Error::other)?;
        }
        let expected = nonce.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = thread::Builder::new()
            .name("gitrust-ssh-prompt".into())
            .spawn(move || {
                let mut asked_host = false;
                let mut asked_key = false;
                while !stopped.load(Ordering::Acquire) {
                    let Ok((mut stream, _)) = listener.accept() else {
                        thread::sleep(INTERVAL);
                        continue;
                    };
                    let kind = read_request(&mut stream, &expected, &stopped);
                    let prompt = match kind {
                        Ok(Some(kind @ SshPromptKind::HostKey { .. }))
                            if !asked_host && !asked_key =>
                        {
                            asked_host = true;
                            kind
                        }
                        Ok(Some(SshPromptKind::Passphrase)) if allow_passphrase && !asked_key => {
                            asked_key = true;
                            SshPromptKind::Passphrase
                        }
                        _ => continue,
                    };
                    let confirm = matches!(prompt, SshPromptKind::HostKey { .. });
                    if let Some(answer) = interaction.ask(host.clone(), prompt, &stopped)
                        && !stopped.load(Ordering::Acquire)
                    {
                        let value = if confirm { "yes" } else { answer.as_str() };
                        if (1..=1000).contains(&value.len()) && !value.contains(['\0', '\r', '\n'])
                        {
                            let _ = stream.write_all(value.as_bytes());
                        }
                    }
                }
            })?;
        Ok((
            Self {
                stop,
                worker: Some(worker),
            },
            port,
            nonce,
        ))
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn read_request(
    stream: &mut TcpStream,
    expected: &str,
    stopped: &AtomicBool,
) -> io::Result<Option<SshPromptKind>> {
    // Honor the per-read deadline on platforms where accept inherits nonblocking mode.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(INTERVAL))?;
    stream.set_write_timeout(Some(SOCKET_TIMEOUT))?;
    let deadline = Instant::now() + SOCKET_TIMEOUT;
    let mut request = Zeroizing::new(Vec::with_capacity(2113));
    let mut buffer = Zeroizing::new([0; 512]);
    loop {
        if stopped.load(Ordering::Acquire) || Instant::now() >= deadline || request.len() > 2112 {
            return Ok(None);
        }
        match stream.read(buffer.as_mut()) {
            Ok(0) => break,
            Ok(count) => request.extend_from_slice(&buffer[..count]),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    let Some((nonce, message)) = request.split_at_checked(64) else {
        return Ok(None);
    };
    let mismatch = nonce
        .iter()
        .zip(expected.bytes())
        .fold(0, |diff, (a, b)| diff | (*a ^ b));
    Ok((mismatch == 0)
        .then(|| std::str::from_utf8(message).ok().and_then(parse))
        .flatten())
}

fn parse(request: &str) -> Option<SshPromptKind> {
    if request.len() > 2048 {
        return None;
    }
    if request == "passphrase" {
        return Some(SshPromptKind::Passphrase);
    }
    let fingerprint = request.strip_prefix("host ")?;
    let encoded = fingerprint.strip_prefix("SHA256:")?;
    (encoded.len() == 43
        && encoded
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(&b)))
    .then(|| SshPromptKind::HostKey {
        fingerprint: fingerprint.into(),
    })
}

pub(super) fn askpass(prompt: &str) -> ExitCode {
    askpass_response(prompt).map_or(ExitCode::FAILURE, |secret| {
        let mut out = io::stdout().lock();
        if out
            .write_all(secret.as_slice())
            .and_then(|()| out.write_all(b"\n"))
            .is_ok()
        {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    })
}

fn askpass_response(prompt: &str) -> Option<Zeroizing<Vec<u8>>> {
    let kind = match std::env::var("SSH_ASKPASS_PROMPT").ok().as_deref() {
        None | Some("confirm")
            if prompt.contains("Are you sure you want to continue connecting") =>
        {
            format!(
                "host {}",
                prompt
                    .split_whitespace()
                    .find(|word| word.starts_with("SHA256:"))?
                    .trim_end_matches('.')
            )
        }
        None if prompt.starts_with("Enter passphrase for key ") => "passphrase".into(),
        _ => return None,
    };
    parse(&kind)?;
    let port: u16 = std::env::var(PORT).ok()?.parse().ok()?;
    let nonce = Zeroizing::new(std::env::var(NONCE).ok()?);
    if nonce.len() != 64 {
        return None;
    }
    let mut stream =
        TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), SOCKET_TIMEOUT).ok()?;
    stream.set_write_timeout(Some(SOCKET_TIMEOUT)).ok()?;
    stream.set_read_timeout(Some(ANSWER_TIMEOUT)).ok()?;
    stream.write_all(nonce.as_bytes()).ok()?;
    stream.write_all(kind.as_bytes()).ok()?;
    stream.shutdown(Shutdown::Write).ok()?;
    let mut result = Zeroizing::new(Vec::with_capacity(1001));
    stream.take(1001).read_to_end(result.as_mut()).ok()?;
    (1..=1000).contains(&result.len()).then_some(result)
}
