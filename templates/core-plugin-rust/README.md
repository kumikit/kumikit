# A Kumikit core plugin in Rust

A provider that answers every message with the message itself: the smallest complete
core plugin. Start a project from it with `kumikit plugin init core-rust <name>`.

## What you need

- Rust with the `wasm32-wasip2` target: `rustup target add wasm32-wasip2`.
- The `kumikit` command (it checks, packs, signs and installs plugins).

## Make it yours

1. In `package/plugin.toml`, set the name, description and repository. The id is
   `<publisher>.<name>`; `local.<name>` is for your own computer only.
2. Write your provider in `src/lib.rs`. If it starts a program, list the program in
   `[permissions] spawn`: users see "can start the `x` program, which runs with your full
   user access" and grant it before anything runs. `kumikit plugin docs core-rust` lists
   the host calls and the permissions they need.

## Build and try it

```sh
./build.sh
kumikit plugin check package
kumikit plugin add package --replace
```

`kumikit plugin add` shows what the plugin may do, then asks. Start a thread with the
Echo provider in the app. After a change, run `./build.sh` and `add --replace` again;
`kumikit plugin logs yourname.echo` shows what it logged.

## Publish it

Make a publisher key once, outside any repository (`kumikit plugin keygen --name
<publisher>`), build signed with `KUMIKIT_KEY=<key file> ./build.sh`, upload the `.kkp`
and write the registry entry with `kumikit plugin registry-entry`. `kumikit plugin docs
publish` has the steps. Kumikit's interfaces are 0.x until 1.0: the official registry
accepts early publishers only until then.
