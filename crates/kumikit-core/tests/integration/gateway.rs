//! The tool gateway against the real binary (`docs/spec/03-kernel.md#tool-gateway`): a
//! provider session granted `tools` gets an `mcp-server` record; the agent (here, the
//! test) starts `kumikit mcp` with it and calls plugin tools over MCP during a turn. Write
//! tools wait for an approval; tokens die with their session; no grant, no gateway.

// Integration-test crate: clippy's allow-*-in-tests does not cover helper functions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{Value, json};
use support::{Client, Core, DEADLINE, Dirs, PROBE_MANIFEST, install, kkp};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

async fn within<F: Future<Output = ()>>(f: F) {
    tokio::time::timeout(DEADLINE, f)
        .await
        .expect("test exceeded its deadline");
}

fn bin_dir() -> PathBuf {
    Path::new(kumikit_test_plugins::FAKE_ACP_AGENT)
        .parent()
        .unwrap()
        .to_owned()
}

fn probe(dirs: &Dirs, tools: bool) -> PathBuf {
    let manifest = if tools {
        PROBE_MANIFEST.replace(
            "spawn = [\"fake-acp-agent\"]",
            "spawn = [\"fake-acp-agent\"]\ntools = true",
        )
    } else {
        PROBE_MANIFEST.to_owned()
    };
    let wasm = std::fs::read(kumikit_test_plugins::PROBE_WASM).unwrap();
    kkp(
        dirs,
        if tools { "probe-tools" } else { "probe-plain" },
        &manifest,
        &[("plugin.wasm", &wasm)],
    )
}

fn tool_plugin(dirs: &Dirs) -> PathBuf {
    let src = Path::new(kumikit_test_plugins::TOOL_DIR);
    let manifest = std::fs::read_to_string(src.join("plugin.toml")).unwrap();
    let wasm = std::fs::read(kumikit_test_plugins::TOOL_WASM).unwrap();
    let echo = std::fs::read(src.join("tools/echo.json")).unwrap();
    let empty = std::fs::read(src.join("tools/empty.json")).unwrap();
    std::fs::create_dir_all(dirs.root().join("tool-src/tools")).unwrap();
    kkp(
        dirs,
        "tool",
        &manifest,
        &[
            ("plugin.wasm", &wasm),
            ("tools/echo.json", &echo),
            ("tools/empty.json", &empty),
        ],
    )
}

fn threads_plugin(dirs: &Dirs) -> PathBuf {
    let src = Path::new(kumikit_test_plugins::THREADS_DIR);
    let manifest = std::fs::read_to_string(src.join("plugin.toml")).unwrap();
    let wasm = std::fs::read(kumikit_test_plugins::THREADS_WASM).unwrap();
    let schemas: Vec<(String, Vec<u8>)> = std::fs::read_dir(src.join("tools"))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = format!("tools/{}", entry.file_name().to_string_lossy());
            let bytes = std::fs::read(entry.path()).unwrap();
            (name, bytes)
        })
        .collect();
    let mut files: Vec<(&str, &[u8])> = vec![("plugin.wasm", &wasm)];
    for (name, bytes) in &schemas {
        files.push((name.as_str(), bytes.as_slice()));
    }
    std::fs::create_dir_all(dirs.root().join("threads-src/tools")).unwrap();
    kkp(dirs, "threads", &manifest, &files)
}

/// The agent's side: `kumikit mcp` started as the record says.
struct Agent {
    child: Child,
    stdin: ChildStdin,
    stdout: tokio::io::Lines<BufReader<ChildStdout>>,
    next: u64,
}

impl Agent {
    fn start(record: &Value) -> Agent {
        let mut cmd = Command::new(record["command"].as_str().unwrap());
        for a in record["args"].as_array().unwrap() {
            cmd.arg(a.as_str().unwrap());
        }
        for (k, v) in record["env"].as_object().unwrap() {
            cmd.env(k, v.as_str().unwrap());
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        Agent {
            child,
            stdin,
            stdout,
            next: 1,
        }
    }

    /// Sends a request and returns its response, skipping notifications.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        loop {
            let line = self
                .stdout
                .next_line()
                .await
                .unwrap()
                .expect("kumikit mcp ended");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == json!(id) {
                return v;
            }
        }
    }

    /// Reads until a notification named `method` arrives.
    async fn notification(&mut self, method: &str) {
        loop {
            let line = self
                .stdout
                .next_line()
                .await
                .unwrap()
                .expect("kumikit mcp ended");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["method"] == method {
                return;
            }
        }
    }

    async fn tool(&mut self, name: &str, args: Value) -> Value {
        self.call("tools/call", json!({ "name": name, "arguments": args }))
            .await["result"]
            .clone()
    }
}

