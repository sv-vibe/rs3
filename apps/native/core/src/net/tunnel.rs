//! One connection to a port on an environment's own machine, carried by a WebSocket.
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream, time::timeout};
use tokio_tungstenite::{WebSocketStream, client_async_with_config, tungstenite::{self, Message, client::IntoClientRequest, protocol::WebSocketConfig}};
use url::Url;

use super::{Failure, MediaTicket, Net, http::Io, route::{self, Reach}};

const CONNECT_LIMIT: Duration = Duration::from_secs(10);
const REFUSED_HEADER: &str = "x-rs3-tunnel-port-refused";
const CHUNK: usize = 64 * 1024;

pub struct Far(Kind);

enum Kind {
    Tunnel(Box<WebSocketStream<Box<dyn Io>>>),
    /// The environment's own port, which this machine already reaches.
    Direct(TcpStream),
}

#[derive(Debug)]
pub enum DialError {
    /// The environment was reached, and nothing listens on the port there.
    Refused,
    Failed(Failure),
}

impl Net {
    pub async fn dial_port(&self, ticket: &MediaTicket, port: u16) -> Result<Far, DialError> {
        let base = route::origin(&ticket.address).map_err(DialError::Failed)?;
        let late = |_| DialError::Failed(Failure::Timeout("The environment did not answer.".into()));
        // Through an SSH tunnel the environment's own address is a port of this machine.
        if route::reach(&base) == Reach::Loopback && base.port_or_known_default() == Some(port) {
            let direct = timeout(CONNECT_LIMIT, TcpStream::connect((base.host_str().unwrap_or_default().trim_matches(['[', ']']), port))).await.map_err(late)?;
            return direct.map(|far| Far(Kind::Direct(far))).map_err(|error| DialError::Failed(Failure::Network(error.to_string())));
        }
        let request = request(&base, &ticket.ticket, port).map_err(DialError::Failed)?;
        // A slow program here must slow the far end, not fill the memory.
        let config = WebSocketConfig::default().max_write_buffer_size(1024 * 1024);
        let open = async {
            let io = self.dial(&base).await.map_err(DialError::Failed)?;
            client_async_with_config(request, io, Some(config)).await.map_err(|error| match error {
                tungstenite::Error::Http(answer) if answer.headers().contains_key(REFUSED_HEADER) => DialError::Refused,
                tungstenite::Error::Http(answer) => DialError::Failed(Failure::Server(format!("The server answered with status {}.", answer.status()))),
                // The error can name the request, whose address holds the ticket.
                _ => DialError::Failed(Failure::Network("The server did not accept a WebSocket connection.".into())),
            })
        };
        timeout(CONNECT_LIMIT, open).await.map_err(late)?.map(|(socket, _)| Far(Kind::Tunnel(Box::new(socket))))
    }
}

fn request(base: &Url, ticket: &str, port: u16) -> Result<tungstenite::handshake::client::Request, Failure> {
    let mut url = super::auth::at(base, "/api/preview/tunnel");
    url.query_pairs_mut().append_pair("wsTicket", ticket).append_pair("port", &port.to_string());
    let scheme = if base.scheme() == "https" { "wss" } else { "ws" };
    format!("{scheme}{}", &url[url::Position::AfterScheme..]).into_client_request().map_err(|_| Failure::Configuration("The environment address is invalid.".into()))
}

impl Far {
    /// Joins it to a connection of this machine until either end closes.
    pub async fn join(self, near: TcpStream) {
        match self.0 {
            Kind::Direct(mut far) => {
                let mut near = near;
                let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
            }
            Kind::Tunnel(socket) => {
                let (mut out, mut incoming) = socket.split();
                let (mut read, mut write) = near.into_split();
                let send = async {
                    let mut buffer = vec![0; CHUNK];
                    while let Ok(count @ 1..) = read.read(&mut buffer).await {
                        if out.send(Message::binary(buffer[..count].to_vec())).await.is_err() {
                            break;
                        }
                    }
                };
                let receive = async {
                    while let Some(Ok(message)) = incoming.next().await {
                        if matches!(message, Message::Binary(_) | Message::Text(_)) && write.write_all(&message.into_data()).await.is_err() {
                            break;
                        }
                    }
                };
                tokio::select! {
                    () = send => {}
                    () = receive => {}
                }
                let _ = timeout(Duration::from_secs(1), out.close()).await;
            }
        }
    }

    /// Sends `bytes` and waits for any answer or the end of the connection.
    pub async fn probe(self, bytes: &[u8]) {
        match self.0 {
            Kind::Direct(mut far) => {
                let _ = far.write_all(bytes).await;
                let _ = far.read_u8().await;
            }
            Kind::Tunnel(mut socket) => {
                let _ = socket.send(Message::binary(bytes.to_vec())).await;
                while matches!(socket.next().await, Some(Ok(Message::Ping(_) | Message::Pong(_)))) {}
            }
        }
    }
}
