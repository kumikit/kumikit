//! Guest-side SDK for Kumikit provider plugins: the world
//! `kumikit:plugin/provider-plugin@0.6.0` (`docs/spec/05-providers.md`, ADR 0052), on top
//! of the `kumikit-plugin` crate, whose types it shares.
//!
//! Export a type implementing [`Plugin`] and [`Provider`] with [`export_provider!`].
//! Like `kumikit-plugin`, it builds natively too; the export macro expands to nothing
//! off `wasm32`.
#![deny(missing_docs)]

pub use kumikit_plugin::{
    BusEvent, CallContext, Caller, Child, CommandResult, Error, ErrorCode, ExitStatus, Plugin,
    ProviderRef, SpawnRequest, TimerParams, ToolResult, WorkspaceRef, bus, contracts, core, events,
    files, http, kv, log, plugins, poll, process, pty, search, secrets, settings, timers,
};

/// Generated bindings for `kumikit:plugin/provider-plugin@0.6.0`. Interfaces shared with
/// `kumikit:plugin/plugin@0.6.0` use `kumikit-plugin`'s types.
#[allow(missing_docs, clippy::all, unsafe_code)]
pub mod bindings {
    wit_bindgen::generate!({
        path: ["wit/kumikit-host@0.6.0", "wit/kumikit-plugin@0.6.0"],
        world: "kumikit:plugin/provider-plugin",
        pub_export_macro: true,
        export_macro_name: "__export_provider_world",
        default_bindings_module: "kumikit_provider::bindings",
        with: {
            "wasi:io/poll@0.2.12": kumikit_plugin::poll,
            "kumikit:host/types@0.6.0": kumikit_plugin::bindings::kumikit::host::types,
            "kumikit:host/log@0.6.0": kumikit_plugin::bindings::kumikit::host::log,
            "kumikit:host/kv@0.6.0": kumikit_plugin::bindings::kumikit::host::kv,
            "kumikit:host/secrets@0.6.0": kumikit_plugin::bindings::kumikit::host::secrets,
            "kumikit:host/settings@0.6.0": kumikit_plugin::bindings::kumikit::host::settings,
            "kumikit:host/process@0.6.0": kumikit_plugin::bindings::kumikit::host::process,
            "kumikit:host/pty@0.6.0": kumikit_plugin::bindings::kumikit::host::pty,
            "kumikit:host/files@0.6.0": kumikit_plugin::bindings::kumikit::host::files,
            "kumikit:host/search@0.6.0": kumikit_plugin::bindings::kumikit::host::search,
            "kumikit:host/timers@0.6.0": kumikit_plugin::bindings::kumikit::host::timers,
            "kumikit:host/bus@0.6.0": kumikit_plugin::bindings::kumikit::host::bus,
            "kumikit:host/plugins@0.6.0": kumikit_plugin::bindings::kumikit::host::plugins,
            "kumikit:host/core@0.6.0": kumikit_plugin::bindings::kumikit::host::core,
            "kumikit:host/events@0.6.0": kumikit_plugin::bindings::kumikit::host::events,
            "kumikit:plugin/types@0.6.0": kumikit_plugin::bindings::kumikit::plugin::types,
        },
        generate_all,
    });
}

#[doc(hidden)]
pub use bindings::__export_provider_world;
pub use bindings::exports::kumikit::plugin::provider::Guest as Provider;
#[doc(hidden)]
pub use kumikit_plugin::__forward_plugin_exports;
pub use kumikit_plugin::bindings::kumikit::plugin::types::{
    McpServer, Model, ModelOption, OptionValue, SessionConfig, UserInput,
};
pub use kumikit_plugin::events::{
    Answer, AskRequest, Event, FileChanged, LimitReached, ModelUsage, PluginEvent, ToolFinished,
    ToolOutput, ToolStarted, Usage,
};

/// Model settings helpers (`docs/spec/05-providers.md#model-settings`).
///
/// Populate [`Model::options`] in [`Provider::list_models`]. Chosen values reach
/// [`Provider::start_session`] as `option.<id>` entries in [`SessionConfig::options`];
/// [`chosen`] reads one.
pub mod models {
    pub use crate::{ModelOption, OptionValue};

    /// The prefix of a model setting's key in `SessionConfig::options`.
    pub const OPTION_PREFIX: &str = "option.";

