// Serves the mock API and the fixture to `src-tauri/tests/claude_conformance.rs`, which drives the
// real CLI through Devpulse. Ends when stdin closes.
//
// stdin, one JSON value per line: `{"fixture": <folder>}` builds the fixture there, and
// `{"play": <steps>}` replaces the steps that are left. Each is answered with `{"done": true}`.
// stdout: first `{"url", "trap"}`, then `{"call"}` for every request to the mock API and
// `{"escaped"}` for everything that was sent to the trap.
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import readline from 'node:readline';
import { createFixture } from './fixture.mjs';
import { startMockApi } from './mock-api.mjs';

const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);

const api = await startMockApi({ onCall: (call) => send({ call }) });

// A proxy that passes nothing on. The CLI sends it whatever is not for this computer.
const trap = http.createServer((request, response) => {
  send({ escaped: request.url });
  response.writeHead(502).end();
});
trap.on('connect', (request, socket) => {
  send({ escaped: request.url });
  socket.destroy();
});
await new Promise((resolve) => trap.listen(0, '127.0.0.1', resolve));
send({ url: api.url, trap: `http://127.0.0.1:${trap.address().port}` });

const commands = {
  fixture: (root) => {
    const folder = process.env.PATH.split(path.delimiter).find((entry) => fs.existsSync(path.join(entry, 'git.exe')));
    createFixture(root, { git: path.join(folder, 'git.exe'), env: process.env });
  },
  play: (steps) => api.play(steps),
};
readline.createInterface({ input: process.stdin })
  .on('line', (line) => {
    for (const [name, value] of Object.entries(JSON.parse(line))) commands[name](value);
    send({ done: true });
  })
  .on('close', () => process.exit());
