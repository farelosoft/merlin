//! Cliente síncrono del daemon (`merlind`), para la CLI y la TUI.
//!
//! Sin runtime async: abrir el socket y saludar cuesta lo mismo que un
//! `connect` + dos frames, y la CLI conserva su arranque < 50 ms.
//!
//! [`connect_or_spawn`] levanta el daemon si no responde. Varias CLIs pueden
//! hacerlo a la vez sin problema: el lock del daemon deja vivo a uno solo y
//! los demás terminan; todos los clientes acaban conectados a ese.

use merlin_protocol::PROTOCOL_VERSION;
use merlin_protocol::wire::{
    ClientMsg, Codec, SOCKET_FILE, ServerMsg, WireError, read_frame, write_frame,
};
use std::io::{self, BufReader, BufWriter, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Nombre del binario del daemon.
pub const DAEMON_BIN: &str = "merlind";
/// Archivo donde el daemon autoarrancado deja su stderr.
pub const DAEMON_LOG: &str = "merlind.log";

/// Cuánto espera un comando a que responda el daemon que acaba de levantar.
const SPAWN_DEADLINE: Duration = Duration::from_secs(5);
/// Tope de espera por una respuesta: un daemon colgado no cuelga la CLI.
const IO_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("no se pudo conectar a {path}: {source}")]
    Connect { path: PathBuf, source: io::Error },
    #[error("no se pudo levantar el daemon ({bin}): {source}")]
    Spawn { bin: PathBuf, source: io::Error },
    #[error(
        "el daemon no respondió en {secs} s tras levantarlo; revisa {log}",
        secs = SPAWN_DEADLINE.as_secs()
    )]
    SpawnTimeout { log: PathBuf },
    #[error(
        "el daemon habla el protocolo v{daemon} y este cliente el v{PROTOCOL_VERSION}; reinicia merlind"
    )]
    Incompatible { daemon: u32 },
    #[error("el daemon cerró la conexión")]
    Closed,
    #[error("respuesta inesperada del daemon: {0}")]
    Unexpected(String),
    #[error(transparent)]
    Wire(#[from] WireError),
}

/// Conexión ya saludada con el daemon.
#[derive(Debug)]
pub struct Client {
    stream: UnixStream,
    /// Nombre y versión que anunció el daemon en `Welcome`.
    pub server: String,
}

impl Client {
    /// Manda un comando y espera el siguiente mensaje del daemon.
    pub fn request(&mut self, msg: &ClientMsg) -> Result<ServerMsg, ClientError> {
        self.send(msg)?;
        self.recv()
    }

    pub fn send(&mut self, msg: &ClientMsg) -> Result<(), ClientError> {
        send(&self.stream, msg)
    }

    pub fn recv(&mut self) -> Result<ServerMsg, ClientError> {
        read_frame(Codec::MsgPack, &mut &self.stream)?.ok_or(ClientError::Closed)
    }

    /// Separa la conexión en una mitad que manda comandos y otra que lee lo
    /// que llega, para leer en un hilo y mandar desde otro (la TUI). La
    /// lectura queda sin plazo: una suscripción puede pasar horas sin eventos.
    pub fn split(self) -> Result<(ClientTx, ClientRx), ClientError> {
        let rd = self.stream.try_clone().map_err(WireError::Io)?;
        // El plazo es del socket, no del descriptor: vale para las dos
        // mitades, pero solo `ClientRx` lee.
        rd.set_read_timeout(None).map_err(WireError::Io)?;
        Ok((
            ClientTx {
                stream: self.stream,
            },
            ClientRx {
                stream: BufReader::with_capacity(READ_BUF, rd),
            },
        ))
    }
}

/// Buffer de lectura de [`ClientRx`]: un replay largo llega en ráfaga y así
/// no cuesta dos lecturas al socket por evento.
const READ_BUF: usize = 64 << 10;

/// Mitad de [`Client`] que manda comandos.
#[derive(Debug)]
pub struct ClientTx {
    stream: UnixStream,
}

impl ClientTx {
    pub fn send(&mut self, msg: &ClientMsg) -> Result<(), ClientError> {
        send(&self.stream, msg)
    }

