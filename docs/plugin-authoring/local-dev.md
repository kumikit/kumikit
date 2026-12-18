# The local development loop

```sh
./build.sh                             # build (if there is code) and pack
kumikit plugin check package           # every manifest and package problem at once
kumikit plugin add package --replace   # install or reinstall
kumikit plugin logs <id> -n 50         # recent log lines (needs a running core)
```

- **`check <folder>`** reads only the folder and reports everything `pack` and install
  would refuse: manifest (core or UI) against its schema and rules, the plugin API it targets, the files it
  names, the settings schema and the package layout. Run it after every manifest change.
- **`add <folder|file.kkp>`** packs a folder (unsigned) and installs it: a core plugin into
  the core (the running one, or the data directory when none runs), a UI plugin into this
  computer's app. It shows the permissions in plain words and asks; `--yes` grants without
  asking.
- **`--replace`** reinstalls a plugin installed earlier from a file or folder, even at the
  same version. Its data and settings are kept. If it asks for no more permissions than
  before, it stays enabled; if it asks for more, they are asked for again. It is refused
  while one of the plugin's turns runs. Plugins from a registry or bundled with Kumikit are
  never replaced this way.
- **UI plugins** need the app's **Reload** after `add` (plugin manager, or **Reload local
  UI plugins** in the palette); panels remount with the new files. Their console output is
  in the app's developer tools.
- **Logs.** `kumikit plugin logs <id>` prints the plugin's own `log` calls, permission
  denials and failures (the last 200 lines, kept in memory by the running core, secrets
  redacted). The core's own log (stderr of `kumikit serve`) has more with `KUMIKIT_LOG=debug`.
- **Ids.** `local.<name>` ids are for this computer only and need no key. `kumikit plugin
  list` shows what is installed; `kumikit plugin remove <id>` removes it (and asks about
  its data).
- **Several cores.** The CLI acts on this computer's core (`--data-dir` and `--socket`
  choose another). For a remote core, run the command there, or install the `.kkp` from
  the app.
