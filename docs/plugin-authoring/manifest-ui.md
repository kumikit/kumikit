# plugin.toml for UI plugins

```toml
id = "local.my-panel"
name = "My panel"
version = "0.1.0"
description = "One line."
license = "MIT"
repository = "https://github.com/you/my-panel"
kind = ["ui"]
api = "{{ui_api_range}}"                 # the UI SDK version range it targets

[ui]
entry = "index.html"            # iframe: an HTML file; inline: an ES module
isolation = "iframe"            # iframe (sandboxed panel) | inline (trusted module)
network = []                    # iframe only: https hosts it may fetch from
webview = false                 # may open browser webviews
ports = false                   # may open and list forwarded ports
automate = false                # inline, with webview: may read and drive its pages

[requires]
core = ["local.my-plugin@^0.1"] # core plugins it needs, enabled at these versions
uses = ["kumikit.usage@1"]      # contracts whose topics it subscribes to or whose methods it calls

[contributes]
slots = [
  { slot = "inspector.tab", id = "main", title = "Main", placements = ["inspector.tab", "sidebar.section", "view"] },
  { slot = "view", id = "preview", title = "Preview", singleton = false, scope = "workspace", placements = ["view", "inspector.tab"] },
  { slot = "statusbar.button", id = "count", title = "Count", text = "0", opens = { in = "popover" } },
]
settings = "settings.schema.json"   # a settings page drawn by the app; values in client storage

# Inline plugins only: agent tools served with ctx.tools.handle (UI SDK 0.1.15).
[[contributes.tools]]
name = "read_page"              # [a-z0-9_]{1,32}
description = "Returns the text and interactive elements of the page."
input = "tools/read_page.json"  # a JSON Schema object in the package
effect = "read"                 # read | write (default: write, which needs approval)
```

The slots, and which isolation may use each, are in `kumikit plugin docs ui-sdk`. Its
contributions show only while the tab's core meets every `requires.core` entry. Sandboxed
panels (`isolation = "iframe"`) may only subscribe to `contract:` topics and call
`<plugin>/<contract>/<method>` for contracts listed in `[requires] uses`. Beyond the
schema below, `kumikit plugin check` checks the files it names and the settings schema;
the app checks slot names when it loads the plugin.
