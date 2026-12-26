import json
import os
import socket
import subprocess
import sys
import time

with socket.socket() as probe:
    probe.bind(("127.0.0.1", 0))
    port = probe.getsockname()[1]

with open("official-bench.log", "wb") as log:
    process = subprocess.Popen(
        ["/Applications/DesignCraft.app/Contents/MacOS/DesignCraft", "--control", str(port)],
        env={**os.environ, "DESIGNCRAFT_NO_PREFS": "1"},
        stdout=log,
        stderr=log,
    )
    try:
        deadline = time.monotonic() + 25
        while True:
            try:
                connection = socket.create_connection(("127.0.0.1", port), timeout=10)
                break
            except ConnectionRefusedError:
                if process.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("DesignCraft isolated benchmark window did not start")
                time.sleep(0.2)
        with connection, connection.makefile("rwb") as stream:
            def call(method, params):
                request = {"id": 1, "method": method, "params": params}
                stream.write(json.dumps(request).encode() + b"\n")
                stream.flush()
                reply = json.loads(stream.readline())
                if not reply.get("ok"):
                    raise RuntimeError(reply.get("error", "Control request failed"))
                return reply["result"]

            start = time.perf_counter()
            call("engine.execute", {"command": "file.open", "params": {"path": sys.argv[1]}})
            opened = time.perf_counter()
            for page in range(3):
                call("ui.render", {"page": page, "scale": 1.5})
            finished = time.perf_counter()
            print(f"official open_ms={(opened-start)*1000:.1f} render_3_pages_ms={(finished-opened)*1000:.1f}")
            call("app.quit", {})
    finally:
        if process.poll() is None:
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.terminate()
                process.wait(timeout=5)