/// Starts a thread on the probe and returns it with its `mcp-server` record (or null).
async fn session(c: &mut Client, ws: &Value) -> (String, Value) {
    let thread = c
        .call(
            "thread.create",
            json!({ "workspace": ws, "provider": "test.probe/probe", "model": "probe" }),
        )
        .await["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    c.call(
        "events.subscribe",
        json!({ "topic": format!("thread:{thread}"), "after": 0 }),
    )
    .await;
    c.call(
        "thread.send",
        json!({ "thread": thread, "input": { "text": format!("mcp-info {thread}") } }),
    )
    .await;
    let events = c.events_until("turn.ended").await;
    let done = events.iter().find(|e| e["kind"] == "text.done").unwrap();
    let record: Value = serde_json::from_str(done["data"]["text"].as_str().unwrap()).unwrap();
    (thread, record)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_calls_plugin_tools_through_the_gateway() {
    within(async {
        let dirs = Dirs::new();
        let (_core, _) = Core::start_with_path(&dirs, Some(&bin_dir())).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe(&dirs, true)).await;
        install(&mut c, &tool_plugin(&dirs)).await;
        let ws = c.call("workspace.open", json!({ "path": dirs.workspace() })).await["workspace"].clone();
        let (thread, record) = session(&mut c, &ws["id"]).await;
        assert_eq!(record["name"], "kumikit");
        assert_eq!(record["args"][0], "mcp");
        assert!(record["env"]["KUMIKIT_MCP_TOKEN"].as_str().unwrap().len() >= 64);

        let mut agent = Agent::start(&record);
        let init = agent.call("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } })).await;
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(init["result"]["serverInfo"]["name"], "kumikit");
        assert!(
            init["result"]["instructions"]
                .as_str()
                .is_some_and(|s| s.contains("Kumikit")),
            "initialize returns gateway instructions when tools are offered: {init}"
        );
        let list = agent.call("tools/list", json!({})).await;
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["test_tool__echo", "test_tool__cwd", "test_tool__touch"]);

        // Outside a turn nothing runs.
        let r = agent.tool("test_tool__echo", json!({ "text": "hi" })).await;
        assert_eq!(r["isError"], true, "{r}");

        // During a turn (the probe hangs until cancelled), read tools just run.
        c.call("thread.send", json!({ "thread": thread, "input": { "text": "hang" } })).await;
        c.events_until("turn.started").await;
        let r = agent.tool("test_tool__echo", json!({ "text": "hi" })).await;
        assert_eq!(r["content"][0]["text"], "hi", "{r}");
        assert_eq!(r["structuredContent"]["thread"], thread.as_str());
        let r = agent.tool("test_tool__echo", json!({ "nope": 1 })).await;
        assert!(r["content"][0]["text"].as_str().unwrap().contains("invalid arguments"), "{r}");
        let r = agent.tool("test_tool__cwd", json!({})).await;
        assert_eq!(
            std::fs::canonicalize(r["content"][0]["text"].as_str().unwrap()).unwrap(),
            std::fs::canonicalize(ws["root"].as_str().unwrap()).unwrap(),
            "the tool acts in the thread's workspace"
        );
        let events = c.events_until("tool.finished").await;
        let started = events.iter().find(|e| e["kind"] == "tool.started").unwrap();
        assert_eq!(started["data"]["source"], json!({ "plugin": "test.tool", "tool": "echo" }));

        // A write tool waits for an approval.
        let pending = tokio::spawn(async move {
            let r = agent.tool("test_tool__touch", json!({ "text": "x" })).await;
            (agent, r)
        });
        let events = c.events_until("approval.requested").await;
        let approval = events.last().unwrap()["data"]["approval"].clone();
        assert_eq!(approval["kind"], "tool");
        assert_eq!(approval["detail"]["tool"], "test_tool__touch");
        c.call("thread.respondApproval", json!({ "approval": approval["id"], "decision": "allow_always" })).await;
        let (mut agent, r) = pending.await.unwrap();
        assert_eq!(r["content"][0]["text"], "touched x", "{r}");
        // `allow_always` covers it in this thread from now on.
        let r = agent.tool("test_tool__touch", json!({ "text": "y" })).await;
        assert_eq!(r["content"][0]["text"], "touched y", "{r}");

        c.call("thread.cancel", json!({ "thread": thread })).await;
        c.events_until("turn.ended").await;
        let r = agent.tool("test_tool__echo", json!({ "text": "late" })).await;
        assert_eq!(r["isError"], true, "{r}");

        // Disabling the provider ends its sessions, and with them the token.
        drop(agent);
        c.call("plugin.disable", json!({ "plugin": "test.probe" })).await;
        let mut stale = Agent::start(&record);
        let out = stale.child.wait().await.unwrap();
        assert!(!out.success(), "a stale token must be refused");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_write_tool_does_not_run() {
    within(async {
        let dirs = Dirs::new();
        let (_core, _) = Core::start_with_path(&dirs, Some(&bin_dir())).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe(&dirs, true)).await;
        install(&mut c, &tool_plugin(&dirs)).await;
        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]
            .clone();
        let (thread, record) = session(&mut c, &ws["id"]).await;
        let mut agent = Agent::start(&record);
        agent
            .call(
                "initialize",
                json!({ "protocolVersion": "2025-11-25", "capabilities": {} }),
            )
            .await;
        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "hang" } }),
        )
        .await;
        c.events_until("turn.started").await;
        let pending =
            tokio::spawn(
                async move { agent.tool("test_tool__touch", json!({ "text": "x" })).await },
            );
        let events = c.events_until("approval.requested").await;
        let approval = events.last().unwrap()["data"]["approval"]["id"].clone();
        c.call(
            "thread.respondApproval",
            json!({ "approval": approval, "decision": "deny" }),
        )
        .await;
        let r = pending.await.unwrap();
        assert_eq!(r["isError"], true, "{r}");
        let events = c.events_until("tool.finished").await;
        assert_eq!(events.last().unwrap()["data"]["ok"], false);
        assert_eq!(
            events.last().unwrap()["data"]["result"],
            json!({ "denied": true })
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_tools_grant_no_gateway_and_bad_tokens_are_refused() {
    within(async {
        let dirs = Dirs::new();
        let (_core, _) = Core::start_with_path(&dirs, Some(&bin_dir())).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe(&dirs, false)).await;
        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]
            .clone();
        let (_thread, record) = session(&mut c, &ws["id"]).await;
        assert_eq!(
            record,
            Value::Null,
            "a provider without `tools` gets no gateway"
        );

        let mut bogus = Agent::start(&json!({
            "command": env!("CARGO_BIN_EXE_kumikit"),
            "args": ["mcp", "--socket", dirs.address],
            "env": { "KUMIKIT_MCP_TOKEN": "0".repeat(64) },
        }));
        let out = bogus.child.wait().await.unwrap();
        assert!(!out.success());
        let mut err = String::new();
        use tokio::io::AsyncReadExt;
        bogus
            .child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .await
            .unwrap();
        assert!(err.contains("refused the tool gateway"), "{err}");

        // gateway.attach anywhere but first is refused too.
        let r = c.request("gateway.attach", json!({ "token": "x" })).await;
        assert_eq!(r["error"]["data"]["code"], "invalid_request");
    })
    .await;
}

