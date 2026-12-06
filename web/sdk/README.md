# @kumikit/ui-sdk

The SDK for [Kumikit](https://github.com/kumikit/kumikit) UI plugins: types and small
helpers for the slots, contributions, theme tokens and the context a plugin is given. It
does not depend on any UI library; build a plugin with Svelte, React, plain DOM or
anything else.

```sh
npm install @kumikit/ui-sdk
```

A **sandboxed panel** runs in its own frame and talks to the app over a message port:

```ts
import { connectPanel } from '@kumikit/ui-sdk/panel';

const ctx = await connectPanel();
const { plugins } = await ctx.connection.call('plugin.list', {});
```

An **inline module** exports `activate(ctx)` and is typed with the main entry point:

```ts
import type { PluginContext } from '@kumikit/ui-sdk';
```

The published slot list and token set of each SDK API version are in `api/<version>/`
(`@kumikit/ui-sdk/api/0.1.9/slots.json`, …). Start from a template in
[`templates/`](https://github.com/kumikit/kumikit/tree/main/templates) and read the
[UI plugins spec](https://github.com/kumikit/kumikit/blob/main/docs/spec/07-ui-plugins.md).

Kumikit's interfaces are `0.x` until 1.0: a new minor version may break plugins built
against the previous one. License: MIT.
