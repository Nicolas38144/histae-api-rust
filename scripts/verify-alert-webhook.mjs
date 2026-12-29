import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { setTimeout as sleep } from 'node:timers/promises';

assert.equal(process.env.HISTAE_TEST_ALERT_ISOLATED, 'true', 'Run bash scripts/verify-alert-webhook.sh');
const manager = 'http://127.0.0.1:9093';
const labels = { alertname: 'HistaeWebhookTest', service: 'histae-api', severity: 'critical' };
const startsAt = new Date(Date.now() - 10_000).toISOString();
const receiver = createServer();
receiver.listen(8080, '127.0.0.1');
await once(receiver, 'listening');

async function notify(status, endsAt) {
  const request = once(receiver, 'request', { signal: AbortSignal.timeout(15_000) });
  const result = await fetch(manager + '/api/v2/alerts', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify([{ labels, startsAt, endsAt }]),
    signal: AbortSignal.timeout(5000),
  });
  assert.equal(result.ok, true);
  if (status === 'firing') {
    const [first, failure] = await request;
    first.resume();
    const retry = once(receiver, 'request', { signal: AbortSignal.timeout(20_000) });
    failure.writeHead(503).end();
    await accept(retry, status);
    const metrics = await (await fetch(manager + '/metrics', { signal: AbortSignal.timeout(5000) })).text();
    const failed = metrics.split('\n').find(line =>
      line.startsWith('alertmanager_notification_requests_failed_total{') && line.includes('integration="webhook"'));
    assert.ok(failed && Number(failed.split(' ').at(-1)) >= 1, 'Expected a counted webhook failure');
    console.log('Temporary failure counted, retry received');
    return;
  }
  await accept(request, status);
}

async function accept(request, status) {
  const [incoming, response] = await request;
  assert.equal(incoming.method, 'POST');
  assert.equal(incoming.url, '/alerts');
  let body = '';
  for await (const chunk of incoming) body += chunk;
  const message = JSON.parse(body);
  assert.equal(message.status, status);
  assert.equal(message.alerts.length, 1);
  assert.equal(message.alerts[0].status, status);
  assert.deepEqual(message.alerts[0].labels, labels);
  assert.deepEqual(message.alerts[0].annotations, {});
  assert.equal(incoming.headers.authorization, undefined);
  response.writeHead(204).end();
  console.log(new Date().toISOString(), labels.alertname, status);
}

try {
  for (let attempt = 1; attempt <= 50; attempt++) {
    const ready = await fetch(manager + '/-/ready').catch(() => null);
    if (ready?.ok) break;
    if (attempt === 50) assert.fail('Test Alertmanager did not become ready');
    await sleep(100);
  }
  await notify('firing', new Date(Date.now() + 60_000).toISOString());
  await notify('resolved', new Date().toISOString());
} finally {
  receiver.close();
}