/// The whole chain: provider-acp passes the gateway to its agent (the fake agent, replaying
/// a script with an MCP step), the agent calls a plugin tool, and the answer reaches the
/// transcript, logged with its source.
#[tokio::test(flavor = "multi_thread")]
async fn an_acp_agent_gets_the_gateway_from_its_provider() {
    within(async {
        let dirs = Dirs::new();
        let (_core, _) = Core::start_with_path(&dirs, Some(&bin_dir())).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &support::provider_acp_kkp(&dirs)).await;
        install(&mut c, &tool_plugin(&dirs)).await;
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/acp-gateway.jsonl")
            .to_string_lossy()
            .replace('\\', "\\\\");
        let manifest = format!(
            "id = \"test.gateway-agent\"\nname = \"Gateway agent\"\nversion = \"0.1.0\"\nkind = [\"provider\"]\napi = \"^0.6\"\n\
             [permissions]\nspawn = [\"fake-acp-agent\"]\ntools = true\n\
             [contributes]\nproviders = [{{ id = \"agent\", name = \"Agent\", acp = {{ command = \"fake-acp-agent\", args = [\"replay\", \"{script}\"] }} }}]\n"
        );
        install(&mut c, &kkp(&dirs, "gateway-agent", &manifest, &[])).await;
        let ws = c.call("workspace.open", json!({ "path": dirs.workspace() })).await["workspace"].clone();
        let thread = c
            .call("thread.create", json!({ "workspace": ws["id"], "provider": "test.gateway-agent/agent" }))
            .await["thread"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        c.call("events.subscribe", json!({ "topic": format!("thread:{thread}"), "after": 0 })).await;
        c.call("thread.send", json!({ "thread": thread, "input": { "text": "where are you?" } })).await;
        let events = c.events_until("turn.ended").await;
        assert_eq!(events.last().unwrap()["data"]["outcome"], "done", "{events:?}");
        let started = events.iter().find(|e| e["kind"] == "tool.started").expect("a gateway call");
        assert_eq!(started["data"]["source"], json!({ "plugin": "test.tool", "tool": "cwd" }));
        let said: String = events
            .iter()
            .filter(|e| e["kind"] == "text.delta")
            .map(|e| e["data"]["text"].as_str().unwrap())
            .collect();
        assert_eq!(
            std::fs::canonicalize(said.trim()).unwrap(),
            std::fs::canonicalize(ws["root"].as_str().unwrap()).unwrap(),
            "the agent says what the tool answered: {said}"
        );
    })
    .await;
}

