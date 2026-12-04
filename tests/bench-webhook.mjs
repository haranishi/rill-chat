import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { account, deadline, session, startLab, subscribe, summary } from './lab.mjs';

const [, , binary] = process.argv;
if (!binary) {
  console.error('Usage: node tests/bench-webhook.mjs <rill-chat-binary>');
  process.exit(2);
}

const SAMPLES = 200;
const HOOKS = 20;
const PER_HOOK = SAMPLES / HOOKS;
// One run per invocation, like tests/bench.mjs. Later runs in the same server process are warmer, so repeat the command and take the median.
const RUNS = 1;

async function ingest(origin, hook, body) {
  const response = await fetch(`${origin}/api/hooks/${hook.id}/messages`, {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${hook.secret}`,
      'Content-Type': 'application/json'
    },
    body: JSON.stringify({ text: body, client_id: randomUUID() }),
    signal: AbortSignal.timeout(10000)
  });
  if (!response.ok) throw new Error(`HTTP ${response.status} on webhook ingest`);
  return response.json();
}

const lab = await startLab(binary);
let events;
try {
  const sender = session(lab.origin);
  const peer = session(lab.origin);
  await sender.json('/auth/create', { ...account('sender'), workspace: 'Bench' });
  const { code } = await sender.json('/invites', {});
  await peer.json('/auth/join', { ...account('reader'), code });
  const { channels } = await sender.json('/state');
  const channel = channels.find(item => item.kind === 'channel');
  assert.ok(channel);
  events = await subscribe(lab.origin, peer);

  async function makeHooks(count) {
    const hooks = [];
    for (let n = 0; n < count; n++) {
      hooks.push(await sender.json('/hooks', { name: `bench ${n}`, channel_id: channel.id }));
    }
    return hooks;
  }
  async function retire(hooks) {
    for (const hook of hooks) await sender.json(`/hooks/${hook.id}/revoke`, {});
  }
  async function deliver(hook, body) {
    const next = events.wait('message', data => data.body === body);
    const begin = performance.now();
    const [received, committed] = await deadline(Promise.all([
      next,
      ingest(lab.origin, hook, body)
    ]), 'webhook delivery');
    assert.equal(received.payload.id, committed.message_id);
    return received.at - begin;
  }

  const warmup = await makeHooks(1);
  for (let n = 0; n < 10; n++) await deliver(warmup[0], `準備 ${n}`);
  await retire(warmup);

  const runs = [];
  for (let run = 0; run < RUNS; run++) {
    const hooks = await makeHooks(HOOKS);
    const timings = [];
    for (let n = 0; n < SAMPLES; n++) {
      timings.push(await deliver(hooks[Math.floor(n / PER_HOOK)], `通知 ${run}-${n}`));
    }
    runs.push(summary(timings));
    await retire(hooks);
  }
  const middle = values => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
  console.log(JSON.stringify({
    metric: 'Start of webhook HTTP POST to decoded message on a second authenticated SSE connection',
    transport: 'loopback TCP', clients: 2, in_flight: 1, warmups: 10, runs: RUNS,
    node: process.version, platform: process.platform + '/' + process.arch,
    samples: SAMPLES,
    p50_ms: middle(runs.map(run => run.p50_ms)),
    p95_ms: middle(runs.map(run => run.p95_ms)),
    max_ms: middle(runs.map(run => run.max_ms)),
    run_p50_ms: runs.map(run => run.p50_ms),
    run_p95_ms: runs.map(run => run.p95_ms)
  }, null, 2));
} finally {
  events?.close();
  await lab.dispose();
}
