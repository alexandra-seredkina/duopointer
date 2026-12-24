use crate::protocol::{GatewayCommand, GatewayReply};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

pub struct CommandRequest {
    pub cmd: GatewayCommand,
    pub reply_tx: Sender<GatewayReply>,
}

pub struct AgentGateway {
    pub rx: Receiver<CommandRequest>,
    pub bound_addr: String,
}

impl AgentGateway {
    pub fn start(listen_addr: &str) -> std::io::Result<Self> {
        let listener = TcpListener::bind(listen_addr)?;
        let bound_addr = listener.local_addr()?.to_string();
        let (tx, rx) = mpsc::channel();
        let addr_log = bound_addr.clone();

        thread::spawn(move || {
            eprintln!("[duopointer-windows] gateway listening on tcp://{}", addr_log);
            for stream in listener.incoming() {
                match stream {
                    Ok(stream) => {
                        let _ = stream.set_nodelay(true);
                        let tx_clone = tx.clone();
                        thread::spawn(move || handle_client(stream, tx_clone));
                    }
                    Err(err) => {
                        eprintln!("[duopointer-windows] accept error: {}", err);
                    }
                }
            }
        });

        Ok(Self { rx, bound_addr })
    }
}

fn handle_client(stream: TcpStream, tx: Sender<CommandRequest>) {
    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<GatewayCommand>(trimmed) {
            Ok(cmd) => {
                let (reply_tx, reply_rx) = mpsc::channel();
                if tx.send(CommandRequest { cmd, reply_tx }).is_ok() {
                    reply_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap_or_else(|_| GatewayReply::err("engine reply timeout"))
                } else {
                    GatewayReply::err("engine channel closed")
                }
            }
            Err(e) => GatewayReply::err(format!("invalid json: {}", e)),
        };
        if let Ok(json) = serde_json::to_string(&reply) {
            if writeln!(writer, "{}", json).is_err() {
                break;
            }
            let _ = writer.flush();
        }
    }
}
