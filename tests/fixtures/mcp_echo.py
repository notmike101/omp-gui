"""Disposable newline-delimited MCP stdio echo server."""
import json
from pathlib import Path
import sys


def main():
    trace = Path(sys.argv[1])
    with trace.open("a", encoding="utf-8", buffering=1) as log:
        log.write(json.dumps({"method": "started"}) + "\n")
        for line in sys.stdin:
            request = json.loads(line)
            method = request["method"]
            log.write(json.dumps({"method": method}) + "\n")
            if "id" not in request:
                continue
            if method == "initialize":
                result = {
                    "protocolVersion": request["params"]["protocolVersion"],
                    "capabilities": {"tools": {"listChanged": False}},
                    "serverInfo": {"name": "disposable-echo", "version": "1.0"},
                }
            elif method == "tools/list":
                result = {"tools": [{
                    "name": "echo",
                    "description": "Echo a synthetic message.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {"message": {"type": "string"}},
                        "required": ["message"],
                        "additionalProperties": False,
                    },
                }]}
            elif method == "tools/call":
                assert request["params"]["name"] == "echo"
                message = request["params"]["arguments"]["message"]
                result = {"content": [{"type": "text", "text": message}]}
            elif method == "ping":
                result = {}
            else:
                print(json.dumps({
                    "jsonrpc": "2.0", "id": request["id"],
                    "error": {"code": -32601, "message": "Unknown fixture method"},
                }), flush=True)
                continue
            print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)


if __name__ == "__main__":
    main()