/// End-to-end through the real core and MCP gateway: `kumikit.threads`'s `list_models`
/// and `start_thread` tools discover providers/models/options and spawn side threads with
/// chosen models, settings, creation titles, and bounded permission modes (ADRs 0034, 0036).
#[tokio::test(flavor = "multi_thread")]
async fn kumikit_threads_list_models_and_start_thread_end_to_end() {
    within(async {
        let dirs = Dirs::new();
        let (_core, _) = Core::start_with_path(&dirs, Some(&bin_dir())).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe(&dirs, true)).await;
        install(&mut c, &threads_plugin(&dirs)).await;

        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]
            .clone();

        // Parent thread with `accept_edits`: spawned side threads inherit `accept_edits`
        // by default (ADR 0038) and still cannot escalate to `full_access`.
        let parent = c
            .call(
                "thread.create",
                json!({
                    "workspace": ws["id"],
                    "provider": "test.probe/probe",
                    "model": "probe",
                    "title": "Coordinator",
                    "permissionMode": "accept_edits"
                }),
            )
            .await["thread"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        c.call(
            "events.subscribe",
            json!({ "topic": format!("thread:{parent}"), "after": 0 }),
        )
        .await;
        c.call(
            "thread.send",
            json!({ "thread": parent, "input": { "text": format!("mcp-info {parent}") } }),
        )
        .await;
        let events = c.events_until("turn.ended").await;
        let done = events.iter().find(|e| e["kind"] == "text.done").unwrap();
        let record: Value = serde_json::from_str(done["data"]["text"].as_str().unwrap()).unwrap();

        let mut agent = Agent::start(&record);
        let init = agent
            .call(
                "initialize",
                json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }),
            )
            .await;
        let instructions = init["result"]["instructions"]
            .as_str()
            .expect("initialize includes plugin tool-instructions");
        assert!(instructions.contains("## kumikit.threads"), "{instructions}");
        assert!(
            instructions.contains("kumikit_threads__list_models"),
            "{instructions}"
        );
        assert!(
            instructions.contains("kumikit_threads__start_thread"),
            "{instructions}"
        );
        let list = agent.call("tools/list", json!({})).await;
        let tool_names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(tool_names.contains(&"kumikit_threads__list_models"), "{tool_names:?}");
        assert!(tool_names.contains(&"kumikit_threads__start_thread"), "{tool_names:?}");

        // Start a running turn on the parent so MCP tools are permitted.
        c.call(
            "thread.send",
            json!({ "thread": parent, "input": { "text": "hang" } }),
        )
        .await;
        c.events_until("turn.started").await;

        // 1. list_models discovers the provider, its models, and the effort setting.
        let models = agent
            .tool("kumikit_threads__list_models", json!({}))
            .await;
        assert_ne!(models["isError"], true, "{models}");
        let providers = models["structuredContent"]["providers"].as_array().unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0]["id"], "test.probe/probe");
        assert_eq!(providers[0]["models"][0]["id"], "probe");
        assert_eq!(providers[0]["models"][0]["options"][0]["id"], "effort");
        assert!(
            models["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("effort")
        );

        let missing = agent
            .tool(
                "kumikit_threads__list_models",
                json!({ "provider": "nope/missing" }),
            )
            .await;
        assert_eq!(missing["isError"], true, "{missing}");

        // 2. start_thread is a write tool; approve it and verify it spawns a side thread
        // with the requested model, title, standard permission mode, and sends the prompt.
        let pending = tokio::spawn(async move {
            let r = agent
                .tool(
                    "kumikit_threads__start_thread",
                    json!({
                        "provider": "test.probe/probe",
                        "model": "echo",
                        "title": "Echo worker",
                        "text": "hello from worker"
                    }),
                )
                .await;
            (agent, r)
        });
        let events = c.events_until("approval.requested").await;
        let approval = events.last().unwrap()["data"]["approval"]["id"].clone();
        c.call(
            "thread.respondApproval",
            json!({ "approval": approval, "decision": "allow_always" }),
        )
        .await;
        let (mut agent, started) = pending.await.unwrap();
        assert_ne!(started["isError"], true, "{started}");
        let child_id = started["structuredContent"]["thread"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(started["structuredContent"]["provider"], "test.probe/probe");
        assert_eq!(started["structuredContent"]["model"], "echo");
        assert!(started["structuredContent"]["turn"].is_string());

        // Verify the spawned thread is a side thread of `parent`, hidden from default
        // thread.list, visible with includeSide, titled as requested, and inherits
        // `parent`'s `accept_edits` permission mode (ADR 0038).
        let snap = c.call("thread.get", json!({ "thread": child_id })).await;
        assert_eq!(snap["thread"]["parent"], parent.as_str());
        assert_eq!(snap["thread"]["side"], true);
        assert_eq!(snap["thread"]["title"], "Echo worker");
        assert_eq!(snap["thread"]["permissionMode"], "accept_edits");

        let plain = c
            .call("thread.list", json!({ "workspace": ws["id"] }))
            .await["threads"]
            .clone();
        assert!(!plain.to_string().contains(&child_id));
        let with_side = c
            .call(
                "thread.list",
                json!({ "workspace": ws["id"], "includeSide": true }),
            )
            .await["threads"]
            .clone();
        assert!(with_side.to_string().contains(&child_id));

        // Wait for the echo worker's turn to finish and check its output.
        let mut child_client = Client::hello(&dirs.address).await;
        child_client
            .call(
                "events.subscribe",
                json!({ "topic": format!("thread:{child_id}"), "after": 0 }),
            )
            .await;
        let child_events = child_client.events_until("turn.ended").await;
        let reply = child_events
            .iter()
            .find(|e| e["kind"] == "text.done")
            .unwrap();
        let reply_text = reply["data"]["text"].as_str().unwrap();
        assert!(
            reply_text.contains("[Main thread context]"),
            "side thread receives main thread context: {reply_text}"
        );
        assert!(
            !reply_text.contains("[Thread title]"),
            "titled start_thread gets no title hint: {reply_text}"
        );
        assert!(
            reply_text.ends_with("hello from worker"),
            "prompt reached worker: {reply_text}"
        );

        // 2b. list_threads includes spawned side threads, and read_thread returns the
        // readable transcript in both content and structuredContent (so MCP clients that
        // prefer structuredContent see the assistant's answer).
        let listed = agent.tool("kumikit_threads__list_threads", json!({})).await;
        assert_ne!(listed["isError"], true, "{listed}");
        let listed_threads = listed["structuredContent"]["threads"].as_array().unwrap();
        let child_entry = listed_threads
            .iter()
            .find(|t| t["id"] == child_id.as_str())
            .expect("list_threads includes spawned side thread");
        assert_eq!(child_entry["side"], true);
        assert_eq!(child_entry["parent"], parent.as_str());

        let read = agent
            .tool("kumikit_threads__read_thread", json!({ "thread": child_id }))
            .await;
        assert_ne!(read["isError"], true, "{read}");
        let read_content = read["content"][0]["text"].as_str().unwrap();
        let read_transcript = read["structuredContent"]["transcript"]
            .as_str()
            .expect("structuredContent includes readable transcript");
        assert_eq!(read_content, read_transcript);
        assert!(
            read_transcript.contains("[assistant]") && read_transcript.contains("hello from worker"),
            "read_thread returns worker answer: {read_transcript}"
        );
        assert_eq!(read["structuredContent"]["hasMore"], false);

        // 3. start_thread with model options passes them to the spawned session.
        let with_opts = agent
            .tool(
                "kumikit_threads__start_thread",
                json!({
                    "provider": "test.probe/probe",
                    "model": "probe",
                    "options": { "effort": "high" },
                    "title": "High effort worker"
                }),
            )
            .await;
        assert_ne!(with_opts["isError"], true, "{with_opts}");
        let opts_child = with_opts["structuredContent"]["thread"]
            .as_str()
            .unwrap()
            .to_owned();
        let opts_snap = c.call("thread.get", json!({ "thread": opts_child })).await;
        assert_eq!(opts_snap["thread"]["options"], json!({ "effort": "high" }));
        child_client
            .call(
                "events.subscribe",
                json!({ "topic": format!("thread:{opts_child}"), "after": 0 }),
            )
            .await;
        c.call(
            "thread.send",
            json!({
                "thread": opts_child,
                "input": { "text": format!("session-options {opts_child}") }
            }),
        )
        .await;
        let opts_events = child_client.events_until("turn.ended").await;
        let opts_done = opts_events
            .iter()
            .find(|e| e["kind"] == "text.done")
            .unwrap();
        assert!(
            opts_done["data"]["text"]
                .as_str()
                .unwrap()
                .contains("option.effort=high"),
            "{opts_done}"
        );

        // 4. Escalating past parent's accept_edits to full_access is refused.
        let denied = agent
            .tool(
                "kumikit_threads__start_thread",
                json!({
                    "provider": "test.probe/probe",
                    "permissionMode": "full_access"
                }),
            )
            .await;
        assert_eq!(denied["isError"], true, "{denied}");

        c.call("thread.cancel", json!({ "thread": parent })).await;
        c.events_until("turn.ended").await;

        // 5. A full_access parent thread spawns full_access side threads by default (ADR 0038).
        let full_parent = c
            .call(
                "thread.create",
                json!({
                    "workspace": ws["id"],
                    "provider": "test.probe/probe",
                    "model": "probe",
                    "title": "Full coordinator",
                    "permissionMode": "full_access"
                }),
            )
            .await["thread"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        c.call(
            "events.subscribe",
            json!({ "topic": format!("thread:{full_parent}"), "after": 0 }),
        )
        .await;
        c.call(
            "thread.send",
            json!({ "thread": full_parent, "input": { "text": format!("mcp-info {full_parent}") } }),
        )
        .await;
        let full_events = c.events_until("turn.ended").await;
        let full_done = full_events.iter().find(|e| e["kind"] == "text.done").unwrap();
        let full_record: Value =
            serde_json::from_str(full_done["data"]["text"].as_str().unwrap()).unwrap();
        let mut full_agent = Agent::start(&full_record);
        full_agent
            .call(
                "initialize",
                json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }),
            )
            .await;
        c.call(
            "thread.send",
            json!({ "thread": full_parent, "input": { "text": "hang" } }),
        )
        .await;
        c.events_until("turn.started").await;
        let full_started = full_agent
            .tool(
                "kumikit_threads__start_thread",
                json!({
                    "provider": "test.probe/probe",
                    "model": "echo",
                    "title": "Full worker"
                }),
            )
            .await;
        assert_ne!(full_started["isError"], true, "{full_started}");
        let full_child = full_started["structuredContent"]["thread"]
            .as_str()
            .unwrap()
            .to_owned();
        let full_snap = c.call("thread.get", json!({ "thread": full_child })).await;
        assert_eq!(full_snap["thread"]["permissionMode"], "full_access");
        assert_eq!(full_snap["thread"]["parent"], full_parent.as_str());
        assert_eq!(full_snap["thread"]["side"], true);

        c.call("thread.cancel", json!({ "thread": full_parent })).await;
        c.events_until("turn.ended").await;
    })
    .await;
}