    /// The value chosen for setting `id` in a session's options, if any.
    pub fn chosen<'a>(options: &'a [(String, String)], id: &str) -> Option<&'a str> {
        options
            .iter()
            .find(|(k, _)| k.strip_prefix(OPTION_PREFIX) == Some(id))
            .map(|(_, v)| v.as_str())
    }

    #[cfg(test)]
    mod tests {
        use super::chosen;

        #[test]
        fn chosen_reads_prefixed_keys_only() {
            let opts = vec![
                ("permission-mode".to_owned(), "plan".to_owned()),
                ("option.effort".to_owned(), "high".to_owned()),
            ];
            assert_eq!(chosen(&opts, "effort"), Some("high"));
            assert_eq!(chosen(&opts, "permission-mode"), None);
            assert_eq!(chosen(&opts, "speed"), None);
        }
    }
}

/// Steering: messages a user sends while a turn runs (`docs/spec/05-providers.md#steering`).
///
/// Only meaningful inside [`Provider::send`]. Report the `"steer"` capability on models
/// whose agent can take input mid-turn. A message is recorded as `input.steered` when it
/// is taken, so pass every taken message to the agent.
pub mod steering {
    pub use crate::bindings::kumikit::plugin::input::{Read, read_stdout, take};
    use crate::{Child, Error, ErrorCode, MAX_LINE, UserInput, take_line};

    /// What [`SteerableLines::next_item`] returned.
    #[derive(Debug)]
    pub enum Next {
        /// A line of the child's stdout, without its line ending.
        Line(String),
        /// A steering message, already taken: pass it to the agent.
        Input(UserInput),
        /// The child's stdout closed.
        Eof,
    }

    /// Reads a child's stdout line by line, like [`crate::Lines`], and also returns
    /// steering messages as they arrive.
    #[derive(Debug)]
    pub struct SteerableLines<'a> {
        child: &'a Child,
        buf: Vec<u8>,
        eof: bool,
    }

    impl<'a> SteerableLines<'a> {
        /// Reads lines from `child`'s stdout.
        pub fn new(child: &'a Child) -> Self {
            SteerableLines {
                child,
                buf: Vec::new(),
                eof: false,
            }
        }

        /// The next complete line, a steering message, or EOF. Blocks inside the host
        /// until one of them arrives.
        pub fn next_item(&mut self) -> Result<Next, Error> {
            loop {
                if let Some(line) = take_line(&mut self.buf, self.eof) {
                    return String::from_utf8(line)
                        .map(Next::Line)
                        .map_err(|_| Error::new(ErrorCode::InvalidArgument, "line is not UTF-8"));
                }
                if self.eof {
                    return Ok(Next::Eof);
                }
                if self.buf.len() > MAX_LINE {
                    return Err(Error::new(ErrorCode::Limit, "line longer than 8 MiB"));
                }
                match read_stdout(self.child, 64 * 1024)? {
                    Read::Stdout(chunk) => self.buf.extend_from_slice(&chunk),
                    Read::Eof => self.eof = true,
                    Read::Input(input) => return Ok(Next::Input(input)),
                }
            }
        }
    }
}

/// Renders a conversation handoff context into the shared prompt preamble (ADR 0029).
pub mod handoff {
    /// Speaker of a handoff message.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Role {
        /// The user.
        User,
        /// The agent.
        Assistant,
    }

    /// One plain-text user or assistant message carried across a handoff.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Message {
        /// Who wrote the message.
        pub role: Role,
        /// Plain text of the message.
        pub text: String,
    }

    /// Conversation context passed when another provider takes over a thread.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Context {
        /// Provider that ran the earlier conversation.
        pub from_provider: String,
        /// Model that ran the earlier conversation.
        pub from_model: String,
        /// Bounded transcript messages, oldest first.
        pub messages: Vec<Message>,
        /// Workspace-relative paths of files changed earlier.
        pub files_changed: Vec<String>,
        /// Whether earlier messages were omitted to fit the handoff limit.
        pub truncated: bool,
        /// Optional summary note from the outgoing provider.
        pub summary: Option<String>,
        /// Whether a requested summary could not be generated.
        pub summary_failed: bool,
    }

    /// Renders `ctx` as a prompt preamble matching the kernel's handoff format.
    pub fn render(ctx: &Context) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "[Conversation handoff from {} ({})]\n",
            ctx.from_provider, ctx.from_model
        ));
        if ctx.summary_failed {
            out.push_str(
                "Note: an automatic handoff summary could not be generated; the conversation transcript is included below.\n",
            );
        }
        if let Some(summary) = &ctx.summary {
            out.push_str("\n## Handoff summary\n");
            out.push_str(summary.trim());
            out.push('\n');
        }
        if !ctx.files_changed.is_empty() {
            out.push_str("\n## Files changed earlier\n");
            for path in &ctx.files_changed {
                out.push_str("- ");
                out.push_str(path);
                out.push('\n');
            }
        }
        if ctx.truncated {
            out.push_str(
                "\n(Earlier messages were omitted to stay within the 200-message / 64 KiB handoff limit.)\n",
            );
        }
        if !ctx.messages.is_empty() {
            out.push_str("\n## Earlier conversation\n");
            for msg in &ctx.messages {
                let label = match msg.role {
                    Role::User => "User",
                    Role::Assistant => "Assistant",
                };
                out.push_str("\n### ");
                out.push_str(label);
                out.push('\n');
                out.push_str(&msg.text);
                if !msg.text.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
        out.push_str("\n[End of handoff — continue with the user's next message below]");
        out
    }
}

