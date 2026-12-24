# DuoPointer MCP Server

A lightweight, zero-dependency Python 3 [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) server (`duopointer_mcp.py`) that bridges MCP clients to the DuoPointer **Agent Input Gateway** (`/tmp/duopointer-gateway.sock` on Linux or `tcp://127.0.0.1:17420` on Windows).

- **Protocol:** MCP over stdio (newline-delimited JSON-RPC 2.0)
- **Dependencies:** Python 3.10+ standard library only (no `pip install` required)
- **Gateway Transport:** Unix domain socket `/tmp/duopointer-gateway.sock` by default on Linux, or loopback TCP `tcp://127.0.0.1:17420` by default on Windows (override with `--socket <path|tcp://host:port>` or `DUOPOINTER_SOCKET`)

## Safety & Explicit Opt-In Policy

> **CRITICAL SAFETY RULE:** Only invoke DuoPointer cursor tools when the user explicitly asks to act with parallel cursors / via DuoPointer. Never take cursor control unprompted.

This rule is embedded in both the MCP `initialize` server `instructions` and every individual tool's `description`. In addition, agent cursor ID `0` is reserved for the human cursor and rejected by agent tools (`id >= 1`).

## Exposed Tools

| Tool | Required Args | Optional Args | Gateway Command(s) |
| --- | --- | --- | --- |
| `duopointer_spawn_agent` | `id` (>= 1), `name` | `color` (`"#3b82f6"`), `x` (`200.0`), `y` (`200.0`) | `create_agent` |
| `duopointer_move` | `id`, `x`, `y` | — | `move` |
| `duopointer_click` | `id` | `x`, `y`, `button` (`"left"`\|`"right"`), `hold_ms` (`25`) | optional `move` + `button` press/release |
| `duopointer_drag` | `id`, `from_x`, `from_y`, `to_x`, `to_y` | `button` (`"left"`\|`"right"`), `steps` (`10`), `duration_ms` (`150`) | `move` + `button` press + interpolated `move`s + `button` release |
| `duopointer_scroll` | `id` | `dx` (`0.0`), `dy` (`0.0`), `x`, `y` | optional `move` + `scroll` |
| `duopointer_key` | `id`, `keycode` (Linux evdev) | `action` (`"tap"`\|`"press"`\|`"release"`), `hold_ms` (`20`) | `key` press and/or release |
| `duopointer_screenshot` | — | `path` (default: temp `.ppm` file) | `screenshot` (writes P6 PPM on next redraw) |
| `duopointer_remove_agent` | `id` (>= 1) | — | `remove_agent` |

## Usage

### 1. Start the DuoPointer Backend

**Linux (Wayland compositor):**
```bash
# If installed locally via tools/install-local.sh:
duopointer

# Or directly from the repository:
cd compositor && cargo run --release
```

**Windows 10/11 (`windows/` native backend):**
```powershell
cd windows
cargo run --release
# Listens on tcp://127.0.0.1:17420
```

### 2. Configure Your MCP Client

Add an entry to your MCP client configuration (for example, Claude Desktop, Cursor, or any stdio MCP host):

```json
{
  "mcpServers": {
    "duopointer": {
      "command": "python3",
      "args": ["/path/to/duopointer/mcp/duopointer_mcp.py"],
      "env": {
        "DUOPOINTER_SOCKET": "/tmp/duopointer-gateway.sock"
      }
    }
  }
}
```

## Running Tests

The unit test suite mocks the Unix domain socket gateway in an isolated temporary directory and verifies `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call` across all 8 tools, safety rule presence, and error handling:

```bash
python3 -m unittest discover -s mcp -p "test_*.py" -v
```
