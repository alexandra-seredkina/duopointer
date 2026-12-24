#!/usr/bin/env python3
"""
DuoPointer MCP Server (stdio JSON-RPC 2.0, Python standard library only).

Connects to the DuoPointer Agent Input Gateway Unix socket
(default: /tmp/duopointer-gateway.sock) and exposes parallel AI cursor
control tools over the Model Context Protocol (MCP).
"""

from __future__ import annotations

import argparse
import json
import os
import socket
import sys
import tempfile
import time
from typing import Any

PROTOCOL_VERSION = "2024-11-05"
SERVER_NAME = "duopointer-mcp"
SERVER_VERSION = "0.1.0"
DEFAULT_SOCKET_PATH = (
    "tcp://127.0.0.1:17420" if sys.platform == "win32" else "/tmp/duopointer-gateway.sock"
)
SOCKET_TIMEOUT_SECS = 5.0

SAFETY_RULE = (
    "Only invoke DuoPointer cursor tools when the user explicitly asks to act "
    "with parallel cursors / via DuoPointer. Never take cursor control unprompted."
)

SERVER_INSTRUCTIONS = (
    "DuoPointer MCP server for controlling independent virtual AI cursors in the "
    "DuoPointer Wayland compositor via its Agent Input Gateway Unix socket. "
    f"{SAFETY_RULE}"
)


def _tool_desc(summary: str) -> str:
    return f"{summary} {SAFETY_RULE}"


TOOLS: list[dict[str, Any]] = [
    {
        "name": "duopointer_spawn_agent",
        "description": _tool_desc(
            "Spawn a new independent virtual AI cursor in DuoPointer with a unique "
            "agent ID (>= 1), display name, hex color, and initial (x, y) position."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Unique agent cursor ID (>= 1; ID 0 is reserved for the human cursor).",
                },
                "name": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Short label rendered next to the virtual cursor.",
                },
                "color": {
                    "type": "string",
                    "default": "#3b82f6",
                    "description": "Hex RGB cursor color (e.g. '#3b82f6').",
                },
                "x": {
                    "type": "number",
                    "default": 200.0,
                    "description": "Initial X coordinate in compositor pixels.",
                },
                "y": {
                    "type": "number",
                    "default": 200.0,
                    "description": "Initial Y coordinate in compositor pixels.",
                },
            },
            "required": ["id", "name"],
            "additionalProperties": False,
        },
    },
    {
        "name": "duopointer_move",
        "description": _tool_desc(
            "Move an existing DuoPointer virtual agent cursor to absolute (x, y) coordinates."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Agent cursor ID.",
                },
                "x": {
                    "type": "number",
                    "description": "Target X coordinate in compositor pixels.",
                },
                "y": {
                    "type": "number",
                    "description": "Target Y coordinate in compositor pixels.",
                },
            },
            "required": ["id", "x", "y"],
            "additionalProperties": False,
        },
    },
    {
        "name": "duopointer_click",
        "description": _tool_desc(
            "Click (press and release) a mouse button with a DuoPointer agent cursor, "
            "optionally moving to (x, y) first."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Agent cursor ID.",
                },
                "x": {
                    "type": "number",
                    "description": "Optional X coordinate to move to before clicking (requires y).",
                },
                "y": {
                    "type": "number",
                    "description": "Optional Y coordinate to move to before clicking (requires x).",
                },
                "button": {
                    "type": "string",
                    "enum": ["left", "right"],
                    "default": "left",
                    "description": "Mouse button to click ('left' or 'right').",
                },
                "hold_ms": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 5000,
                    "default": 25,
                    "description": "Duration in milliseconds to hold the button before release.",
                },
            },
            "required": ["id"],
            "additionalProperties": False,
        },
    },
    {
        "name": "duopointer_drag",
        "description": _tool_desc(
            "Press a mouse button at (from_x, from_y), interpolate smoothly to "
            "(to_x, to_y), and release the button using a DuoPointer agent cursor."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Agent cursor ID.",
                },
                "from_x": {
                    "type": "number",
                    "description": "Starting X coordinate.",
                },
                "from_y": {
                    "type": "number",
                    "description": "Starting Y coordinate.",
                },
                "to_x": {
                    "type": "number",
                    "description": "Ending X coordinate.",
                },
                "to_y": {
                    "type": "number",
                    "description": "Ending Y coordinate.",
                },
                "button": {
                    "type": "string",
                    "enum": ["left", "right"],
                    "default": "left",
                    "description": "Mouse button to hold during the drag.",
                },
                "steps": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 200,
                    "default": 10,
                    "description": "Number of intermediate motion steps.",
                },
                "duration_ms": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 10000,
                    "default": 150,
                    "description": "Total drag duration in milliseconds.",
                },
            },
            "required": ["id", "from_x", "from_y", "to_x", "to_y"],
            "additionalProperties": False,
        },
    },
    {
        "name": "duopointer_scroll",
        "description": _tool_desc(
            "Send a scroll wheel event (dx, dy) from a DuoPointer agent cursor, "
            "optionally moving to (x, y) first."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Agent cursor ID.",
                },
                "dx": {
                    "type": "number",
                    "default": 0.0,
                    "description": "Horizontal scroll delta.",
                },
                "dy": {
                    "type": "number",
                    "default": 0.0,
                    "description": "Vertical scroll delta (positive scrolls down, negative scrolls up).",
                },
                "x": {
                    "type": "number",
                    "description": "Optional X coordinate to move to before scrolling (requires y).",
                },
                "y": {
                    "type": "number",
                    "description": "Optional Y coordinate to move to before scrolling (requires x).",
                },
            },
            "required": ["id"],
            "additionalProperties": False,
        },
    },
    {
        "name": "duopointer_key",
        "description": _tool_desc(
            "Send a Linux evdev keycode event (tap, press, or release) routed through "
            "a DuoPointer agent cursor's focused surface."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Agent cursor ID.",
                },
                "keycode": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Linux evdev keycode (e.g. 28=Enter, 1=Esc, 57=Space).",
                },
                "action": {
                    "type": "string",
                    "enum": ["tap", "press", "release"],
                    "default": "tap",
                    "description": "Whether to tap (press + release), press, or release the key.",
                },
                "hold_ms": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 5000,
                    "default": 20,
                    "description": "Hold time in milliseconds when action is 'tap'.",
                },
            },
            "required": ["id", "keycode"],
            "additionalProperties": False,
        },
    },
    {
        "name": "duopointer_screenshot",
        "description": _tool_desc(
            "Request a compositor framebuffer screenshot (saved as a P6 PPM image) "
            "from the DuoPointer gateway."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Destination file path for the PPM screenshot (defaults to a temp file in /tmp).",
                },
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "duopointer_remove_agent",
        "description": _tool_desc(
            "Remove an active virtual AI cursor from DuoPointer and clean up its seat state."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Agent cursor ID to remove.",
                },
            },
            "required": ["id"],
            "additionalProperties": False,
        },
    },
]