/// Exports a type implementing [`Plugin`] and [`Provider`] as the plugin's
/// `kumikit:plugin/provider-plugin@0.6.0` world. Expands to nothing when not compiling
/// for `wasm32`.
#[macro_export]
macro_rules! export_provider {
    ($ty:ident) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            struct __KumikitExports;
            $crate::__forward_plugin_exports!(__KumikitExports, $ty, $crate::bindings);
            impl $crate::Provider for __KumikitExports {
                fn list_models(
                    p: $crate::ProviderRef,
                ) -> Result<Vec<$crate::Model>, $crate::Error> {
                    <$ty as $crate::Provider>::list_models(p)
                }
                fn start_session(
                    p: $crate::ProviderRef,
                    c: $crate::SessionConfig,
                ) -> Result<String, $crate::Error> {
                    <$ty as $crate::Provider>::start_session(p, c)
                }
                fn send(s: String, i: $crate::UserInput) -> Result<(), $crate::Error> {
                    <$ty as $crate::Provider>::send(s, i)
                }
                fn end_session(s: String) {
                    <$ty as $crate::Provider>::end_session(s)
                }
            }
    $crate::__export_provider_world!(__KumikitExports with_types_in $crate::bindings);
        };
        #[cfg(not(target_arch = "wasm32"))]
        const _: () = {
            let _ = <$ty as $crate::Plugin>::activate;
            let _ = <$ty as $crate::Provider>::send;
        };
    };
}

/// Reads a child's stdout line by line.
#[derive(Debug)]
pub struct Lines<'a> {
    child: &'a Child,
    buf: Vec<u8>,
    eof: bool,
}

/// Longest line [`Lines`] accepts (8 MiB, the protocol's message limit).
pub const MAX_LINE: usize = 8 << 20;

impl<'a> Lines<'a> {
    /// Reads lines from `child`'s stdout.
    pub fn new(child: &'a Child) -> Self {
        Lines {
            child,
            buf: Vec::new(),
            eof: false,
        }
    }

    /// The next line without its line ending, or none at EOF. A last line without a
    /// newline is returned too. Blocks inside the host until data arrives.
    pub fn next_line(&mut self) -> Result<Option<String>, Error> {
        loop {
            if let Some(line) = take_line(&mut self.buf, self.eof) {
                return String::from_utf8(line)
                    .map(Some)
                    .map_err(|_| Error::new(ErrorCode::InvalidArgument, "line is not UTF-8"));
            }
            if self.eof {
                return Ok(None);
            }
            if self.buf.len() > MAX_LINE {
                return Err(Error::new(ErrorCode::Limit, "line longer than 8 MiB"));
            }
            match self.child.read_stdout(64 * 1024)? {
                Some(chunk) => self.buf.extend_from_slice(&chunk),
                None => self.eof = true,
            }
        }
    }
}

/// Removes and returns the first complete line from `buf` (without `\n` or `\r\n`); at
/// EOF, the rest of the buffer if it is not empty.
pub fn take_line(buf: &mut Vec<u8>, eof: bool) -> Option<Vec<u8>> {
    match buf.iter().position(|&b| b == b'\n') {
        Some(i) => {
            let mut line: Vec<u8> = buf.drain(..=i).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            Some(line)
        }
        None if eof && !buf.is_empty() => Some(std::mem::take(buf)),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::take_line;

    #[test]
    fn splits_lines_and_keeps_partial_ones() {
        let mut buf = b"a\r\nb\nc".to_vec();
        assert_eq!(take_line(&mut buf, false).unwrap(), b"a");
        assert_eq!(take_line(&mut buf, false).unwrap(), b"b");
        assert_eq!(take_line(&mut buf, false), None);
        assert_eq!(take_line(&mut buf, true).unwrap(), b"c");
        assert_eq!(take_line(&mut buf, true), None);
    }
}
