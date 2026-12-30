// A scripted Messages API on 127.0.0.1. Each request that offers tools gets the
// next step of the script; when the script is empty it gets a closing text.
import http from 'node:http';
import { randomUUID } from 'node:crypto';

const CLOSING = [{ type: 'text', text: 'done' }];

export const toolUse = (id, name, input) => ({ type: 'tool_use', id, name, input });

function stream(response, model, blocks, inputTokens) {
  const send = (type, data) => response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
  response.writeHead(200, { 'content-type': 'text/event-stream' });
  send('message_start', {
    message: {
      id: `msg_${randomUUID().slice(0, 8)}`, type: 'message', role: 'assistant', model, content: [],
      stop_reason: null, stop_sequence: null, usage: { input_tokens: inputTokens, output_tokens: 1 },
    },
  });
  blocks.forEach((block, index) => {
    const tool = block.type === 'tool_use';
    send('content_block_start', {
      index,
      content_block: tool ? { type: 'tool_use', id: block.id, name: block.name, input: {} } : { type: 'text', text: '' },
    });
    send('content_block_delta', {
      index,
      delta: tool
        ? { type: 'input_json_delta', partial_json: JSON.stringify(block.input) }
        : { type: 'text_delta', text: block.text },
    });
    send('content_block_stop', { index });
  });
  const stopReason = blocks.some((block) => block.type === 'tool_use') ? 'tool_use' : 'end_turn';
  send('message_delta', { delta: { stop_reason: stopReason, stop_sequence: null }, usage: { output_tokens: 5 } });
  send('message_stop', {});
  response.end();
}

/**
 * A step is a list of content blocks, or what goes wrong instead: `{ status, type, message, headers }`
 * for an error, `{ drop: true }` for a lost connection and `{ hold: true }` for no answer at all.
 * With `repeat`, it stays the next step. `{ delay, blocks }` answers after some milliseconds.
 *
 * `inputTokens` sets the reported cost. `onCall` hears of every request, whatever its path.
 */
export async function startMockApi({ steps = [], inputTokens = 10, onCall = () => {} } = {}) {
  let script = [...steps];
  const requests = [];
  const answer = (request, response, model, step) => {
    if (step.drop) request.socket.destroy();
    else if (step.status) {
      response.writeHead(step.status, { 'content-type': 'application/json', ...step.headers });
      response.end(JSON.stringify({ type: 'error', error: { type: step.type, message: step.message } }));
    } else if (!step.hold) {
      setTimeout(() => stream(response, model, step.blocks ?? step, inputTokens), step.delay ?? 0);
    }
  };
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on('data', (chunk) => chunks.push(chunk)).on('end', () => {
      const url = new URL(request.url, 'http://127.0.0.1');
      const call = {
        path: url.pathname, key: request.headers['x-api-key'], authorization: request.headers.authorization,
      };
      if (url.pathname !== '/v1/messages') {
        onCall(call);
        const counting = url.pathname.endsWith('/count_tokens');
        response.writeHead(counting ? 200 : 404, { 'content-type': 'application/json' });
        response.end('{"input_tokens":1}');
        return;
      }
      const raw = Buffer.concat(chunks).toString('utf8');
      const body = JSON.parse(raw);
      const main = (body.tools ?? []).length > 0;
      requests.push({ raw, body, main });
      onCall({ ...call, body, main });
      const step = main && (script[0]?.repeat ? script[0] : script.shift());
      answer(request, response, body.model, step || CLOSING);
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    requests,
    /** Replaces the steps that are left. */
    play: (next) => { script = [...next]; },
    close: () => new Promise((resolve) => {
      server.close(resolve);
      server.closeAllConnections();
    }),
  };
}