    /// Cierra la conexión en los dos sentidos: el daemon ve al cliente irse
    /// y `ClientRx::recv` devuelve `Closed`.
    pub fn close(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// Mitad de [`Client`] que lee lo que manda el daemon.
#[derive(Debug)]
pub struct ClientRx {
    stream: BufReader<UnixStream>,
}

impl ClientRx {
    /// Espera el siguiente mensaje, sin plazo.
    pub fn recv(&mut self) -> Result<ServerMsg, ClientError> {
        read_frame(Codec::MsgPack, &mut self.stream)?.ok_or(ClientError::Closed)
    }
}

fn send(stream: &UnixStream, msg: &ClientMsg) -> Result<(), ClientError> {
    let mut w = BufWriter::new(stream);
    write_frame(Codec::MsgPack, &mut w, msg)?;
    w.flush().map_err(WireError::Io)?;
    Ok(())
}

/// Ruta del socket dentro del directorio de merlin.
pub fn socket_path(home: &Path) -> PathBuf {
    home.join(SOCKET_FILE)
}

/// `$MERLIN_DAEMON`, o `merlind` junto al ejecutable actual, o `merlind` en
/// el `PATH`.
pub fn daemon_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("MERLIN_DAEMON").filter(|p| !p.is_empty()) {
        return p.into();
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join(DAEMON_BIN)))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| DAEMON_BIN.into())
}

/// Conecta a un daemon vivo. `Ok(None)` si no hay ninguno escuchando (no
/// existe el socket o quedó huérfano).
pub fn connect(home: &Path, client: &str) -> Result<Option<Client>, ClientError> {
    let path = socket_path(home);
    let stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) if not_running(&e) => return Ok(None),
        Err(source) => return Err(ClientError::Connect { path, source }),
    };
    match handshake(stream, client) {
        Ok(c) => Ok(Some(c)),
        // Aceptó y cerró sin saludar, o se cerró con el saludo aún en cola
        // (en Linux eso llega como `ConnectionReset`): un daemon que se
        // apaga o que murió al arrancar. Quien llama decide si reintenta.
        Err(ClientError::Closed) => Ok(None),
        Err(ClientError::Wire(WireError::Io(e))) if gone(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Conecta al daemon y, si no corre, lo levanta con `bin` y espera a que
/// responda.
pub fn connect_or_spawn(home: &Path, bin: &Path, client: &str) -> Result<Client, ClientError> {
    if let Some(c) = connect(home, client)? {
        return Ok(c);
    }
    let log = home.join(DAEMON_LOG);
    let mut child = spawn(home, bin, &log)?;
    let start = Instant::now();
    let mut wait = Duration::from_millis(2);
    loop {
        if let Some(c) = connect(home, client)? {
            // Si sigue vivo, el daemon queda huérfano a propósito y lo adopta
            // init; si ya terminó (perdió el lock contra otro), se recoge.
            let _ = child.try_wait();
            return Ok(c);
        }
        if start.elapsed() >= SPAWN_DEADLINE {
            return Err(ClientError::SpawnTimeout { log });
        }
        // El hijo terminó sin que nadie escuche: perdió el lock contra un
        // daemon que se estaba apagando. Se lanza otro; si el lock lo tiene
        // uno que aún arranca, este nuevo termina igual y se sigue esperando.
        if let Ok(Some(_)) = child.try_wait() {
            child = spawn(home, bin, &log)?;
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_millis(50));
    }
}

fn spawn(home: &Path, bin: &Path, log: &Path) -> Result<Child, ClientError> {
    let stderr = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    Command::new(bin)
        .env("MERLIN_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        // Grupo propio: un Ctrl-C en la terminal no tumba al daemon.
        .process_group(0)
        .spawn()
        .map_err(|source| ClientError::Spawn {
            bin: bin.to_owned(),
            source,
        })
}

fn not_running(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// El otro lado cerró a mitad del saludo.
fn gone(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
    )
}

fn handshake(stream: UnixStream, client: &str) -> Result<Client, ClientError> {
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(WireError::Io)?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(WireError::Io)?;
    let mut c = Client {
        stream,
        server: String::new(),
    };
    match c.request(&ClientMsg::hello(client))? {
        ServerMsg::Welcome { server, .. } => {
            c.server = server;
            Ok(c)
        }
        ServerMsg::Incompatible { protocol } => Err(ClientError::Incompatible { daemon: protocol }),
        other => Err(ClientError::Unexpected(format!("{other:?}"))),
    }
}
