//! Bucle del socket: acepta conexiones, saluda (`Hello` → `Welcome` o
//! `Incompatible`) y atiende comandos. Cada conexión es una tarea del runtime
//! de un hilo; ninguna bloquea a las demás.
//!
//! Hoy atiende `ListSessions`; el resto de comandos llega con #47–#49.

use merlin_ports::{EventStore, Offset, PortError};
use merlin_protocol::wire::{ClientMsg, Codec, MAX_FRAME, ServerMsg, SessionInfo, frame_len};
use merlin_protocol::{Event, PROTOCOL_VERSION};
use merlin_store::SqliteStore;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::signal::unix::{SignalKind, signal};

/// Plazo para que un cliente salude; uno que conecta y calla no ocupa nada
/// para siempre.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Tope del primer frame: un `Hello` cabe de sobra. Antes del saludo nadie
/// reserva los 64 MiB de [`MAX_FRAME`].
const HELLO_MAX: usize = 4 << 10;
/// Capacidad que conserva el buffer de lectura entre frames; uno grande
/// (un mensaje largo) se devuelve para no inflar el RSS en idle.
const KEEP_BUF: usize = 64 << 10;

const SERVER: &str = concat!("merlind ", env!("CARGO_PKG_VERSION"));

pub async fn serve(
    listener: std::os::unix::net::UnixListener,
    store: SqliteStore,
) -> anyhow::Result<()> {
    let listener = tokio::net::UnixListener::from_std(listener)?;
    let store = Arc::new(store);
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    loop {
        tokio::select! {
            res = listener.accept() => match res {
                Ok((stream, _)) => {
                    tokio::spawn(connection(stream, Arc::clone(&store)));
                }
                // Error de una conexión (p. ej. sin descriptores): se sigue
                // atendiendo; no tumba el daemon.
                Err(e) => {
                    log(&format!("accept: {e}"));
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            },
            _ = term.recv() => break,
            _ = int.recv() => break,
        }
    }
    log("señal recibida, cerrando");
    Ok(())
}

async fn connection(stream: UnixStream, store: Arc<SqliteStore>) {
    if let Err(e) = handle(stream, &store).await {
        log(&format!("conexión: {e}"));
    }
}

async fn handle(stream: UnixStream, store: &SqliteStore) -> std::io::Result<()> {
    let (mut rd, mut wr) = stream.into_split();
    let mut buf = Vec::new();
    let mut out = Vec::new();

    let first = tokio::time::timeout(HELLO_TIMEOUT, read_body(&mut rd, &mut buf, HELLO_MAX)).await;
    let Ok(Some(())) = first.unwrap_or(Ok(None)) else {
        return Ok(());
    };
    let codec = Codec::sniff(&buf);
    match codec.decode::<ClientMsg>(&buf) {
        Ok(ClientMsg::Hello { protocol, .. }) if protocol == PROTOCOL_VERSION => {
            let welcome = ServerMsg::Welcome {
                protocol: PROTOCOL_VERSION,
                server: SERVER.into(),
            };
            send(&mut wr, codec, &welcome, &mut out).await?;
        }
        Ok(ClientMsg::Hello { .. }) => {
            let msg = ServerMsg::Incompatible {
                protocol: PROTOCOL_VERSION,
            };
            return send(&mut wr, codec, &msg, &mut out).await;
        }
        _ => {
            let msg = error("el primer mensaje debe ser Hello");
            return send(&mut wr, codec, &msg, &mut out).await;
        }
    }

    while read_body(&mut rd, &mut buf, MAX_FRAME).await?.is_some() {
        let reply = match codec.decode::<ClientMsg>(&buf) {
            Ok(msg) => dispatch(msg, store).await,
            Err(e) => error(&e.to_string()),
        };
        if buf.capacity() > KEEP_BUF {
            buf = Vec::new();
        }
        send(&mut wr, codec, &reply, &mut out).await?;
    }
    Ok(())
}

async fn dispatch(msg: ClientMsg, store: &SqliteStore) -> ServerMsg {
    match msg {
        ClientMsg::ListSessions => match list_sessions(store).await {
            Ok(sessions) => ServerMsg::Sessions { sessions },
            Err(e) => error(&format!("leyendo sesiones: {e}")),
        },
        ClientMsg::Hello { .. } => error("Hello repetido"),
        _ => error("comando aún no disponible en este daemon"),
    }
}

/// Sesiones con su último offset y, si los tiene, proyecto y tarea (del
/// `SessionStarted`, que es siempre el primer evento).
async fn list_sessions(store: &SqliteStore) -> Result<Vec<SessionInfo>, PortError> {
    let ids = store.sessions().await?;
    let mut out = Vec::with_capacity(ids.len());
    for session in ids {
        let last_offset = store.last_offset(session).await?;
        let first = store.read(session, Offset(0), 1).await?;
        let (project, task) = first
            .first()
            .and_then(|e| Event::decode(&e.payload).ok())
            .and_then(|ev| match ev {
                Event::SessionStarted { project, task, .. } => Some((project, task)),
                _ => None,
            })
            .unwrap_or_default();
        out.push(SessionInfo {
            session,
            last_offset,
            project,
            task,
        });
    }
    Ok(out)
}

/// Lee un frame en `buf`. `Ok(None)` si el cliente cerró entre frames.
async fn read_body(
    rd: &mut OwnedReadHalf,
    buf: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<Option<()>> {
    let mut header = [0u8; 4];
    match rd.read_exact(&mut header).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = frame_len(header).map_err(std::io::Error::other)?;
    if len > max {
        return Err(std::io::Error::other(format!(
            "frame de {len} bytes supera el máximo de {max}"
        )));
    }
    buf.clear();
    buf.resize(len, 0);
    rd.read_exact(buf).await?;
    Ok(Some(()))
}

async fn send(
    wr: &mut OwnedWriteHalf,
    codec: Codec,
    msg: &ServerMsg,
    out: &mut Vec<u8>,
) -> std::io::Result<()> {
    out.clear();
    codec.encode(msg, out).map_err(std::io::Error::other)?;
    wr.write_all(out).await?;
    if out.capacity() > KEEP_BUF {
        *out = Vec::new();
    }
    Ok(())
}

fn error(message: &str) -> ServerMsg {
    ServerMsg::Error {
        message: message.to_owned(),
    }
}

fn log(msg: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "merlind: {msg}");
}
