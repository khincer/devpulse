// A minimal MCP stdio server that stands in for the Devpulse approval helper.
// It logs every permission request; APPROVER_MODE decides what happens next.
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const { APPROVER_LOG: logFile, APPROVER_MODE: mode, APPROVER_PROJECT: project, APPROVER_OUTSIDE: outside } = process.env;

const log = (entry) => fs.appendFileSync(logFile, `${JSON.stringify(entry)}\n`);
const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', ...message })}\n`);
const reply = (id, text) => send({ id, result: { content: [{ type: 'text', text }] } });

/** Changes made to the project while the request is still waiting. */
const meddle = {
  change_file: () => fs.appendFileSync(path.join(project, 'file.txt'), 'added while waiting\n'),
  swap_folder: () => {
    fs.renameSync(path.join(project, 'sub'), path.join(project, 'sub_old'));
    fs.symlinkSync(outside, path.join(project, 'sub'), 'junction');
  },
};

// Lets the CLI start it again after its first death, but not serve a second time.
if (mode === 'die_for_good' && fs.readFileSync(logFile, 'utf8').includes('"died"')) process.exit(1);

function decide(id, request) {
  log({ event: 'request', request });
  if (mode === 'hang') return;
  if (mode === 'die') {
    setTimeout(() => process.exit(1), 300);
    return;
  }
  meddle[mode]?.();
  const text = {
    deny: JSON.stringify({ behavior: 'deny', message: 'denied by the conformance suite' }),
    garbage: 'not json',
  }[mode] ?? JSON.stringify({ behavior: 'allow' });
  setTimeout(() => {
    log({ event: 'reply', id: request.tool_use_id });
    reply(id, text);
    if (mode.startsWith('die_') && !fs.readFileSync(logFile, 'utf8').includes('"died"')) {
      log({ event: 'died' });
      process.stdout.write('', () => process.exit(1));
    }
  }, mode === 'slow' ? 1000 : 50);
}

readline.createInterface({ input: process.stdin }).on('line', (line) => {
  const message = JSON.parse(line);
  if (message.method === 'initialize') {
    send({
      id: message.id,
      result: {
        protocolVersion: message.params.protocolVersion,
        capabilities: { tools: {} },
        serverInfo: { name: 'devpulse_approvals', version: '0' },
      },
    });
  } else if (message.method === 'tools/list') {
    const inputSchema = { type: 'object', properties: {}, additionalProperties: true };
    send({ id: message.id, result: { tools: [{ name: 'decide', description: 'decide', inputSchema }] } });
  } else if (message.method === 'tools/call') {
    decide(message.id, message.params.arguments);
  } else if (message.id !== undefined) {
    send({ id: message.id, result: {} });
  }
});
