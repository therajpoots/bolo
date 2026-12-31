"""A small client for the DevTools protocol, to press buttons in Bolo's windows.

Bolo has to be started with ENVIRONMENT for that. Nothing but Python is needed.
"""

import base64
import json
import os
import re
import socket
import struct
import time
import urllib.request

PORT = 9333
ENVIRONMENT = {
    "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": f"--remote-debugging-port={PORT} --remote-allow-origins=*",
}


class Page:
    def __init__(self, address):
        host, path = re.match(r"ws://([^/]+)(/.*)", address).groups()
        name, port = host.split(":")
        self.socket = socket.create_connection((name, int(port)), timeout=30)
        key = base64.b64encode(os.urandom(16)).decode()
        self.socket.sendall(
            (
                f"GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            ).encode()
        )
        self.waiting = b""
        while b"\r\n\r\n" not in self.waiting:
            self.waiting += self.socket.recv(4096)
        self.waiting = self.waiting.split(b"\r\n\r\n", 1)[1]
        self.calls = 0

    def _read(self, count):
        while len(self.waiting) < count:
            piece = self.socket.recv(65536)
            if not piece:
                raise ConnectionError("The window is gone.")
            self.waiting += piece
        result, self.waiting = self.waiting[:count], self.waiting[count:]
        return result

    def _message(self):
        data = b""
        while True:
            first, second = self._read(2)
            length = second & 127
            if length == 126:
                length = struct.unpack(">H", self._read(2))[0]
            elif length == 127:
                length = struct.unpack(">Q", self._read(8))[0]
            data += self._read(length)
            if first & 128:
                return json.loads(data)

    def call(self, method, **parameters):
        self.calls += 1
        body = json.dumps({"id": self.calls, "method": method, "params": parameters}).encode()
        length = len(body)
        if length < 126:
            header = bytes([0x81, 0x80 | length])
        elif length < 65536:
            header = bytes([0x81, 0x80 | 126]) + struct.pack(">H", length)
        else:
            header = bytes([0x81, 0x80 | 127]) + struct.pack(">Q", length)
        mask = os.urandom(4)
        masked = bytes(byte ^ mask[index % 4] for index, byte in enumerate(body))
        self.socket.sendall(header + mask + masked)
        while True:
            message = self._message()
            if message.get("id") == self.calls:
                if "error" in message:
                    raise RuntimeError(message["error"])
                return message["result"]

    def run(self, expression):
        """The value of a piece of JavaScript, waited for if it is a promise."""
        answer = self.call("Runtime.evaluate", expression=expression, awaitPromise=True, returnByValue=True)
        if "exceptionDetails" in answer:
            raise RuntimeError(json.dumps(answer["exceptionDetails"]))
        return answer["result"].get("value")

    def picture(self):
        return base64.b64decode(self.call("Page.captureScreenshot", format="png")["data"])


def pages():
    """Every window there is now."""
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{PORT}/json", timeout=3) as answer:
            return [page for page in json.load(answer) if page["type"] == "page"]
    except OSError:
        return []


def find_page(title, seconds=60):
    """The window with this title, as soon as it is there."""
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        for page in pages():
            if page["title"] == title:
                return Page(page["webSocketDebuggerUrl"])
        time.sleep(0.5)
    raise TimeoutError(f"There is no window called {title}.")
