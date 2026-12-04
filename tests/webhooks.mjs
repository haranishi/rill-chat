import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';

const WIDTHS = [[390, 844], [768, 1024], [1440, 900]];

function hookPath(id, action = '') {
  return `/api/hooks/${id}${action}`;
}

async function ingest(origin, id, secret, text, clientId) {
  return fetch(origin + hookPath(id, '/messages'), {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secret}`,
      'Content-Type': 'application/json'
    },
    body: JSON.stringify({ text, client_id: clientId }),
    signal: AbortSignal.timeout(10000)
  });
}

async function contrast(page, selector) {
  const ratio = await page.locator(selector).first().evaluate(el => {
    const parse = color => {
      const match = color.match(/rgba?\((\d+),\s*(\d+),\s*(\d+)/);
      if (!match) return null;
      const channel = value => {
        const scaled = Number(value) / 255;
        return scaled <= 0.04045 ? scaled / 12.92 : ((scaled + 0.055) / 1.055) ** 2.4;
      };
      return 0.2126 * channel(match[1]) + 0.7152 * channel(match[2]) + 0.0722 * channel(match[3]);
    };
    const backgroundOf = node => {
      let current = node;
      while (current) {
        const color = getComputedStyle(current).backgroundColor;
        const match = color.match(/rgba?\((\d+),\s*(\d+),\s*(\d+)(?:,\s*([0-9.]+))?\)/);
        if (match && (match[4] === undefined || Number(match[4]) > 0.9)) return color;
        current = current.parentElement;
      }
      return getComputedStyle(document.body).backgroundColor;
    };
    const foreground = parse(getComputedStyle(el).color);
    const background = parse(backgroundOf(el));
    return (Math.max(foreground, background) + 0.05) / (Math.min(foreground, background) + 0.05);
  });
  assert.ok(ratio >= 4.5, `${selector} contrast ${ratio.toFixed(2)} is below 4.5`);
}

async function theme(page, name) {
  await page.locator('#appearance').selectOption(name);
  await page.waitForFunction(name => document.documentElement.dataset.theme === name, name);
}

async function fits(page) {
  const box = await page.evaluate(() => {
    const dialog = document.getElementById('dialog');
    return {
      page: document.documentElement.scrollWidth <= window.innerWidth + 1,
      dialog: !dialog?.open || dialog.scrollWidth <= dialog.clientWidth + 1
    };
  });
  assert.equal(box.page, true, 'Page overflows horizontally');
  assert.equal(box.dialog, true, 'Dialog overflows horizontally');
}

async function shoot(page, shots, name) {
  if (!shots) return;
  await page.screenshot({ path: join(shots, name + '.png'), animations: 'disabled' });
}

async function layouts(page, shots, label, prefix) {
  for (const mode of ['light', 'dim']) {
    await page.evaluate(mode => {
      document.documentElement.dataset.theme = mode;
    }, mode);
    if (prefix === 'message') await contrast(page, '#messages .bot-tag');
    for (const [width, height] of WIDTHS) {
      await page.setViewportSize({ width, height });
      await fits(page);
      await shoot(page, shots, `${label}-${prefix}-${mode}-${width}`);
    }
  }
  await page.evaluate(() => {
    document.documentElement.dataset.theme = 'light';
  });
  await page.setViewportSize({ width: 1440, height: 900 });
}

export async function exerciseWebhooks({
  owner, member, origin, channel, chooseRoom, openNavigation, postFromUi, shots, label, redact
}) {
  await chooseRoom(owner, channel.id);
  await chooseRoom(member, channel.id);
  await member.locator('#self-detail').filter({ hasText: '接続済み' }).waitFor();
  await openNavigation(member);
  await member.locator('#account').click();
  assert.equal(await member.locator('#open-hooks').count(), 0, 'A member must not see webhook management');
  await member.keyboard.press('Escape');

  await openNavigation(owner);
  const account = owner.locator('#account');
  await account.click();
  await owner.locator('#open-hooks').click();
  const name = owner.locator('#hook-form [name=name]');
  await name.waitFor();
  assert.ok(await name.evaluate(el => el === document.activeElement), 'The name field receives focus');
  await owner.keyboard.press('Tab');
  assert.ok(await owner.locator('#hook-form select').evaluate(el => el === document.activeElement));
  await owner.keyboard.press('Tab');
  assert.ok(await owner.locator('#hook-form [type=submit]').evaluate(el => el === document.activeElement));
  await owner.keyboard.press('Escape');
  await owner.locator('#dialog').waitFor({ state: 'hidden' });
  await owner.waitForFunction(() => document.activeElement?.id === 'account');

  await account.click();
  await owner.locator('#open-hooks').click();
  await name.waitFor();
  if (label === 'chromium') await owner.getByText('まだ連携はありません').waitFor();
  await name.fill('問い合わせ通知');
  await name.evaluate(el => {
    el.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    el.dispatchEvent(new KeyboardEvent('keydown', {
      key: 'Enter', code: 'Enter', isComposing: true, keyCode: 229, bubbles: true, cancelable: true
    }));
    el.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
  });
  assert.equal(await name.inputValue(), '問い合わせ通知');
  assert.equal(await owner.locator('#hook-secret').count(), 0, 'IME Enter must not create a hook');
  assert.equal(await owner.locator('#hook-form [type=submit]').getAttribute('disabled'), null);

  await owner.locator('#hook-form select').selectOption(String(channel.id));
  const created = await postFromUi(owner, '/hooks', () => name.press('Enter'));
  redact.add(created.secret);
  const shown = await owner.locator('#hook-secret').inputValue();
  assert.equal(shown, created.secret);
  const curl = await owner.locator('.hook-example').innerText();
  assert.ok(curl.includes(`${origin}/api/hooks/${created.id}/messages`));
  assert.ok(curl.includes(`Authorization: Bearer ${shown}`));
  assert.ok(curl.includes('"text"') && curl.includes('"client_id"'));
  assert.ok((await owner.locator('#secret-warning').innerText()).includes('閉じると二度と表示されません'));
  await owner.locator('#copy-hook-secret').click();
  const copied = await owner.evaluate(async expected => {
    for (let attempt = 0; attempt < 40; attempt += 1) {
      const fallback = document.querySelector('#copy-value');
      if (fallback instanceof HTMLTextAreaElement && fallback.value === expected) return 'fallback';
      try {
        if (await navigator.clipboard.readText() === expected) return 'clipboard';
      } catch { /* WebKit can accept a write and still refuse clipboard.read */ }
      if (document.body.innerText.includes('コピーしました')) return 'notified';
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    return '';
  }, shown);
  assert.ok(copied === 'clipboard' || copied === 'fallback' || copied === 'notified', copied);
  if (copied === 'fallback') await owner.keyboard.press('Escape');

  const body = `問い合わせが届きました。（${label}）`;
  await member.waitForFunction(async hookName => {
    const state = await fetch('/api/state').then(response => response.json());
    return state.members.some(user => user.kind === 'bot' && user.name === hookName);
  }, '問い合わせ通知');
  const posted = await ingest(origin, created.id, shown, body, `${label}-notice-1`);
  assert.equal(posted.status, 201);
  const article = member.locator('#messages article', { hasText: body });
  await article.locator('.bot-tag', { hasText: 'BOT' }).waitFor();
  await contrast(member, '#messages .bot-tag');
  await layouts(member, shots, label, 'message');

  await openNavigation(member);
  await member.locator('#new-dm').click();
  const state = await member.evaluate(async () => fetch('/api/state').then(response => response.json()));
  const bot = state.members.find(user => user.kind === 'bot');
  assert.ok(bot);
  assert.equal(await member.locator(`[data-person="${bot.id}"]`).count(), 0);
  assert.equal(await member.locator('#dialog').getByText(bot.name, { exact: true }).count(), 0);
  await member.keyboard.press('Escape');
  await member.locator('#dialog').waitFor({ state: 'hidden' });
  await member.locator('#context-panel .bot-tag').first().waitFor();
  await contrast(member, '#context-panel .bot-tag');
  await member.locator('[data-members]').click();
  await member.locator('#dialog .bot-tag').first().waitFor();
  await member.keyboard.press('Escape');
  await member.locator('#dialog').waitFor({ state: 'hidden' });
  await member.keyboard.press('Control+k');
  await member.locator('#query').fill(body);
  await member.locator('.search-result', { hasText: body }).locator('.bot-tag').waitFor();
  assert.equal(await member.locator('#dialog [data-person]').count(), 0);
  // A search field consumes the first Escape to clear itself.
  await member.keyboard.press('Escape');
  await member.keyboard.press('Escape');
  await member.locator('#dialog').waitFor({ state: 'hidden' });

  if (!(await owner.locator('#dialog').evaluate(el => el.open))) {
    await owner.locator('#account').click();
    await owner.locator('#open-hooks').click();
  }
  if (await owner.locator('#hooks-back').count()) await owner.locator('#hooks-back').click();
  await owner.locator('#hook-form').waitFor();
  const row = owner.locator(`[data-hook="${created.id}"]`);
  assert.equal(await owner.getByText(shown).count(), 0, 'The secret disappears after the one-time panel');
  assert.equal(await row.getByText('まだ投稿なし').count(), 0);
  assert.equal(await row.locator('.role').innerText(), '有効');
  await layouts(owner, shots, label, 'list');

  await owner.locator('#hook-form [name=name]').fill('見本');
  await owner.locator('#hook-form select').selectOption(String(channel.id));
  const sample = await postFromUi(owner, '/hooks', () => owner.locator('#hook-form [type=submit]').click());
  redact.add(sample.secret);
  await layouts(owner, shots, label, 'secret');
  await owner.locator('#hooks-back').click();
  // Only one confirmation waits at a time, and Confirm acts on the row that shows it.
  await owner.locator(`[data-revoke="${sample.id}"]`).click();
  await owner.locator(`[data-hook="${sample.id}"] #hook-confirm`).waitFor();
  await owner.locator(`[data-revoke="${created.id}"]`).click();
  await owner.locator(`[data-hook="${created.id}"] #hook-confirm`).waitFor();
  assert.equal(await owner.locator('#hook-confirm').count(), 1, 'Two confirmations must not wait at once');
  assert.equal(await owner.locator(`[data-hook="${sample.id}"] [data-revoke]`).count(), 1, 'The earlier row returns to its buttons');
  await owner.locator('#hook-cancel').click();
  assert.equal(await owner.locator(`[data-hook="${created.id}"] [data-revoke]`).count(), 1);
  assert.equal(await owner.locator('#hook-confirm').count(), 0);
  await owner.locator(`[data-revoke="${sample.id}"]`).click();
  await owner.locator('#hook-confirm-title').waitFor();
  await owner.keyboard.press('Escape');
  await owner.locator('#dialog').waitFor({ state: 'visible' });
  assert.equal(await owner.locator('#hook-confirm').count(), 0);
  await owner.locator(`[data-revoke="${sample.id}"]`).click();
  await postFromUi(owner, `/hooks/${sample.id}/revoke`, () => owner.locator('#hook-confirm').click());
  const retired = await ingest(origin, sample.id, sample.secret, '失効後の見本', `${label}-retired`);
  assert.equal(retired.status, 401);

  await owner.locator(`[data-rotate="${created.id}"]`).click();
  await owner.locator('#hook-confirm').waitFor();
  await owner.keyboard.press('Escape');
  assert.equal(await owner.evaluate(() => document.activeElement?.getAttribute('data-rotate')), String(created.id));
  await owner.locator(`[data-rotate="${created.id}"]`).click();
  const rotated = await postFromUi(owner, `/hooks/${created.id}/rotate`, () => owner.keyboard.press('Enter'));
  redact.add(rotated.secret);
  const replacement = await owner.locator('#hook-secret').inputValue();
  assert.equal(replacement, rotated.secret);
  assert.notEqual(replacement, shown);
  const stale = await ingest(origin, created.id, shown, '古い秘密', `${label}-stale`);
  assert.equal(stale.status, 401);
  const renewedBody = `新しい秘密で届きました。（${label}）`;
  const renewed = await ingest(origin, created.id, replacement, renewedBody, `${label}-renewed`);
  assert.equal(renewed.status, 201);
  await member.locator('#messages article', { hasText: renewedBody }).locator('.bot-tag').waitFor();
  await owner.locator('#hooks-back').click();
  await owner.locator(`[data-revoke="${created.id}"]`).click();
  await postFromUi(owner, `/hooks/${created.id}/revoke`, () => owner.locator('#hook-confirm').click());
  const after = await ingest(origin, created.id, replacement, '失効後', `${label}-after`);
  assert.equal(after.status, 401);
  await owner.keyboard.press('Escape');
  await owner.setViewportSize({ width: 1440, height: 900 });
  await member.setViewportSize({ width: 1440, height: 900 });
  await theme(owner, 'light');
  await theme(member, 'light');
}

export async function prepareShots(dir) {
  if (dir) await mkdir(dir, { recursive: true });
}
