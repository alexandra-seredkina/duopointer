use serde::{Deserialize, Serialize};

pub const DEFAULT_LISTEN_ADDR: &str = "127.0.0.1:17420";

/// Line-delimited JSON commands matching `compositor/src/gateway.rs` 1-to-1 so
/// `mcp/duopointer_mcp.py` and existing agent clients work unchanged on Windows.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum GatewayCommand {
    CreateAgent {
        id: u32,
        name: String,
        #[serde(default = "default_color")]
        color: String,
        #[serde(default = "default_pos")]
        x: f64,
        #[serde(default = "default_pos")]
        y: f64,
    },
    RemoveAgent {
        id: u32,
    },
    Move {
        id: u32,
        x: f64,
        y: f64,
    },
    Button {
        id: u32,
        button: String, // "left" | "right"
        pressed: bool,
    },
    Scroll {
        id: u32,
        #[serde(default)]
        dx: f64,
        #[serde(default)]
        dy: f64,
    },
    Key {
        id: u32,
        keycode: u32,
        pressed: bool,
    },
    Screenshot {
        path: String,
    },
    Record {
        #[allow(dead_code)]
        dir: String,
        #[allow(dead_code)]
        enabled: bool,
    },
    ListState,
}

fn default_color() -> String {
    "#3b82f6".to_string()
}

fn default_pos() -> f64 {
    200.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayReply {
    pub ok: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<AgentSnapshot>>,
}

impl GatewayReply {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            agents: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            agents: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSnapshot {
    pub id: u32,
    pub name: String,
    pub color: String,
    pub x: f64,
    pub y: f64,
    pub pressed: bool,
}

pub fn parse_hex_color(hex: &str) -> (u8, u8, u8) {
    let trimmed = hex.trim().trim_start_matches('#');
    let rgb = u32::from_str_radix(trimmed, 16).unwrap_or(0x3b82f6) & 0x00FF_FFFF;
    (((rgb >> 16) & 0xFF) as u8, ((rgb >> 8) & 0xFF) as u8, (rgb & 0xFF) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_gateway_commands() {
        let create: GatewayCommand = serde_json::from_str(
            r##"{"cmd":"create_agent","id":1,"name":"AI 01","color":"#22c55e","x":320,"y":240}"##,
        )
        .unwrap();
        match create {
            GatewayCommand::CreateAgent { id, name, color, x, y } => {
                assert_eq!(id, 1);
                assert_eq!(name, "AI 01");
                assert_eq!(color, "#22c55e");
                assert_eq!((x, y), (320.0, 240.0));
            }
            _ => panic!("expected CreateAgent"),
        }

        let mv: GatewayCommand = serde_json::from_str(r#"{"cmd":"move","id":2,"x":512.5,"y":128.0}"#).unwrap();
        assert!(matches!(mv, GatewayCommand::Move { id: 2, .. }));

        let btn: GatewayCommand =
            serde_json::from_str(r#"{"cmd":"button","id":1,"button":"left","pressed":true}"#).unwrap();
        assert!(matches!(btn, GatewayCommand::Button { id: 1, pressed: true, .. }));

        let scroll: GatewayCommand = serde_json::from_str(r#"{"cmd":"scroll","id":1,"dy":-120}"#).unwrap();
        assert!(matches!(scroll, GatewayCommand::Scroll { id: 1, .. }));

        let list: GatewayCommand = serde_json::from_str(r#"{"cmd":"list_state"}"#).unwrap();
        assert!(matches!(list, GatewayCommand::ListState));
    }

    #[test]
    fn parses_hex_colors_safely() {
        assert_eq!(parse_hex_color("#22c55e"), (0x22, 0xc5, 0x5e));
        assert_eq!(parse_hex_color("ef4444"), (0xef, 0x44, 0x44));
        assert_eq!(parse_hex_color("invalid"), (0x3b, 0x82, 0xf6));
    }
}
