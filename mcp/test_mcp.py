#!/usr/bin/env python3
"""Unit tests for the DuoPointer stdio MCP server (with mocked Unix socket gateway)."""

from __future__ import annotations

import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from typing import Any

MCP_DIR = Path(__file__).resolve().parent
SERVER_SCRIPT = MCP_DIR / "duopointer_mcp.py"

sys.path.insert(0, str(MCP_DIR))
import duopointer_mcp  # noqa: E402


EXPECTED_SAFETY_RULE = (
    "Only invoke DuoPointer cursor tools when the user explicitly asks to act "
    "with parallel cursors / via DuoPointer. Never take cursor control unprompted."
)

EXPECTED_TOOLS = [
    "duopointer_spawn_agent",
    "duopointer_move",
    "duopointer_click",
    "duopointer_drag",
    "duopointer_scroll",
    "duopointer_key",
    "duopointer_screenshot",
    "duopointer_remove_agent",
]


class MockGatewayServer:
    """Minimal mock matching compositor/src/gateway.rs (AF_UNIX on Linux, loopback TCP on Windows)."""

    def __init__(self, socket_path: str | None) -> None:
        self.received: list[dict[str, Any]] = []
        self._lock = threading.Lock()
        self._stop = threading.Event()
        if socket_path is not None and hasattr(socket, "AF_UNIX"):
            self.socket_path = socket_path
            self._is_unix = True
            self._sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            self._sock.bind(socket_path)
        else:
            self._is_unix = False
            self._sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            self._sock.bind(("127.0.0.1", 0))
            port = self._sock.getsockname()[1]
            self.socket_path = f"tcp://127.0.0.1:{port}"
        self._sock.listen(8)
        self._sock.settimeout(0.1)
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._thread.start()

    def _serve(self) -> None:
        while not self._stop.is_set():
            try:
                conn, _ = self._sock.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            with conn:
                reader = conn.makefile("r", encoding="utf-8")
                for line in reader:
                    trimmed = line.strip()
                    if not trimmed:
                        continue
                    try:
                        cmd = json.loads(trimmed)
                        with self._lock:
                            self.received.append(cmd)
                        reply = {"ok": True, "message": "accepted"}
                    except json.JSONDecodeError as exc:
                        reply = {"ok": False, "message": f"invalid json: {exc}"}
                    conn.sendall((json.dumps(reply) + "\n").encode("utf-8"))

    def clear(self) -> None:
        with self._lock:
            self.received.clear()

    def close(self) -> None:
        self._stop.set()
        try:
            self._sock.close()
        except OSError:
            pass
        self._thread.join(timeout=2.0)
        if self._is_unix and os.path.exists(self.socket_path):
            os.unlink(self.socket_path)