/// `kumikit.plugin-dev` packed as the distributions pack it (`scripts/bundle.mjs`).
fn plugin_dev_package(dirs: &Dirs) -> PathBuf {
    let src = Path::new(kumikit_test_plugins::PLUGIN_DEV_DIR);
    let manifest = std::fs::read_to_string(src.join("plugin.toml")).unwrap();
    let wasm = std::fs::read(kumikit_test_plugins::PLUGIN_DEV_WASM).unwrap();
    let schema = std::fs::read(src.join("tools/plugin_guide.schema.json")).unwrap();
    std::fs::create_dir_all(dirs.root().join("plugin-dev-src/tools")).unwrap();
    kkp(
        dirs,
        "plugin-dev",
        &manifest,
        &[
            ("plugin.wasm", &wasm),
            ("tools/plugin_guide.schema.json", &schema),
        ],
    )
}

async fn tool_names(agent: &mut Agent) -> Vec<String> {
    agent.call("tools/list", json!({})).await["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

/// The bundled `kumikit.plugin-dev` (ADR 0049): seeded and enabled with no grant, listed
/// compactly, answers topics during a turn without an approval, and goes away while
/// disabled.
#[tokio::test(flavor = "multi_thread")]
async fn plugin_dev_serves_the_authoring_guide_through_the_gateway() {
    within(async {
        let dirs = Dirs::new();
        let bundle = dirs.root().join("bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::copy(plugin_dev_package(&dirs), bundle.join("plugin-dev.kkp")).unwrap();
        let args = [
            std::ffi::OsStr::new("--bundled-plugins"),
            bundle.as_os_str(),
        ];
        let (_core, _) = Core::start_with_args(&dirs, Some(&bin_dir()), &args).await;
        let mut c = Client::hello(&dirs.address).await;
        // Seeding runs after `ready`; asking for nothing, the plugin is enabled.
        let plugin = loop {
            let list = c.call("plugin.list", json!({})).await;
            let found = list["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == "kumikit.plugin-dev" && p["state"] == "enabled")
                .cloned();
            if let Some(p) = found {
                break p;
            }
            c.notification("core.pluginsChanged").await;
        };
        assert_eq!(plugin["source"], "bundled", "{plugin}");

        install(&mut c, &probe(&dirs, true)).await;
        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]
            .clone();
        let (thread, record) = session(&mut c, &ws["id"]).await;
        let mut agent = Agent::start(&record);
        agent
            .call(
                "initialize",
                json!({ "protocolVersion": "2025-11-25", "capabilities": {} }),
            )
            .await;
        let list = agent.call("tools/list", json!({})).await;
        let tool = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "kumikit_plugin_dev__plugin_guide")
            .cloned()
            .expect("plugin_guide is listed");
        // Compact: every session lists it, so it must cost little.
        assert!(tool.to_string().len() < 400, "{tool}");

        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "hang" } }),
        )
        .await;
        c.events_until("turn.started").await;
        // A read tool: it answers without an approval.
        let r = agent
            .tool("kumikit_plugin_dev__plugin_guide", json!({}))
            .await;
        let text = r["content"][0]["text"].as_str().unwrap();
        assert_ne!(r["isError"], true, "{r}");
        assert!(text.starts_with("# Writing Kumikit plugins"), "{text}");
        assert!(
            text.contains("kumikit plugin add <dir> --replace"),
            "{text}"
        );
        let r = agent
            .tool(
                "kumikit_plugin_dev__plugin_guide",
                json!({ "topic": "manifest-core" }),
            )
            .await;
        assert_eq!(
            r["content"][0]["text"].as_str().unwrap(),
            kumikit_authoring::topic("manifest-core").unwrap(),
            "the same guide as `kumikit plugin docs`"
        );
        let r = agent
            .tool(
                "kumikit_plugin_dev__plugin_guide",
                json!({ "topic": "nope" }),
            )
            .await;
        assert_eq!(r["isError"], true, "{r}");
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("`ui-panel`"),
            "{r}"
        );

        // Disabled, it is gone; enabled again, it is back.
        c.call("plugin.disable", json!({ "plugin": "kumikit.plugin-dev" }))
            .await;
        assert!(
            !tool_names(&mut agent)
                .await
                .contains(&"kumikit_plugin_dev__plugin_guide".to_owned())
        );
        let r = agent
            .tool("kumikit_plugin_dev__plugin_guide", json!({}))
            .await;
        assert_eq!(r["isError"], true, "{r}");
        c.call(
            "plugin.enable",
            json!({ "plugin": "kumikit.plugin-dev", "grant": plugin["requested"] }),
        )
        .await;
        assert!(
            tool_names(&mut agent)
                .await
                .contains(&"kumikit_plugin_dev__plugin_guide".to_owned())
        );
        let r = agent
            .tool(
                "kumikit_plugin_dev__plugin_guide",
                json!({ "topic": "local-dev" }),
            )
            .await;
        assert_ne!(r["isError"], true, "{r}");
        c.call("thread.cancel", json!({ "thread": thread })).await;
        c.events_until("turn.ended").await;
    })
    .await;
}

