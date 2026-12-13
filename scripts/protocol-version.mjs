// The protocol version (`MAJOR.MINOR`) for Node scripts and the desktop end-to-end tests,
// read from the generated @kumikit/protocol package so a protocol bump never touches them.
// TypeScript code imports `PROTOCOL_VERSION` from '@kumikit/protocol' instead.
// Usage: import { PROTOCOL_VERSION } from '<path>/scripts/protocol-version.mjs';
import { readFileSync } from 'node:fs';

const methods = new URL('../web/protocol/src/methods.ts', import.meta.url);
const match = /^export const PROTOCOL_VERSION = "(\d+\.\d+)";\r?$/m.exec(readFileSync(methods, 'utf8'));
if (!match) throw new Error(`no PROTOCOL_VERSION in ${methods.pathname}`);

/** The protocol version this checkout speaks, for example `"1.4"`. */
export const PROTOCOL_VERSION = match[1];
