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

/** Where the secret can still be found: the page, an input value, a cookie, storage or the URL. Empty when nowhere. */
function secretResidue(page, secret) {
  return page.evaluate(value => {
    const places = {
      html: document.documentElement.outerHTML, cookie: document.cookie, url: location.href,
      localStorage: JSON.stringify({ ...localStorage }), sessionStorage: JSON.stringify({ ...sessionStorage })
    };
    for (const el of document.querySelectorAll('input,textarea')) places[`value of ${el.tagName.toLowerCase()}#${el.id || el.name}`] = el.value;
    return Object.entries(places).filter(([, text]) => text.includes(value)).map(([name]) => name);
  }, secret);
}

/** The close event fires after the dialog is hidden, and that is when its body is emptied. */
async function closedAndEmptied(page) {
  await page.locator('#dialog').waitFor({ state: 'hidden' });
  const emptied = await page.waitForFunction(() => !document.querySelector('#dialog-body')?.children.length, null, { timeout: 3000 })
    .then(() => true, () => false);
  assert.equal(emptied, true, 'Closing the dialog must empty its body');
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
  const cancelled = await name.evaluate(el => {
    el.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    const proceeded = el.dispatchEvent(new KeyboardEvent('keydown', {
      key: 'Enter', code: 'Enter', isComposing: true, keyCode: 229, bubbles: true, cancelable: true
    }));
    el.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
    return !proceeded;
  });
  assert.equal(cancelled, true, 'Enter while composing must be cancelled');
  assert.equal(await name.inputValue(), '問い合わせ通知');
  assert.equal(await owner.locator('#hook-secret').count(), 0, 'IME Enter must not create a hook');
  assert.equal(await owner.locator('#hook-form [type=submit]').getAttribute('disabled'), null);

  await owner.locator('#hook-form select').selectOption(String(channel.id));
  const created = await postFromUi(owner, '/hooks', () => name.press('Enter'));
  redact.add(created.secret);
  const shown = await owner.locator('#hook-secret').inputValue();
  assert.equal(shown, created.secret);
  const curl = await owner.locator('.hook-example').innerText();
  assert.ok(curl.includes(`'${origin}/api/hooks/${created.id}/messages'`), 'The URL is quoted for the shell');
  assert.ok(curl.includes(`Authorization: Bearer ${shown}`));
  assert.ok(curl.includes('"text"') && curl.includes('"client_id"'));
  assert.ok((await owner.locator('#secret-warning').innerText()).includes('閉じると二度と表示されません'));
  await owner.locator('#copy-hook-secret').click();
  const copied = await owner.evaluate(async expected => {
    const input = document.querySelector('#hook-secret');
    for (let attempt = 0; attempt < 40; attempt += 1) {
      const status = document.querySelector('#hook-copy-status')?.textContent ?? '';
      if (status.includes('コピーしました')) return 'copied';
      if (status.includes('コピーできませんでした')) {
        const selected = input instanceof HTMLInputElement
          && input.selectionStart === 0 && input.selectionEnd === expected.length;
        return selected ? 'manual' : 'unselected';
      }
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    return '';
  }, shown);
  // WebKit may refuse the write. Then the secret is selected for a manual copy, on the same screen.
  assert.ok(copied === 'copied' || copied === 'manual', copied);
  if (copied === 'copied' && label === 'chromium') {
    assert.equal(await owner.evaluate(() => navigator.clipboard.readText()), shown);
  }
  assert.equal(await owner.locator('#hook-secret').inputValue(), shown);
  assert.equal(await owner.locator('#hooks-back').count(), 1, 'The screen keeps its back button after copying');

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
  // Nothing of the secret may survive in the page once the dialog closes.
  await owner.keyboard.press('Escape');
  await closedAndEmptied(owner);
  assert.deepEqual(await secretResidue(owner, shown), [], 'The secret must not remain in the page, storage or URL');
  await owner.locator('#account').click();
  await owner.locator('#open-hooks').click();
  await owner.locator('#hook-form').waitFor();
  assert.equal(await owner.locator('#hook-secret').count(), 0, 'Reopening never shows the secret again');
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
  await owner.locator('#hook-form').waitFor();

  // A request that finishes after the dialog was closed must still show its one-time secret.
  await owner.route('**/api/hooks', async route => {
    if (route.request().method() === 'POST') await new Promise(resolve => setTimeout(resolve, 700));
    await route.continue();
  });
  await owner.locator('#hook-form [name=name]').fill('遅い連携');
  await owner.locator('#hook-form select').selectOption(String(channel.id));
  await owner.locator('#hook-form [type=submit]').click();
  assert.equal(await owner.locator('.hook-list[inert]').count(), 1, 'The rows ignore clicks while a request runs');
  await owner.keyboard.press('Escape');
  await owner.locator('#dialog').waitFor({ state: 'hidden' });
  await owner.locator('#hook-secret').waitFor();
  const late = await owner.locator('#hook-secret').inputValue();
  redact.add(late);
  assert.match(late, /^rwh_/);
  await owner.unroute('**/api/hooks');
  const lateId = Number((await owner.locator('.hook-example').innerText()).match(/\/api\/hooks\/(\d+)\/messages/)[1]);

  // Selecting the secret and letting go outside the dialog is not a click on the backdrop.
  const field = await owner.locator('#hook-secret').boundingBox();
  const frame = await owner.locator('#dialog').boundingBox();
  await owner.mouse.move(field.x + 12, field.y + field.height / 2);
  await owner.mouse.down();
  await owner.mouse.move(frame.x + frame.width + 24, field.y + field.height / 2, { steps: 6 });
  await owner.mouse.up();
  assert.equal(await owner.locator('#dialog').evaluate(el => el.open), true, 'A drag that ends on the backdrop must not close the dialog');
  assert.equal(await owner.locator('#hook-secret').inputValue(), late);

  // A change that fails (here a 404) loads the list again and says why.
  await owner.locator('#hooks-back').click();
  await owner.locator(`[data-hook="${lateId}"]`).waitFor();
  await owner.evaluate(id => fetch(`/api/hooks/${id}/revoke`, {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}'
  }), lateId);
  await owner.locator(`[data-rotate="${lateId}"]`).click();
  await owner.route('**/api/hooks/*/rotate', async route => {
    await new Promise(resolve => setTimeout(resolve, 400));
    await route.continue();
  });
  await owner.locator('#hook-confirm').click();
  assert.equal(await owner.locator('.hook-list[inert]').count(), 1, 'The rows ignore clicks while a change runs');
  await owner.locator('#hooks-notice').waitFor();
  assert.ok((await owner.locator('#hooks-notice').innerText()).includes('見つかりません'));
  assert.equal(await owner.locator('#hooks-notice').getAttribute('role'), 'alert');
  assert.equal(await owner.evaluate(() => document.activeElement?.id), 'hooks-notice', 'The message takes the focus');
  assert.equal(await owner.locator(`[data-hook="${lateId}"] .role`).innerText(), '失効');
  await owner.unroute('**/api/hooks/*/rotate');

  // With the network down, nothing is created, the reason shows and the button works again.
  const before = (await owner.evaluate(() => fetch('/api/hooks').then(r => r.json()))).length;
  await owner.route('**/api/hooks', route => route.abort());
  await owner.locator('#hook-form [name=name]').fill('通信断');
  await owner.locator('#hook-form select').selectOption(String(channel.id));
  await owner.locator('#hook-form [type=submit]').click();
  await owner.locator('#hook-form .form-error:not([hidden])').waitFor();
  assert.equal(await owner.locator('#hook-secret').count(), 0, 'No secret appears when the request failed');
  assert.equal(await owner.locator('#hook-form [type=submit]').isDisabled(), false);
  assert.equal(await owner.locator('.hook-list[inert]').count(), 0, 'The list works again');
  await owner.unroute('**/api/hooks');
  const afterDown = (await owner.evaluate(() => fetch('/api/hooks').then(r => r.json()))).length;
  assert.equal(afterDown, before, 'A request that never arrived creates nothing');

  // Closing with a question open must not leave it behind for the next dialog.
  await owner.locator('#hook-form [name=name]').fill('確認用');
  await owner.locator('#hook-form select').selectOption(String(channel.id));
  const spare = await postFromUi(owner, '/hooks', () => owner.locator('#hook-form [type=submit]').click());
  redact.add(spare.secret);
  // Closing while the secret is still on screen must leave nothing of it behind.
  assert.ok((await secretResidue(owner, spare.secret)).length > 0, 'Control: the secret is on screen before closing');
  await owner.keyboard.press('Escape');
  await closedAndEmptied(owner);
  assert.deepEqual(await secretResidue(owner, spare.secret), [], 'Closing the secret screen must clear it from the page, inputs, cookies, storage and URL');
  await owner.locator('#account').click();
  await owner.locator('#open-hooks').click();
  await owner.locator(`[data-revoke="${spare.id}"]`).click();
  await owner.locator('#hook-confirm').waitFor();
  await owner.locator('#dialog [data-close]').click();
  await owner.locator('#dialog').waitFor({ state: 'hidden' });
  await owner.locator('#account').click();
  await owner.locator('#change-password').click();
  await owner.keyboard.press('Escape');
  await owner.locator('#dialog').waitFor({ state: 'hidden' });
  await owner.setViewportSize({ width: 1440, height: 900 });
  await member.setViewportSize({ width: 1440, height: 900 });
  await theme(owner, 'light');
  await theme(member, 'light');
}

export async function prepareShots(dir) {
  if (dir) await mkdir(dir, { recursive: true });
}