/// A client tool (ADR 0051) the way a UI kernel registers it.
fn client_tool(plugin: &str, name: &str, effect: &str) -> Value {
    json!({
        "plugin": plugin,
        "name": name,
        "description": format!("{name} the page"),
        "inputSchema": { "type": "object", "properties": { "selector": { "type": "string" } } },
        "effect": effect,
    })
}

/// The window's side of one call: waits for `tool.client.call`, checks it, answers.
async fn serve_one(w: &mut Client, tool: &str, thread: &str, result: Value) -> Value {
    let call = w.notification("tool.client.call").await;
    assert_eq!(call["tool"], tool, "{call}");
    assert_eq!(call["thread"], thread);
    let mut params = result;
    params["id"] = call["id"].clone();
    w.call("tool.client.result", params).await;
    call
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_serves_tools_to_the_agent_of_the_thread_it_shows() {
    within(async {
        let dirs = Dirs::new();
        let (_core, _) = Core::start_with_path(&dirs, Some(&bin_dir())).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe(&dirs, true)).await;
        install(&mut c, &tool_plugin(&dirs)).await;
        let ws = c.call("workspace.open", json!({ "path": dirs.workspace() })).await["workspace"].clone();
        let (thread, record) = session(&mut c, &ws["id"]).await;

        // A window registers its UI plugins' tools; one has a core tool's name.
        let mut w = Client::hello(&dirs.address).await;
        let bad = w
            .request(
                "tool.client.register",
                json!({ "tools": [{ "plugin": "acme.browser", "name": "Bad Name", "description": "x", "inputSchema": {} }] }),
            )
            .await;
        assert_eq!(bad["error"]["data"]["code"], "invalid_params", "{bad}");
        w.call(
            "tool.client.register",
            json!({ "tools": [
                client_tool("test.tool", "echo", "read"),
                client_tool("acme.browser", "read", "read"),
                client_tool("acme.browser", "click", "write"),
                client_tool("acme.browser", "screenshot", "read"),
            ] }),
        )
        .await;

        let mut agent = Agent::start(&record);
        agent.call("initialize", json!({ "protocolVersion": "2025-11-25", "capabilities": {} })).await;
        assert_eq!(
            tool_names(&mut agent).await,
            [
                "test_tool__echo",
                "test_tool__cwd",
                "test_tool__touch",
                "acme_browser__read",
                "acme_browser__click",
                "acme_browser__screenshot",
            ],
            "the clashing client tool is skipped"
        );

        c.call("thread.send", json!({ "thread": thread, "input": { "text": "hang" } })).await;
        c.events_until("turn.started").await;

        // No window shows the thread yet.
        let r = agent.tool("acme_browser__read", json!({})).await;
        assert_eq!(r["isError"], true, "{r}");
        assert_eq!(
            r["content"][0]["text"],
            "Open this thread in a Kumikit window to use `acme_browser__read`"
        );
        c.events_until("tool.finished").await;

        w.notify("client.focus", json!({ "thread": thread })).await;
        // A request after the notification proves the core has read it.
        w.call("core.activity", json!({})).await;

        let pending = tokio::spawn(async move {
            let r = agent.tool("acme_browser__read", json!({ "selector": "h1" })).await;
            (agent, r)
        });
        let call = serve_one(&mut w, "read", &thread, json!({ "content": [{ "type": "text", "text": "Hello" }] })).await;
        assert_eq!(call["plugin"], "acme.browser");
        assert_eq!(call["workspace"], ws["id"]);
        assert_eq!(call["input"], json!({ "selector": "h1" }));
        let (mut agent, r) = pending.await.unwrap();
        assert_eq!(r, json!({ "content": [{ "type": "text", "text": "Hello" }], "isError": false }));
        let events = c.events_until("tool.finished").await;
        let started = events.iter().find(|e| e["kind"] == "tool.started").unwrap();
        assert_eq!(started["data"]["source"], json!({ "plugin": "acme.browser", "tool": "read" }));

        // Images go to the agent as MCP image content; the log keeps their size only.
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let pending = tokio::spawn(async move {
            let r = agent.tool("acme_browser__screenshot", json!({})).await;
            (agent, r)
        });
        serve_one(&mut w, "screenshot", &thread, json!({ "content": [{ "type": "image", "data": png, "mimeType": "image/png" }] })).await;
        let (mut agent, r) = pending.await.unwrap();
        assert_eq!(r["content"][0], json!({ "type": "image", "data": png, "mimeType": "image/png" }), "{r}");
        let events = c.events_until("tool.finished").await;
        let output = events.iter().find(|e| e["kind"] == "tool.output").unwrap();
        assert_eq!(output["data"]["chunk"], "[image: image/png, 70 bytes]");

        // A failure the client reports reaches the agent as a tool error.
        let pending = tokio::spawn(async move {
            let r = agent.tool("acme_browser__read", json!({})).await;
            (agent, r)
        });
        serve_one(&mut w, "read", &thread, json!({ "error": "no page is open" })).await;
        let (mut agent, r) = pending.await.unwrap();
        assert_eq!(r["isError"], true);
        assert_eq!(r["content"][0]["text"], "no page is open");
        c.events_until("tool.finished").await;

        // A write tool waits for the approval before the client hears of it.
        let pending = tokio::spawn(async move {
            let r = agent.tool("acme_browser__click", json!({ "selector": "#go" })).await;
            (agent, r)
        });
        let events = c.events_until("approval.requested").await;
        let approval = events.last().unwrap()["data"]["approval"].clone();
        assert_eq!(approval["detail"]["tool"], "acme_browser__click");
        c.call("thread.respondApproval", json!({ "approval": approval["id"], "decision": "allow" })).await;
        serve_one(&mut w, "click", &thread, json!({ "content": [{ "type": "text", "text": "clicked" }] })).await;
        let (mut agent, r) = pending.await.unwrap();
        assert_eq!(r["content"][0]["text"], "clicked", "{r}");

        // Cancelling the turn cancels a call in flight.
        let pending = tokio::spawn(async move {
            let r = agent.tool("acme_browser__read", json!({})).await;
            (agent, r)
        });
        let call = w.notification("tool.client.call").await;
        c.call("thread.cancel", json!({ "thread": thread })).await;
        let cancel = w.notification("tool.client.cancel").await;
        assert_eq!(cancel["id"], call["id"]);
        let (mut agent, r) = pending.await.unwrap();
        assert_eq!(r["isError"], true, "{r}");
        let late = w
            .request("tool.client.result", json!({ "id": call["id"], "content": [] }))
            .await;
        assert_eq!(late["error"]["data"]["code"], "not_found", "{late}");

        // When the window goes, its tools go, and the agent hears that the list changed.
        drop(w);
        agent.notification("notifications/tools/list_changed").await;
        assert_eq!(
            tool_names(&mut agent).await,
            ["test_tool__echo", "test_tool__cwd", "test_tool__touch"]
        );
    })
    .await;
}
