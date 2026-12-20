#!/usr/bin/env python3
"""A minimal Kumikit client, and the conformance kit's smoke test.

It starts the kit's core with `kumikit bridge --start` and speaks the protocol over the
bridge's stdin and stdout (JSON-RPC 2.0, one message per line). It installs an agent that
replays a recorded transcript, opens a workspace, runs one turn and prints the events.
Everything lives in a temporary directory that is removed at the end.

Usage: python3 examples/hello.py [kit directory]   (Python 3.9 or newer, no packages)
"""

import json
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

TIMEOUT_S = 60

# An agent provider declared in a plugin manifest: the bundled provider-acp plugin runs
# `fake-acp-agent replay <transcript>` as an ACP agent (docs/spec/05-providers.md).
AGENT_MANIFEST = """id = "test.recorded"
name = "Recorded agent"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[permissions]
spawn = ["fake-acp-agent"]
[contributes]
providers = [{ id = "agent", name = "Recorded agent", acp = { command = "fake-acp-agent", args = ["replay", @TRANSCRIPT@] } }]
"""


class Client:
    """One connection: requests with increasing ids, notifications kept in order."""

    def __init__(self, argv, env):
        self.proc = subprocess.Popen(
            argv,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=env,
            text=True,
            encoding="utf-8",
        )
        self.lines = queue.Queue()
        self.next_id = 1
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            self.lines.put(line)
        self.lines.put(None)

    def receive(self):
        line = self.lines.get(timeout=TIMEOUT_S)
        if line is None:
            raise RuntimeError("the core closed the connection")
        message = json.loads(line)
        if message.get("jsonrpc") != "2.0":
            raise RuntimeError(f"not JSON-RPC 2.0: {line}")
        return message

    def call(self, method, params, on_notification=None):
        """Sends a request and returns its result; notifications go to the callback."""
        request_id = self.next_id
        self.next_id += 1
        request = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}
        self.proc.stdin.write(json.dumps(request) + "\n")
        self.proc.stdin.flush()
        while True:
            message = self.receive()
            if "id" not in message:
                if on_notification:
                    on_notification(message)
                continue
            if message["id"] != request_id:
                raise RuntimeError(f"unexpected response: {message}")
            if "error" in message:
                error = message["error"]
                raise RuntimeError(f"{method}: {error['data']['code']}: {error['message']}")
            return message["result"]


def main():
    # Absolute: the kit's bin directory goes on the core's PATH, and a relative PATH entry
    # does not resolve for the core's child processes (the agent would not be found).
    kit = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent).resolve()
    exe = ".exe" if os.name == "nt" else ""
    kumikit = str(kit / "bin" / f"kumikit{exe}")
    work = Path(tempfile.mkdtemp(prefix="kk-conformance-"))
    data, project, agent = work / "data", work / "project", work / "agent"
    project.mkdir()
    (project / "README.md").write_text("# Demo\n", encoding="utf-8")
    agent.mkdir()
    transcript = json.dumps(str(kit / "transcripts" / "claude-text.jsonl"))
    (agent / "plugin.toml").write_text(
        AGENT_MANIFEST.replace("@TRANSCRIPT@", transcript), encoding="utf-8"
    )
    socket = (
        rf"\\.\pipe\kumikit-conformance-{os.getpid()}"
        if os.name == "nt"
        else str(work / "core.sock")
    )
    env = dict(os.environ)
    # The core finds `fake-acp-agent` on its PATH, and keeps its files in `work`.
    env["PATH"] = os.pathsep.join([str(kit / "bin"), env.get("PATH", "")])
    env["KUMIKIT_HOME"] = str(work / "home")
    core = ["--socket", socket]
    client = None
    try:
        client = Client(
            [kumikit, "bridge", *core, "--start", "--data-dir", str(data),
             "--bundled-plugins", str(kit / "core-plugins"),
             # Exit when no client is left, even if this script fails half way.
             "--exit-when-idle-ms", "1000"],
            env,
        )
        hello = client.call(
            "core.hello",
            {"protocol": protocol_version(kit), "client": {"name": "hello.py", "version": "0.1.0"}},
        )
        print(f"connected: core {hello['core']['version']}, protocol {hello['protocol']}")

        subprocess.run(
            [kumikit, "plugin", *core, "add", str(agent), "--yes"],
            env=env, check=True, stdout=subprocess.DEVNULL,
        )
        # The core installs its bundled plugins (here the ACP backend) in the background
        # after it starts, so wait until the provider is listed.
        wait_for_provider(client, "test.recorded/agent")
        workspace = client.call("workspace.open", {"path": str(project)})["workspace"]
        thread = client.call(
            "thread.create", {"workspace": workspace["id"], "provider": "test.recorded/agent"}
        )["thread"]
        topic = f"thread:{thread['id']}"
        client.call("events.subscribe", {"topic": topic, "after": 0})

        ended = []

        def on_event(message):
            if message["method"] != "events.event" or message["params"]["topic"] != topic:
                return
            event = message["params"]
            print(f"  {event['seq']:>3} {event['kind']}")
            if event["kind"] == "turn.ended":
                ended.append(event["data"])

        client.call("thread.send", {"thread": thread["id"], "input": {"text": "Say hello."}}, on_event)
        while not ended:
            on_event(client.receive())
        outcome = ended[0]["outcome"]
        print(f"turn ended: {outcome}")
        if outcome != "done":
            # Show why the turn failed: the event's data and the logs the core kept of the
            # agent and the ACP backend, so a failing run in CI says what went wrong.
            print(json.dumps(ended[0], indent=2))
            for plugin in ("test.recorded", "kumikit.provider-acp"):
                print(f"--- logs of {plugin}")
                subprocess.run(
                    [kumikit, "plugin", *core, "logs", plugin],
                    env=env, check=False,
                )
        client.call("core.shutdown", {})
        if outcome != "done":
            sys.exit(1)
    finally:
        if client:
            client.proc.stdin.close()
            client.proc.wait(timeout=TIMEOUT_S)
        shutil.rmtree(work, ignore_errors=True)


def wait_for_provider(client, provider):
    deadline = time.monotonic() + TIMEOUT_S
    while True:
        providers = client.call("provider.list", {})["providers"]
        if any(p["id"] == provider for p in providers):
            return
        if time.monotonic() > deadline:
            raise RuntimeError(f"no provider {provider} after {TIMEOUT_S} s")
        time.sleep(0.2)


def protocol_version(kit):
    """The protocol version this kit's schema describes (`x-protocolVersion`)."""
    schema = json.loads((kit / "protocol" / "protocol.schema.json").read_text(encoding="utf-8"))
    return schema["x-protocolVersion"]


if __name__ == "__main__":
    main()