class GatewayError(RuntimeError):
    """Raised when communicating with the DuoPointer gateway fails."""


class GatewayClient:
    """Line-delimited JSON client for DuoPointer's Unix domain or loopback TCP gateway."""

    def __init__(self, socket_path: str, timeout: float = SOCKET_TIMEOUT_SECS) -> None:
        self.socket_path = socket_path
        self.timeout = timeout

    def _open_socket(self) -> socket.socket:
        if self.socket_path.startswith("tcp://"):
            addr = self.socket_path[len("tcp://") :]
            host, sep, port_str = addr.rpartition(":")
            if not sep or not host:
                raise GatewayError(f"Invalid TCP gateway address: {self.socket_path!r}")
            try:
                port = int(port_str)
            except ValueError as exc:
                raise GatewayError(f"Invalid TCP port in {self.socket_path!r}") from exc
            sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            sock.settimeout(self.timeout)
            sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            sock.connect((host, port))
            return sock
        if not hasattr(socket, "AF_UNIX"):
            raise GatewayError(
                f"Cannot connect to DuoPointer gateway at {self.socket_path}: "
                "Unix domain sockets are unavailable on this Python/Windows build; "
                "use a tcp://host:port endpoint (e.g. tcp://127.0.0.1:17420)."
            )
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(self.timeout)
        sock.connect(self.socket_path)
        return sock

    def send_commands(self, payloads: list[dict[str, Any]], delays: list[float] | None = None) -> list[dict[str, Any]]:
        """Send one or more JSON commands over a single socket connection."""
        replies: list[dict[str, Any]] = []
        try:
            with self._open_socket() as sock:
                reader = sock.makefile("r", encoding="utf-8")
                for idx, payload in enumerate(payloads):
                    line = json.dumps(payload, separators=(",", ":")) + "\n"
                    sock.sendall(line.encode("utf-8"))
                    reply_line = reader.readline()
                    if not reply_line:
                        raise GatewayError("DuoPointer gateway closed the connection unexpectedly.")
                    try:
                        reply = json.loads(reply_line)
                    except json.JSONDecodeError as exc:
                        raise GatewayError(f"Invalid JSON reply from gateway: {exc}") from exc
                    if not reply.get("ok", False):
                        msg = reply.get("message", "unknown gateway error")
                        raise GatewayError(f"Gateway rejected command {payload.get('cmd')!r}: {msg}")
                    replies.append(reply)
                    if delays and idx < len(delays) and delays[idx] > 0:
                        time.sleep(delays[idx])
        except OSError as exc:
            raise GatewayError(
                f"Cannot connect to DuoPointer gateway at {self.socket_path}: {exc}. "
                "Ensure the DuoPointer compositor is running."
            ) from exc
        return replies

    def send(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self.send_commands([payload])[0]


def _require_int(args: dict[str, Any], key: str, minimum: int | None = None, maximum: int | None = None) -> int:
    if key not in args:
        raise ValueError(f"Missing required integer parameter '{key}'.")
    val = args[key]
    if isinstance(val, bool) or not isinstance(val, int):
        raise ValueError(f"Parameter '{key}' must be an integer.")
    if minimum is not None and val < minimum:
        raise ValueError(f"Parameter '{key}' must be >= {minimum}.")
    if maximum is not None and val > maximum:
        raise ValueError(f"Parameter '{key}' must be <= {maximum}.")
    return val


def _optional_int(
    args: dict[str, Any],
    key: str,
    default: int,
    minimum: int | None = None,
    maximum: int | None = None,
) -> int:
    if key not in args or args[key] is None:
        return default
    return _require_int(args, key, minimum=minimum, maximum=maximum)


def _require_number(args: dict[str, Any], key: str) -> float:
    if key not in args:
        raise ValueError(f"Missing required numeric parameter '{key}'.")
    val = args[key]
    if isinstance(val, bool) or not isinstance(val, (int, float)):
        raise ValueError(f"Parameter '{key}' must be a number.")
    return float(val)


def _optional_number(args: dict[str, Any], key: str, default: float) -> float:
    if key not in args or args[key] is None:
        return default
    return _require_number(args, key)


def _optional_button(args: dict[str, Any], default: str = "left") -> str:
    button = args.get("button", default)
    if button not in ("left", "right"):
        raise ValueError("Parameter 'button' must be 'left' or 'right'.")
    return button


class DuoPointerMCPServer:
    """Stateless stdio JSON-RPC 2.0 MCP server for DuoPointer."""

    def __init__(self, gateway: GatewayClient) -> None:
        self.gateway = gateway

    def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        if not isinstance(arguments, dict):
            raise ValueError("Tool arguments must be a JSON object.")

        if name == "duopointer_spawn_agent":
            agent_id = _require_int(arguments, "id", minimum=1)
            agent_name = arguments.get("name")
            if not isinstance(agent_name, str) or not agent_name.strip():
                raise ValueError("Parameter 'name' must be a non-empty string.")
            color = arguments.get("color", "#3b82f6")
            if not isinstance(color, str) or not color.strip():
                raise ValueError("Parameter 'color' must be a hex color string.")
            x = _optional_number(arguments, "x", 200.0)
            y = _optional_number(arguments, "y", 200.0)
            reply = self.gateway.send(
                {
                    "cmd": "create_agent",
                    "id": agent_id,
                    "name": agent_name,
                    "color": color,
                    "x": x,
                    "y": y,
                }
            )
            return {"status": "ok", "agent_id": agent_id, "name": agent_name, "reply": reply}

        if name == "duopointer_move":
            agent_id = _require_int(arguments, "id", minimum=1)
            x = _require_number(arguments, "x")
            y = _require_number(arguments, "y")
            reply = self.gateway.send({"cmd": "move", "id": agent_id, "x": x, "y": y})
            return {"status": "ok", "agent_id": agent_id, "x": x, "y": y, "reply": reply}

        if name == "duopointer_click":
            agent_id = _require_int(arguments, "id", minimum=1)
            button = _optional_button(arguments)
            hold_ms = _optional_int(arguments, "hold_ms", 25, minimum=0, maximum=5000)
            has_x = "x" in arguments and arguments["x"] is not None
            has_y = "y" in arguments and arguments["y"] is not None
            if has_x != has_y:
                raise ValueError("Parameters 'x' and 'y' must either both be provided or both be omitted.")

            cmds: list[dict[str, Any]] = []
            delays: list[float] = []
            if has_x and has_y:
                x = _require_number(arguments, "x")
                y = _require_number(arguments, "y")
                cmds.append({"cmd": "move", "id": agent_id, "x": x, "y": y})
                delays.append(0.0)
            cmds.append({"cmd": "button", "id": agent_id, "button": button, "pressed": True})
            delays.append(hold_ms / 1000.0)
            cmds.append({"cmd": "button", "id": agent_id, "button": button, "pressed": False})
            delays.append(0.0)

            replies = self.gateway.send_commands(cmds, delays=delays)
            return {"status": "ok", "agent_id": agent_id, "button": button, "replies": replies}

        if name == "duopointer_drag":
            agent_id = _require_int(arguments, "id", minimum=1)
            from_x = _require_number(arguments, "from_x")
            from_y = _require_number(arguments, "from_y")
            to_x = _require_number(arguments, "to_x")
            to_y = _require_number(arguments, "to_y")
            button = _optional_button(arguments)
            steps = _optional_int(arguments, "steps", 10, minimum=1, maximum=200)
            duration_ms = _optional_int(arguments, "duration_ms", 150, minimum=0, maximum=10000)

            step_delay = (duration_ms / 1000.0) / steps if duration_ms > 0 else 0.0
            cmds: list[dict[str, Any]] = [
                {"cmd": "move", "id": agent_id, "x": from_x, "y": from_y},
                {"cmd": "button", "id": agent_id, "button": button, "pressed": True},
            ]
            delays: list[float] = [0.0, step_delay]
            for i in range(1, steps + 1):
                t = i / steps
                mx = from_x + (to_x - from_x) * t
                my = from_y + (to_y - from_y) * t
                cmds.append({"cmd": "move", "id": agent_id, "x": mx, "y": my})
                delays.append(step_delay if i < steps else 0.0)
            cmds.append({"cmd": "button", "id": agent_id, "button": button, "pressed": False})
            delays.append(0.0)

            replies = self.gateway.send_commands(cmds, delays=delays)
            return {
                "status": "ok",
                "agent_id": agent_id,
                "from": [from_x, from_y],
                "to": [to_x, to_y],
                "steps": steps,
                "commands_sent": len(replies),
            }

        if name == "duopointer_scroll":
            agent_id = _require_int(arguments, "id", minimum=1)
            dx = _optional_number(arguments, "dx", 0.0)
            dy = _optional_number(arguments, "dy", 0.0)
            has_x = "x" in arguments and arguments["x"] is not None
            has_y = "y" in arguments and arguments["y"] is not None
            if has_x != has_y:
                raise ValueError("Parameters 'x' and 'y' must either both be provided or both be omitted.")

            cmds = []
            if has_x and has_y:
                cmds.append(
                    {
                        "cmd": "move",
                        "id": agent_id,
                        "x": _require_number(arguments, "x"),
                        "y": _require_number(arguments, "y"),
                    }
                )
            cmds.append({"cmd": "scroll", "id": agent_id, "dx": dx, "dy": dy})
            replies = self.gateway.send_commands(cmds)
            return {"status": "ok", "agent_id": agent_id, "dx": dx, "dy": dy, "replies": replies}

        if name == "duopointer_key":
            agent_id = _require_int(arguments, "id", minimum=1)
            keycode = _require_int(arguments, "keycode", minimum=0)
            action = arguments.get("action", "tap")
            if action not in ("tap", "press", "release"):
                raise ValueError("Parameter 'action' must be 'tap', 'press', or 'release'.")
            hold_ms = _optional_int(arguments, "hold_ms", 20, minimum=0, maximum=5000)

            if action == "tap":
                cmds = [
                    {"cmd": "key", "id": agent_id, "keycode": keycode, "pressed": True},
                    {"cmd": "key", "id": agent_id, "keycode": keycode, "pressed": False},
                ]
                delays = [hold_ms / 1000.0, 0.0]
            elif action == "press":
                cmds = [{"cmd": "key", "id": agent_id, "keycode": keycode, "pressed": True}]
                delays = [0.0]
            else:
                cmds = [{"cmd": "key", "id": agent_id, "keycode": keycode, "pressed": False}]
                delays = [0.0]

            replies = self.gateway.send_commands(cmds, delays=delays)
            return {
                "status": "ok",
                "agent_id": agent_id,
                "keycode": keycode,
                "action": action,
                "replies": replies,
            }

        if name == "duopointer_screenshot":
            path = arguments.get("path")
            if path is None:
                path = os.path.join(
                    tempfile.gettempdir(),
                    f"duopointer-screenshot-{int(time.time() * 1000)}.ppm",
                )
            elif not isinstance(path, str) or not path.strip():
                raise ValueError("Parameter 'path' must be a non-empty string.")
            reply = self.gateway.send({"cmd": "screenshot", "path": path})
            return {"status": "ok", "path": path, "format": "ppm", "reply": reply}

        if name == "duopointer_remove_agent":
            agent_id = _require_int(arguments, "id", minimum=1)
            reply = self.gateway.send({"cmd": "remove_agent", "id": agent_id})
            return {"status": "ok", "agent_id": agent_id, "reply": reply}

        raise KeyError(f"Unknown tool: {name}")

    def handle_request(self, request: Any) -> dict[str, Any] | None:
        if not isinstance(request, dict) or request.get("jsonrpc") != "2.0" or "method" not in request:
            req_id = request.get("id") if isinstance(request, dict) else None
            return _jsonrpc_error(req_id, -32600, "Invalid Request")

        method = request.get("method")
        params = request.get("params") or {}
        has_id = "id" in request
        req_id = request.get("id")

        # JSON-RPC notifications have no "id" and must not receive a response.
        if not has_id:
            return None

        if not isinstance(method, str):
            return _jsonrpc_error(req_id, -32600, "Invalid Request: method must be a string")

        if method == "initialize":
            client_version = params.get("protocolVersion") if isinstance(params, dict) else None
            negotiated = client_version if isinstance(client_version, str) and client_version else PROTOCOL_VERSION
            return _jsonrpc_result(
                req_id,
                {
                    "protocolVersion": negotiated,
                    "capabilities": {"tools": {}},
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": SERVER_VERSION,
                    },
                    "instructions": SERVER_INSTRUCTIONS,
                },
            )

        if method == "ping":
            return _jsonrpc_result(req_id, {})

        if method == "tools/list":
            return _jsonrpc_result(req_id, {"tools": TOOLS})

        if method == "tools/call":
            if not isinstance(params, dict) or not isinstance(params.get("name"), str):
                return _jsonrpc_error(req_id, -32602, "Invalid params: 'name' is required")
            tool_name = params["name"]
            tool_args = params.get("arguments", {})
            try:
                result_obj = self.call_tool(tool_name, tool_args)
                return _jsonrpc_result(
                    req_id,
                    {
                        "content": [
                            {
                                "type": "text",
                                "text": json.dumps(result_obj),
                            }
                        ],
                        "isError": False,
                    },
                )
            except KeyError as exc:
                return _jsonrpc_error(req_id, -32602, str(exc))
            except (ValueError, GatewayError) as exc:
                return _jsonrpc_result(
                    req_id,
                    {
                        "content": [
                            {
                                "type": "text",
                                "text": str(exc),
                            }
                        ],
                        "isError": True,
                    },
                )

        return _jsonrpc_error(req_id, -32601, f"Method not found: {method}")

    def serve_stdio(self, stdin: Any = None, stdout: Any = None) -> None:
        in_stream = stdin if stdin is not None else sys.stdin
        out_stream = stdout if stdout is not None else sys.stdout
        for raw_line in in_stream:
            line = raw_line.strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except json.JSONDecodeError as exc:
                resp = _jsonrpc_error(None, -32700, f"Parse error: {exc}")
            else:
                resp = self.handle_request(msg)
            if resp is not None:
                out_stream.write(json.dumps(resp, separators=(",", ":")) + "\n")
                out_stream.flush()


def _jsonrpc_result(req_id: Any, result: dict[str, Any]) -> dict[str, Any]:
    return {"jsonrpc": "2.0", "id": req_id, "result": result}


def _jsonrpc_error(req_id: Any, code: int, message: str) -> dict[str, Any]:
    return {"jsonrpc": "2.0", "id": req_id, "error": {"code": code, "message": message}}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="DuoPointer stdio MCP server (JSON-RPC 2.0, stdlib only)."
    )
    parser.add_argument(
        "--socket",
        default=os.environ.get("DUOPOINTER_SOCKET", DEFAULT_SOCKET_PATH),
        help=(
            "DuoPointer Agent Input Gateway endpoint: Unix socket path on Linux or "
            f"tcp://host:port on Windows (default: {DEFAULT_SOCKET_PATH})."
        ),
    )
    args = parser.parse_args(argv)
    server = DuoPointerMCPServer(GatewayClient(args.socket))
    server.serve_stdio()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
