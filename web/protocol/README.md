# @kumikit/protocol

TypeScript types for the [Kumikit](https://github.com/kumikit/kumikit) client–core
protocol, version 0.20: every method with its params and result, every
notification and event. They are generated from the Rust crate `kumikit-protocol`.

```ts
import type { Methods } from '@kumikit/protocol';

type ListResult = Methods['thread.list']['result'];
```

UI plugins usually reach these types through
[`@kumikit/ui-sdk`](https://www.npmjs.com/package/@kumikit/ui-sdk). The package version
follows the protocol version: `0.20.x` describes protocol `0.20`. Until 1.0 a
new protocol minor version may break code written against the previous one. See the
[protocol spec](https://github.com/kumikit/kumikit/blob/main/docs/spec/02-protocol.md).

License: MIT.