class TestDuoPointerMCP(unittest.TestCase):
    def setUp(self) -> None:
        self.tmpdir = tempfile.TemporaryDirectory(prefix="duopointer-mcp-test-")
        unix_path = os.path.join(self.tmpdir.name, "gateway.sock") if hasattr(socket, "AF_UNIX") else None
        self.mock_gateway = MockGatewayServer(unix_path)
        self.sock_path = self.mock_gateway.socket_path

    def tearDown(self) -> None:
        self.mock_gateway.close()
        self.tmpdir.cleanup()

    def _run_stdio_session(self, messages: list[dict[str, Any] | str]) -> list[dict[str, Any]]:
        stdin_lines = []
        for msg in messages:
            if isinstance(msg, str):
                stdin_lines.append(msg)
            else:
                stdin_lines.append(json.dumps(msg))
        stdin_payload = "\n".join(stdin_lines) + "\n"

        proc = subprocess.run(
            [sys.executable, str(SERVER_SCRIPT), "--socket", self.sock_path],
            input=stdin_payload,
            text=True,
            capture_output=True,
            timeout=10,
            check=True,
        )
        responses = []
        for line in proc.stdout.splitlines():
            if line.strip():
                responses.append(json.loads(line))
        return responses

    def test_initialize_and_tools_list_enforce_safety_rule(self) -> None:
        responses = self._run_stdio_session(
            [
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": {},
                        "clientInfo": {"name": "test-client", "version": "1.0"},
                    },
                },
                {
                    "jsonrpc": "2.0",
                    "method": "notifications/initialized",
                },
                {
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "ping",
                },
                {
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/list",
                },
            ]
        )

        # Notification must not produce a response -> exactly 3 responses.
        self.assertEqual(len(responses), 3)

        init_resp = responses[0]
        self.assertEqual(init_resp["id"], 1)
        self.assertEqual(init_resp["result"]["protocolVersion"], "2024-11-05")
        self.assertEqual(init_resp["result"]["serverInfo"]["name"], "duopointer-mcp")
        self.assertIn(EXPECTED_SAFETY_RULE, init_resp["result"]["instructions"])

        ping_resp = responses[1]
        self.assertEqual(ping_resp["id"], 2)
        self.assertEqual(ping_resp["result"], {})

        tools_resp = responses[2]
        self.assertEqual(tools_resp["id"], 3)
        tools = tools_resp["result"]["tools"]
        tool_names = [t["name"] for t in tools]
        self.assertEqual(tool_names, EXPECTED_TOOLS)

        for tool in tools:
            self.assertIn(
                EXPECTED_SAFETY_RULE,
                tool["description"],
                f"Tool {tool['name']} is missing the mandatory safety rule",
            )
            self.assertEqual(tool["inputSchema"]["type"], "object")

    def test_tools_call_end_to_end_all_tools(self) -> None:
        screenshot_path = os.path.join(self.tmpdir.name, "shot.ppm")
        requests = [
            {
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "duopointer_spawn_agent",
                    "arguments": {"id": 1, "name": "Agent 1", "color": "#10b981", "x": 100, "y": 150},
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "duopointer_move",
                    "arguments": {"id": 1, "x": 320.5, "y": 240.5},
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "duopointer_click",
                    "arguments": {"id": 1, "x": 400, "y": 300, "button": "right", "hold_ms": 0},
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 13,
                "method": "tools/call",
                "params": {
                    "name": "duopointer_drag",
                    "arguments": {
                        "id": 1,
                        "from_x": 10,
                        "from_y": 20,
                        "to_x": 50,
                        "to_y": 60,
                        "button": "left",
                        "steps": 2,
                        "duration_ms": 0,
                    },
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 14,
                "method": "tools/call",
                "params": {
                    "name": "duopointer_scroll",
                    "arguments": {"id": 1, "dx": 0, "dy": -30, "x": 400, "y": 300},
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 15,
                "method": "tools/call",
                "params": {
                    "name": "duopointer_key",
                    "arguments": {"id": 1, "keycode": 28, "action": "tap", "hold_ms": 0},
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 16,
                "method": "tools/call",
                "params": {
                    "name": "duopointer_screenshot",
                    "arguments": {"path": screenshot_path},
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 17,
                "method": "tools/call",
                "params": {
                    "name": "duopointer_remove_agent",
                    "arguments": {"id": 1},
                },
            },
        ]

        responses = self._run_stdio_session(requests)
        self.assertEqual(len(responses), len(requests))
        for resp in responses:
            self.assertNotIn("error", resp)
            self.assertFalse(resp["result"]["isError"], f"Unexpected tool error: {resp}")

        self.assertEqual(
            self.mock_gateway.received,
            [
                {"cmd": "create_agent", "id": 1, "name": "Agent 1", "color": "#10b981", "x": 100.0, "y": 150.0},
                {"cmd": "move", "id": 1, "x": 320.5, "y": 240.5},
                {"cmd": "move", "id": 1, "x": 400.0, "y": 300.0},
                {"cmd": "button", "id": 1, "button": "right", "pressed": True},
                {"cmd": "button", "id": 1, "button": "right", "pressed": False},
                {"cmd": "move", "id": 1, "x": 10.0, "y": 20.0},
                {"cmd": "button", "id": 1, "button": "left", "pressed": True},
                {"cmd": "move", "id": 1, "x": 30.0, "y": 40.0},
                {"cmd": "move", "id": 1, "x": 50.0, "y": 60.0},
                {"cmd": "button", "id": 1, "button": "left", "pressed": False},
                {"cmd": "move", "id": 1, "x": 400.0, "y": 300.0},
                {"cmd": "scroll", "id": 1, "dx": 0.0, "dy": -30.0},
                {"cmd": "key", "id": 1, "keycode": 28, "pressed": True},
                {"cmd": "key", "id": 1, "keycode": 28, "pressed": False},
                {"cmd": "screenshot", "path": screenshot_path},
                {"cmd": "remove_agent", "id": 1},
            ],
        )

    def test_error_handling_and_validation(self) -> None:
        responses = self._run_stdio_session(
            [
                "{not-valid-json",
                {"jsonrpc": "2.0", "id": 1, "method": "unknown/method"},
                {
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {"name": "duopointer_nonexistent", "arguments": {}},
                },
                {
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {"name": "duopointer_spawn_agent", "arguments": {"id": 0, "name": "Human"}},
                },
            ]
        )

        self.assertEqual(responses[0]["error"]["code"], -32700)
        self.assertEqual(responses[1]["error"]["code"], -32601)
        self.assertEqual(responses[2]["error"]["code"], -32602)
        self.assertTrue(responses[3]["result"]["isError"])
        self.assertIn(">= 1", responses[3]["result"]["content"][0]["text"])

    def test_missing_gateway_socket_returns_tool_error(self) -> None:
        missing_sock = os.path.join(self.tmpdir.name, "does-not-exist.sock")
        server = duopointer_mcp.DuoPointerMCPServer(duopointer_mcp.GatewayClient(missing_sock))
        resp = server.handle_request(
            {
                "jsonrpc": "2.0",
                "id": 99,
                "method": "tools/call",
                "params": {"name": "duopointer_move", "arguments": {"id": 1, "x": 10, "y": 20}},
            }
        )
        assert resp is not None
        self.assertTrue(resp["result"]["isError"])
        self.assertIn("Cannot connect to DuoPointer gateway", resp["result"]["content"][0]["text"])

    def test_tcp_loopback_gateway_transport(self) -> None:
        received: list[dict[str, Any]] = []
        srv_sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        srv_sock.bind(("127.0.0.1", 0))
        port = srv_sock.getsockname()[1]
        srv_sock.listen(4)
        srv_sock.settimeout(2.0)

        def accept_one() -> None:
            try:
                conn, _ = srv_sock.accept()
                with conn:
                    reader = conn.makefile("r", encoding="utf-8")
                    for line in reader:
                        line = line.strip()
                        if not line:
                            continue
                        received.append(json.loads(line))
                        conn.sendall(b'{"ok":true,"message":"accepted"}\n')
            finally:
                srv_sock.close()

        t = threading.Thread(target=accept_one, daemon=True)
        t.start()
        try:
            server = duopointer_mcp.DuoPointerMCPServer(
                duopointer_mcp.GatewayClient(f"tcp://127.0.0.1:{port}")
            )
            resp = server.handle_request(
                {
                    "jsonrpc": "2.0",
                    "id": 101,
                    "method": "tools/call",
                    "params": {
                        "name": "duopointer_spawn_agent",
                        "arguments": {"id": 1, "name": "AI 01", "color": "#22c55e", "x": 150, "y": 250},
                    },
                }
            )
            assert resp is not None
            self.assertFalse(resp["result"]["isError"])
            t.join(timeout=2.0)
            self.assertEqual(len(received), 1)
            self.assertEqual(received[0]["cmd"], "create_agent")
            self.assertEqual(received[0]["id"], 1)
        finally:
            t.join(timeout=2.0)


if __name__ == "__main__":
    unittest.main()
