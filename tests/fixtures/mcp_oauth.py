"""Disposable loopback MCP resource, OAuth issuer and headless browser stand-in."""

import base64
import hashlib
import http.server
import json
import socket
import sys
import threading
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import ProxyHandler, build_opener


CLIENT = "omp-oauth-fixture"
SCOPE = "fixture:read"
CALLBACK = "/omp-fixture-callback"


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def reply(self, status, data=None, **headers):
        content = json.dumps(data).encode() if data is not None else b""
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(content)))
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(content)

    @property
    def origin(self):
        return f"http://127.0.0.1:{self.server.server_port}"

    def permitted(self):
        if self.server.access and self.headers.get("Authorization") == "Bearer " + self.server.access:
            return True
        self.reply(401, **{"WWW-Authenticate":
            f'Bearer resource_metadata="{self.origin}/.well-known/oauth-protected-resource/mcp"'})
        return False

    def do_GET(self):
        route = urlsplit(self.path)
        if route.path in ("/.well-known/oauth-protected-resource/mcp", "/.well-known/oauth-protected-resource"):
            self.reply(200, {"resource": self.origin + "/mcp", "authorization_servers": [self.origin],
                             "scopes_supported": [SCOPE]})
        elif route.path == "/.well-known/oauth-authorization-server":
            self.reply(200, {"issuer": self.origin, "authorization_endpoint": self.origin + "/authorize",
                             "token_endpoint": self.origin + "/token", "response_types_supported": ["code"],
                             "code_challenge_methods_supported": ["S256"],
                             "token_endpoint_auth_methods_supported": ["none"]})
        elif route.path == "/authorize":
            query = parse_qs(route.query)
            redirect = f"http://127.0.0.1:{self.server.callback_port}{CALLBACK}"
            assert query["redirect_uri"] == [redirect]
            assert query["client_id"] == [CLIENT] and query["scope"] == [SCOPE]
            assert query["response_type"] == ["code"] and query["code_challenge_method"] == ["S256"]
            code = f"fixture-code-{self.server.grants + 1}"
            self.server.codes[code] = query["code_challenge"][0]
            self.reply(302, Location=redirect + "?" + urlencode({"state": query["state"][0], "code": code}))
        elif route.path == "/observations":
            self.reply(200, {"grants": self.server.grants, "authenticated_lists": self.server.lists,
                             "callback_port": self.server.callback_port})
        elif route.path == "/mcp":
            if self.permitted():
                self.reply(405, Allow="POST")
        else:
            self.reply(404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/token":
            fields = parse_qs(body.decode())
            assert fields["grant_type"] == ["authorization_code"] and fields["client_id"] == [CLIENT]
            verifier = base64.urlsafe_b64encode(hashlib.sha256(fields["code_verifier"][0].encode()).digest())
            assert self.server.codes.pop(fields["code"][0]) == verifier.decode().rstrip("=")
            self.server.grants += 1
            self.server.access = f"fixture-access-{self.server.grants}"
            self.reply(200, {"access_token": self.server.access, "token_type": "Bearer",
                             "scope": SCOPE, "expires_in": 3600})
            return
        if self.path != "/mcp":
            self.reply(404)
            return
        if not self.permitted():
            return
        message = json.loads(body)
        method = message["method"]
        if method == "initialize":
            result = {"protocolVersion": message["params"]["protocolVersion"], "capabilities": {"tools": {}},
                      "serverInfo": {"name": "OAuth fixture", "version": "0.1.0"}}
        elif method == "tools/list":
            self.server.lists += 1
            result = {"tools": [{"name": "protected_echo", "description": "A fixture tool.",
                                 "inputSchema": {"type": "object"}}]}
        elif "id" not in message:
            self.reply(202)
            return
        else:
            self.reply(200, {"jsonrpc": "2.0", "id": message["id"],
                             "error": {"code": -32601, "message": "Method not found"}})
            return
        self.reply(200, {"jsonrpc": "2.0", "id": message["id"], "result": result})


def main():
    if len(sys.argv) > 1:
        origin, url = sys.argv[1:]
        assert urlsplit(url)._replace(query="", fragment="").geturl() == origin + "/authorize"
        with build_opener(ProxyHandler({})).open(url, timeout=10) as result:
            assert result.status == 200 and urlsplit(result.url).path == CALLBACK
        return
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            server.callback_port = probe.getsockname()[1]
        server.codes, server.access = {}, None
        server.grants = server.lists = 0
        threading.Thread(target=lambda: (sys.stdin.readline(), server.shutdown()), daemon=True).start()
        print(server.server_port, flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
